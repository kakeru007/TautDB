//! Integration test terhadap server MariaDB sungguhan.
//! Jalankan:  ADS_IT=1 ADS_SRC=127.0.0.1:3391 ADS_TGT=127.0.0.1:3392 ADS_PW=testpw cargo test it_ -- --test-threads=1 --nocapture
//! Tanpa ADS_IT=1 test ini dilewati.

use crate::clone::{self, CloneSpec};
use crate::db;
use crate::store::{ConnConfig, TEST_CONNS};
use crate::transfer::{self, Mapping, TransferSpec};
use mysql::prelude::*;

fn enabled() -> bool {
    std::env::var("ADS_IT").ok().as_deref() == Some("1")
}

fn cfg(id: &str, var: &str) -> ConnConfig {
    let addr = std::env::var(var).unwrap();
    let (host, port) = addr.split_once(':').unwrap();
    ConnConfig {
        id: id.into(),
        name: id.into(),
        host: host.into(),
        port: port.parse().unwrap(),
        user: "root".into(),
        pass: std::env::var("ADS_PW").unwrap_or_default(),
        ..Default::default()
    }
}

fn setup() -> (mysql::Conn, mysql::Conn) {
    // Penanda batal bersifat global: jangan sampai sisa dari test lain (mis. yang gagal di tengah) memengaruhi test ini.
    transfer::CANCEL.store(false, std::sync::atomic::Ordering::SeqCst);
    let s = cfg("src", "ADS_SRC");
    let t = cfg("tgt", "ADS_TGT");
    {
        let mut reg = TEST_CONNS.lock().unwrap_or_else(|e| e.into_inner());
        reg.clear();
        reg.push(s.clone());
        reg.push(t.clone());
    }
    let mut src = db::connect(&s, None).unwrap();
    let mut tgt = db::connect(&t, None).unwrap();

    // Data lama ala MariaDB 10.1: MyISAM, latin1, zero date, HTML, biner, angka dalam teks.
    for q in [
        "SET SESSION sql_mode = ''",
        // `legacy_b` (it_merge_with_prefix, dipakai juga E2E) punya FK ke legacy.kota: DROP tanpa cek FK.
        "SET SESSION foreign_key_checks = 0",
        "DROP DATABASE IF EXISTS legacy",
        "SET SESSION foreign_key_checks = 1",
        "CREATE DATABASE legacy CHARACTER SET latin1",
        "USE legacy",
        "CREATE TABLE pelanggan (
            id INT NOT NULL AUTO_INCREMENT PRIMARY KEY,
            nama_depan VARCHAR(30) NOT NULL,
            nama_belakang VARCHAR(30) NULL,
            tgl_daftar DATE NOT NULL DEFAULT '0000-00-00',
            diubah DATETIME NOT NULL DEFAULT '0000-00-00 00:00:00',
            dibuat TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
            saldo DECIMAL(12,2) NOT NULL DEFAULT 0,
            kode VARCHAR(10) NULL,
            catatan TEXT NULL,
            foto BLOB NULL
         ) ENGINE=MyISAM DEFAULT CHARSET=latin1",
        "INSERT INTO pelanggan (nama_depan,nama_belakang,tgl_daftar,diubah,dibuat,saldo,kode,catatan,foto) VALUES
            ('Budi','Santoso','2020-01-15','2020-01-15 10:00:00','2020-01-15 03:00:00',1500.50,'101','<b>VIP</b> pelanggan',0x00FF10FE),
            ('José','Muñoz','0000-00-00','0000-00-00 00:00:00','2021-06-01 12:30:00',0,'202',NULL,NULL),
            ('Siti',NULL,'2019-12-31','2019-12-31 23:59:59','2019-12-31 23:59:59',-25.75,' 303 ','<p>Line\\nbaru</p>',X''),
            ('A''nita','O\\\\Brien','2022-02-28','0000-00-00 00:00:00','2022-02-28 00:00:01',99999.99,NULL,'tanda \\'kutip\\'',0xDEADBEEF)",
        "CREATE TABLE kota (id INT PRIMARY KEY, nama VARCHAR(50) NOT NULL) ENGINE=InnoDB",
        "INSERT INTO kota VALUES (1,'Jakarta'),(2,'Surabaya')",
        "CREATE TABLE alamat (
            id INT PRIMARY KEY, kota_id INT NOT NULL, jalan VARCHAR(100),
            KEY kota_id (kota_id),
            CONSTRAINT fk_alamat_kota FOREIGN KEY (kota_id) REFERENCES kota (id)
         ) ENGINE=InnoDB",
        "INSERT INTO alamat VALUES (1,1,'Jl. Sudirman'),(2,2,'Jl. Tunjungan'),(3,1,'Jl. Thamrin')",
        // Objek program (dibuat setelah data). `a_ringkas` bergantung pada view `v_alamat` yang urut namanya
        // lebih belakang -> menguji pembuatan ulang sesuai dependensi. `v_yatim` memakai DEFINER yang tidak ada.
        "CREATE VIEW v_alamat AS SELECT a.id, k.nama FROM alamat a JOIN kota k ON k.id = a.kota_id",
        "CREATE VIEW a_ringkas AS SELECT COUNT(*) AS n FROM v_alamat",
        "CREATE DEFINER=`hilang`@`%` SQL SECURITY INVOKER VIEW v_yatim AS SELECT 1 AS x",
        "CREATE FUNCTION f_pajak(x DECIMAL(12,2)) RETURNS DECIMAL(12,2) DETERMINISTIC RETURN x * 0.11",
        "CREATE PROCEDURE p_hitung(OUT n INT) BEGIN SELECT COUNT(*) INTO n FROM kota; END",
        "CREATE TRIGGER trg_kota BEFORE INSERT ON kota FOR EACH ROW SET NEW.nama = UPPER(NEW.nama)",
        "CREATE EVENT ev_bersih ON SCHEDULE EVERY 1 DAY DO DELETE FROM alamat WHERE id < 0",
    ] {
        src.query_drop(q).unwrap_or_else(|e| panic!("seed gagal: {e}\n{q}"));
    }
    // 2.500 baris tambahan untuk menguji batching.
    src.query_drop(
        "INSERT INTO legacy.pelanggan (nama_depan,nama_belakang,tgl_daftar,diubah,saldo,kode,catatan) \
         SELECT CONCAT('User',a.n*50+b.n), 'Gen', '2023-05-05', '2023-05-05 05:05:05', a.n+b.n/100, CAST(a.n*50+b.n AS CHAR), REPEAT('x', b.n) \
         FROM (SELECT @r:=@r+1 AS n FROM information_schema.COLUMNS, (SELECT @r:=-1) z LIMIT 50) a \
         CROSS JOIN (SELECT @s:=@s+1 AS n FROM information_schema.COLUMNS, (SELECT @s:=-1) z LIMIT 50) b",
    )
    .unwrap();

    for q in ["DROP DATABASE IF EXISTS legacy_new", "DROP DATABASE IF EXISTS app", "CREATE DATABASE app CHARACTER SET utf8mb4"] {
        tgt.query_drop(q).unwrap();
    }
    (src, tgt)
}

fn clone_spec() -> CloneSpec {
    CloneSpec {
        copy_owner: false,
        copy_large_objects: false,
        src_conn: "src".into(),
        src_db: "legacy".into(),
        tgt_conn: "tgt".into(),
        tgt_db: "legacy_new".into(),
        tables: vec![],
        convert_innodb: true,
        fix_zero_dates: true,
        row_format_dynamic: true,
        to_utf8mb4: true,
        existing: "skip".into(),
        confirm_drop: false,
        copy_objects: true,
    }
}

fn map(target: &str, mode: &str, sources: &[&str], transforms: &[&str]) -> Mapping {
    Mapping {
        target: target.into(),
        mode: mode.into(),
        sources: sources.iter().map(|s| s.to_string()).collect(),
        separator: " ".into(),
        constant: String::new(),
        transforms: transforms.iter().map(|s| s.to_string()).collect(),
        ..Default::default()
    }
}

fn spec(tgt_table: &str, mappings: Vec<Mapping>) -> TransferSpec {
    TransferSpec {
        src_conn: "src".into(),
        src_db: "legacy".into(),
        src_table: "pelanggan".into(),
        joins: vec![],
        tgt_conn: "tgt".into(),
        tgt_db: "app".into(),
        tgt_table: tgt_table.into(),
        where_clause: String::new(),
        write_mode: "INSERT".into(),
        truncate_first: false,
        confirm_overwrite: false,
        confirm_skip: false,
        atomic: true,
        batch_size: 300,
        limit: 0,
        mappings,
    }
}

#[test]
fn it_full_flow() {
    if !enabled() {
        eprintln!("ADS_IT != 1, integration test dilewati");
        return;
    }
    let (mut src, mut tgt) = setup();
    let log = |p: transfer::Progress| eprintln!("  [{}] {}", p.stage, p.message);

    // ---------- 0. Audit upgrade ----------
    let a = crate::audit::run("src", &["legacy".into()], Some("tgt")).unwrap();
    eprintln!("AUDIT: {:?}", a.counts);
    assert!(a.issues.iter().any(|i| i.category == "engine" && i.object == "legacy.pelanggan"));
    assert!(a.issues.iter().any(|i| i.category == "tanggal" && i.level == "warn"));

    // ---------- 1. Clone database 10.1 -> 11.4 ----------
    let r = clone::run(&clone_spec(), "it", &log);
    eprintln!("CLONE: {}", r.summary);
    for t in &r.tables {
        eprintln!("  {} {} {} rows={} {}", t.table, t.status, t.verdict, t.rows, t.message);
    }
    assert!(r.ok, "clone harus sukses: {:#?}", r.issues);
    assert_eq!(r.tables.len(), 3);
    assert!(r.tables.iter().all(|t| t.verdict == "TERVERIFIKASI"), "semua tabel harus identik");
    assert_eq!(r.foreign_keys.len(), 1);
    assert_eq!(r.foreign_keys[0].status, "ok");

    // Objek program ikut tersalin, rujukan `legacy`. diganti ke `legacy_new`.
    for o in &r.objects {
        eprintln!("  OBJ {} {} {} {}", o.verdict, o.table, o.status, o.message);
    }
    let st = |name: &str| r.objects.iter().find(|o| o.table == name).map(|o| o.status.clone()).unwrap_or_default();
    for n in ["v_alamat", "a_ringkas", "f_pajak", "p_hitung", "trg_kota", "ev_bersih"] {
        assert_eq!(st(n), "ok", "objek {n}");
    }
    assert_eq!(st("v_yatim"), "peringatan", "DEFINER yang tidak ada dilepas");
    let n: i64 = tgt.query_first("SELECT n FROM legacy_new.a_ringkas").unwrap().unwrap();
    assert_eq!(n, 3);
    let pajak: String = tgt.query_first("SELECT CAST(legacy_new.f_pajak(100) AS CHAR)").unwrap().unwrap();
    assert_eq!(pajak, "11.00");
    let view_sql: String = tgt
        .query_first("SELECT VIEW_DEFINITION FROM information_schema.VIEWS WHERE TABLE_SCHEMA='legacy_new' AND TABLE_NAME='v_alamat'")
        .unwrap()
        .unwrap();
    assert!(!view_sql.contains("`legacy`."), "view masih merujuk database sumber: {view_sql}");
    let ev: String = tgt
        .query_first("SELECT STATUS FROM information_schema.EVENTS WHERE EVENT_SCHEMA='legacy_new' AND EVENT_NAME='ev_bersih'")
        .unwrap()
        .unwrap();
    assert_eq!(ev, "DISABLED", "event harus nonaktif agar tidak berjalan ganda");
    // Trigger aktif di tujuan, dan tidak mengubah data saat clone (data sudah dimuat sebelum trigger dibuat).
    let kota: String = tgt.query_first("SELECT nama FROM legacy_new.kota WHERE id=1").unwrap().unwrap();
    assert_eq!(kota, "Jakarta");

    let engine: String = tgt
        .query_first("SELECT ENGINE FROM information_schema.TABLES WHERE TABLE_SCHEMA='legacy_new' AND TABLE_NAME='pelanggan'")
        .unwrap()
        .unwrap();
    assert_eq!(engine, "InnoDB");
    // Data spesifik byte demi byte
    let (nama, blk, foto): (String, String, Option<Vec<u8>>) =
        tgt.query_first("SELECT nama_depan, nama_belakang, foto FROM legacy_new.pelanggan WHERE id=2").unwrap().unwrap();
    assert_eq!((nama.as_str(), blk.as_str(), foto), ("José", "Muñoz", None));
    let (nm, foto1): (String, Vec<u8>) =
        tgt.query_first("SELECT nama_belakang, foto FROM legacy_new.pelanggan WHERE id=4").unwrap().unwrap();
    assert_eq!(nm, "O\\Brien");
    assert_eq!(foto1, vec![0xDE, 0xAD, 0xBE, 0xEF]);
    let zero: Option<String> = tgt.query_first("SELECT CAST(tgl_daftar AS CHAR) FROM legacy_new.pelanggan WHERE id=2").unwrap().unwrap();
    assert_eq!(zero, None, "zero date harus menjadi NULL");
    let ts_src: String = src.query_first("SELECT CAST(dibuat AS CHAR) FROM legacy.pelanggan WHERE id=1").unwrap().unwrap();
    let ts_tgt: String = tgt.query_first("SELECT CAST(dibuat AS CHAR) FROM legacy_new.pelanggan WHERE id=1").unwrap().unwrap();
    assert_eq!(ts_src, ts_tgt, "TIMESTAMP tidak boleh bergeser");

    // Clone ulang: tabel yang sudah ada dilewati (tidak ditimpa).
    let r2 = clone::run(&clone_spec(), "it", &log);
    assert!(r2.tables.iter().all(|t| t.status == "dilewati"));
    assert!(r2.objects.iter().all(|t| t.status == "dilewati"), "{:#?}", r2.objects);

    // ---------- 2. Transfer kustom multi-kolom ----------
    tgt.query_drop(
        "CREATE TABLE app.customer (
            id INT PRIMARY KEY,
            full_name VARCHAR(61) NOT NULL,
            joined DATE NULL,
            balance DECIMAL(12,2) NOT NULL,
            code INT NULL,
            note TEXT NULL,
            source VARCHAR(20) NOT NULL
         ) ENGINE=InnoDB",
    )
    .unwrap();
    let mut constant = map("source", "constant", &[], &[]);
    constant.constant = "legacy-10.1".into();
    let s = spec(
        "customer",
        vec![
            map("id", "column", &["id"], &[]),
            map("full_name", "concat", &["nama_depan", "nama_belakang"], &["trim"]),
            map("joined", "column", &["tgl_daftar"], &["zero_date_null"]),
            map("balance", "column", &["saldo"], &[]),
            map("code", "column", &["kode"], &["trim", "null_if_empty"]),
            map("note", "column", &["catatan"], &["strip_html"]),
            constant,
        ],
    );
    let pf = transfer::preflight(&s, true).unwrap();
    for i in &pf.issues {
        eprintln!("  PREFLIGHT {} {} {}", i.level, i.object, i.message);
    }
    assert!(pf.can_run);
    assert_eq!(pf.source_rows, Some(2504));
    let rep = transfer::execute(&s, "it", &log);
    eprintln!("TRANSFER: {} — {} {:?}", rep.verdict, rep.verdict_detail, rep.error);
    assert!(rep.error.is_none());
    assert_eq!(rep.rows_written, 2504);
    assert!(matches!(rep.verdict.as_str(), "TERVERIFIKASI" | "TERVERIFIKASI_KONVERSI"));
    let (fname, code, note): (String, Option<i64>, Option<String>) =
        tgt.query_first("SELECT full_name, code, note FROM app.customer WHERE id=3").unwrap().unwrap();
    assert_eq!(fname, "Siti");
    assert_eq!(code, Some(303));
    assert_eq!(note.as_deref(), Some("Line\nbaru"));

    // ---------- 3. Validasi memblokir data yang akan terpotong / NULL ----------
    tgt.query_drop("CREATE TABLE app.sempit (id INT PRIMARY KEY, nama VARCHAR(4) NOT NULL, belakang VARCHAR(30) NOT NULL) ENGINE=InnoDB")
        .unwrap();
    let s3 = spec(
        "sempit",
        vec![
            map("id", "column", &["id"], &[]),
            map("nama", "column", &["nama_depan"], &[]),
            map("belakang", "column", &["nama_belakang"], &[]),
        ],
    );
    let rep3 = transfer::execute(&s3, "it", &log);
    eprintln!("BLOKIR: {:?}", rep3.error);
    assert_eq!(rep3.verdict, "GAGAL");
    assert!(rep3.issues.iter().any(|i| i.level == "error" && i.category == "panjang"));
    assert!(rep3.issues.iter().any(|i| i.level == "error" && i.category == "null"));
    assert_eq!(db::count_rows(&mut tgt, "app", "sempit").unwrap(), 0);

    // ---------- 4. ROLLBACK atomik saat gagal di tengah ----------
    tgt.query_drop("CREATE TABLE app.cust2 LIKE app.customer").unwrap();
    // Baris id=2000 sudah ada -> INSERT gagal di batch ke-7 (batch 300).
    tgt.query_drop("INSERT INTO app.cust2 VALUES (2000,'existing',NULL,0,NULL,NULL,'manual')").unwrap();
    let mut s4 = s.clone();
    s4.tgt_table = "cust2".into();
    let rep4 = transfer::execute(&s4, "it", &log);
    eprintln!("ROLLBACK: {:?}", rep4.error);
    assert!(rep4.error.is_some());
    assert!(rep4.rolled_back);
    assert!(rep4.rows_written >= 1500, "beberapa batch sudah masuk sebelum gagal");
    assert_eq!(db::count_rows(&mut tgt, "app", "cust2").unwrap(), 1, "tabel tujuan harus kembali ke kondisi awal");

    // ---------- 4b. Verifikasi harus MENDETEKSI data yang berubah diam-diam ----------
    tgt.query_drop("CREATE TABLE app.cust3 LIKE app.customer").unwrap();
    tgt.query_drop(
        "CREATE TRIGGER app.rusak BEFORE INSERT ON app.cust3 FOR EACH ROW \
         IF NEW.id = 1234 THEN SET NEW.balance = NEW.balance + 0.01; END IF",
    )
    .unwrap();
    let mut s4b = s.clone();
    s4b.tgt_table = "cust3".into();
    let rep4b = transfer::execute(&s4b, "it", &log);
    eprintln!("DETEKSI: {} — {}", rep4b.verdict, rep4b.verdict_detail);
    assert_eq!(rep4b.verdict, "TIDAK_COCOK");
    let bad: Vec<&str> = rep4b.columns.iter().filter(|c| !c.matched).map(|c| c.column.as_str()).collect();
    assert_eq!(bad, vec!["balance"], "hanya kolom balance yang berubah");
    assert_eq!(rep4b.row_checksum_match, Some(false));

    // ---------- 5. UPSERT & INSERT IGNORE ----------
    let mut s5 = s4.clone();
    s5.write_mode = "INSERT_IGNORE".into();
    let rep5 = transfer::execute(&s5, "it", &log);
    eprintln!("IGNORE: {} {}", rep5.verdict, rep5.verdict_detail);
    assert_eq!(rep5.rows_skipped, 1);
    assert_eq!(db::count_rows(&mut tgt, "app", "cust2").unwrap(), 2504);
}

// ============================================================================
// Designer, pembatalan, dan clone 1075
// ============================================================================

use crate::designer;

const DESIGN_DDL: &str = "CREATE TABLE dsg.lengkap (
    id INT UNSIGNED NOT NULL AUTO_INCREMENT,
    kode CHAR(5) NOT NULL DEFAULT 'A''B\\\\C',
    nama VARCHAR(100) NOT NULL,
    status ENUM('aktif','non''aktif') NOT NULL DEFAULT 'aktif',
    nilai DECIMAL(10,2) UNSIGNED ZEROFILL NULL DEFAULT NULL,
    jumlah INT NOT NULL DEFAULT 0,
    catatan TEXT NULL,
    dibuat TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP ON UPDATE CURRENT_TIMESTAMP,
    tgl DATE NULL,
    ref_id INT UNSIGNED NULL COMMENT 'rujukan ''induk''',
    PRIMARY KEY (id),
    UNIQUE KEY uq_kode (kode),
    KEY idx_nama (nama(20), status),
    FULLTEXT KEY ft_catatan (catatan),
    CONSTRAINT fk_induk FOREIGN KEY (ref_id) REFERENCES induk (id) ON DELETE SET NULL
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_unicode_ci COMMENT='tabel uji'";

fn designer_roundtrip(conn_id: &str, label: &str) {
    let c = crate::store::get(conn_id).unwrap();
    let mut m = db::connect(&c, None).unwrap();
    for q in [
        "DROP DATABASE IF EXISTS dsg",
        "CREATE DATABASE dsg CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci",
        "CREATE TABLE dsg.induk (id INT UNSIGNED PRIMARY KEY) ENGINE=InnoDB",
        DESIGN_DDL,
        "INSERT INTO dsg.induk VALUES (1)",
        "INSERT INTO dsg.lengkap (kode,nama,nilai,catatan,ref_id) VALUES ('K1','Nama yang cukup panjang sekali',12.5,'teks',1)",
    ] {
        m.query_drop(q).unwrap_or_else(|e| panic!("[{label}] {e}\n{q}"));
    }

    // 1. Muat lalu bandingkan dengan dirinya sendiri: TIDAK boleh ada SQL.
    let loaded = designer::load(conn_id, "dsg", "lengkap").unwrap();
    let p = designer::plan(conn_id, "dsg", &loaded).unwrap();
    assert!(p.statements.is_empty(), "[{label}] tanpa perubahan harus nol SQL, dapat: {:#?}\nloaded: {:#?}", p.statements, loaded.columns);
    let kode = loaded.columns.iter().find(|c| c.name == "kode").unwrap();
    assert_eq!((kode.default_kind.as_str(), kode.default_value.as_str()), ("value", "A'B\\C"), "[{label}]");
    assert_eq!(loaded.fks.len(), 1);
    assert_eq!(loaded.indexes.iter().find(|i| i.name == "idx_nama").unwrap().columns, vec!["nama(20)", "status"]);

    // 2. Buat salinan dari desain yang dimuat -> struktur identik.
    let mut copy = loaded.clone();
    copy.name = "salinan".into();
    copy.original = None;
    for col in &mut copy.columns {
        col.original = None;
    }
    for i in &mut copy.indexes {
        i.original = None;
    }
    for f in &mut copy.fks {
        f.original = None;
        f.name = "fk_induk2".into();
    }
    let pc = designer::plan(conn_id, "dsg", &copy).unwrap();
    let r = designer::apply(conn_id, "dsg", &copy, &pc.statements, false).unwrap();
    assert!(r.error.is_none(), "[{label}] create gagal: {:?}\n{:#?}", r.error, pc.statements);
    let reloaded = designer::load(conn_id, "dsg", "salinan").unwrap();
    let strip = |cols: &[designer::ColumnDef]| {
        cols.iter()
            .map(|c| {
                let mut c = c.clone();
                c.original = None;
                c
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(strip(&reloaded.columns), strip(&loaded.columns), "[{label}] kolom salinan harus identik");

    // 3. ALTER yang memperkecil kolom berisi data panjang: ditolak, data utuh.
    let mut shrink = loaded.clone();
    shrink.columns.iter_mut().find(|c| c.name == "nama").unwrap().length = "5".into();
    let ps = designer::plan(conn_id, "dsg", &shrink).unwrap();
    assert!(ps.needs_confirm);
    assert!(designer::apply(conn_id, "dsg", &shrink, &ps.statements, false).is_err(), "tanpa konfirmasi harus ditolak");
    let rs = designer::apply(conn_id, "dsg", &shrink, &ps.statements, true).unwrap();
    assert!(rs.error.is_some(), "[{label}] strict mode harus menolak pemotongan data");
    let nama: String = m.query_first("SELECT nama FROM dsg.lengkap").unwrap().unwrap();
    assert_eq!(nama, "Nama yang cukup panjang sekali");

    // 4. Rename + tambah kolom + pindah posisi + index baru.
    let mut alt = designer::load(conn_id, "dsg", "lengkap").unwrap();
    alt.columns.iter_mut().find(|c| c.name == "jumlah").unwrap().name = "qty".into();
    let tgl = alt.columns.iter().position(|c| c.name == "tgl").unwrap();
    let tgl_col = alt.columns.remove(tgl);
    alt.columns.insert(1, tgl_col);
    alt.columns.push(designer::ColumnDef {
        name: "email".into(),
        data_type: "VARCHAR".into(),
        length: "150".into(),
        nullable: true,
        default_kind: "null".into(),
        ..Default::default()
    });
    alt.indexes.push(designer::IndexDef {
        name: "idx_email".into(),
        original: None,
        kind: "INDEX".into(),
        columns: vec!["email".into()],
        constraint: false,
        ..Default::default()
    });
    let pa = designer::plan(conn_id, "dsg", &alt).unwrap();
    let ra = designer::apply(conn_id, "dsg", &alt, &pa.statements, pa.needs_confirm).unwrap();
    assert!(ra.error.is_none(), "[{label}] alter gagal: {:?}\n{:#?}", ra.error, pa.statements);
    let after = designer::load(conn_id, "dsg", "lengkap").unwrap();
    let names: Vec<&str> = after.columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, vec!["id", "tgl", "kode", "nama", "status", "nilai", "qty", "catatan", "dibuat", "ref_id", "email"], "[{label}]");
    let qty: i64 = m.query_first("SELECT qty FROM dsg.lengkap").unwrap().unwrap();
    assert_eq!(qty, 0);
    assert!(designer::plan(conn_id, "dsg", &after).unwrap().statements.is_empty(), "[{label}] setelah alter, muat ulang harus nol SQL");

    // 5. Pratinjau basi ditolak.
    let mut stale = after.clone();
    stale.comment = "baru".into();
    assert!(designer::apply(conn_id, "dsg", &stale, &["ALTER TABLE x".into()], false).is_err());

    // 6. Hapus tabel & database butuh konfirmasi nama yang tepat.
    assert!(designer::drop_table(conn_id, "dsg", "salinan", "salah").is_err());
    designer::drop_table(conn_id, "dsg", "salinan", "salinan").unwrap();
    assert!(designer::drop_database(conn_id, "mysql", "mysql").is_err());
    designer::create_database(conn_id, "dsg_baru", "utf8mb4_unicode_ci").unwrap();
    designer::drop_database(conn_id, "dsg_baru", "dsg_baru").unwrap();

    // 7. Pratinjau data.
    let page = designer::table_data(conn_id, "dsg", "lengkap", 0, 50).unwrap();
    assert_eq!(page.rows.len(), 1);
    eprintln!("[{label}] designer OK");
}

#[test]
fn it_designer_both_versions() {
    if !enabled() {
        return;
    }
    let _ = setup();
    designer_roundtrip("src", "MariaDB 10.1");
    designer_roundtrip("tgt", "MariaDB 11.4");
}

#[test]
fn it_cancel_and_autoinc_1075() {
    if !enabled() {
        return;
    }
    let (mut src, mut tgt) = setup();
    // Tabel MyISAM dengan AUTO_INCREMENT di posisi kedua composite key (pola umum tabel eks-MyISAM).
    src.query_drop("CREATE TABLE legacy.pbjk (kode VARCHAR(5) NOT NULL, no INT NOT NULL AUTO_INCREMENT, ket VARCHAR(20), PRIMARY KEY (kode, no)) ENGINE=MyISAM").unwrap();
    src.query_drop("INSERT INTO legacy.pbjk (kode, ket) VALUES ('A','a1'),('A','a2'),('B','b1')").unwrap();
    let mut spec = clone_spec();
    spec.tables = vec!["pbjk".into()];
    let r = clone::run(&spec, "it", &|_| {});
    eprintln!("1075: {:?}", r.tables);
    assert_eq!(r.tables[0].status, "ok");
    assert_eq!(r.tables[0].verdict, "TERVERIFIKASI");
    assert!(r.tables[0].ddl.contains("idx_auto_no"));

    // Pembatalan di tengah transfer besar -> ROLLBACK, tabel tujuan tetap kosong.
    src.query_drop("CREATE TABLE legacy.besar (id INT PRIMARY KEY, isi VARCHAR(200)) ENGINE=InnoDB").unwrap();
    src.query_drop(
        "INSERT INTO legacy.besar SELECT a.n*1000+b.n, REPEAT('x', 150) FROM \
         (SELECT @a:=@a+1 n FROM information_schema.COLUMNS, (SELECT @a:=-1) z LIMIT 60) a CROSS JOIN \
         (SELECT @b:=@b+1 n FROM information_schema.COLUMNS, (SELECT @b:=-1) z LIMIT 1000) b",
    )
    .unwrap();
    tgt.query_drop("CREATE TABLE app.besar (id INT PRIMARY KEY, isi VARCHAR(200)) ENGINE=InnoDB").unwrap();
    let mut s = spec_for("besar", "besar");
    s.batch_size = 200;
    // Batalkan saat transfer SUDAH menulis (bukan setelah waktu tetap, yang bergantung kecepatan mesin).
    let cancelled = std::sync::atomic::AtomicBool::new(false);
    let on_progress = |p: transfer::Progress| {
        if p.stage == "transfer" && p.done >= 200 && !cancelled.swap(true, std::sync::atomic::Ordering::SeqCst) {
            crate::api::cancel_job();
        }
    };
    let rep = transfer::execute(&s, "it", &on_progress);
    assert!(cancelled.load(std::sync::atomic::Ordering::SeqCst), "pembatalan harus dipicu dari progres penulisan");
    eprintln!("CANCEL: {} read={} written={} {:?}", rep.verdict, rep.rows_read, rep.rows_written, rep.error);
    assert_eq!(rep.verdict, "DIBATALKAN");
    assert!(rep.rolled_back);
    assert_eq!(db::count_rows(&mut tgt, "app", "besar").unwrap(), 0);
    transfer::CANCEL.store(false, std::sync::atomic::Ordering::SeqCst);
}

fn spec_for(src_table: &str, tgt_table: &str) -> TransferSpec {
    let mut s = spec(tgt_table, vec![map("id", "column", &["id"], &[]), map("isi", "column", &["isi"], &[])]);
    s.src_table = src_table.into();
    s
}

// ============================================================================
// Query editor & objek (view/function/procedure)
// ============================================================================

use crate::{objects, query};

fn qrun(session: &str, conn: &str, sql: &str, mode: &str, confirmed: bool) -> query::RunResult {
    query::run(&query::RunSpec {
        session: session.into(),
        conn_id: conn.into(),
        db: "qtest".into(),
        sql: sql.into(),
        mode: mode.into(),
        max_rows: 2,
        offset: 0,
        confirmed,
        stop_on_error: None,
    })
    .unwrap_or_else(|e| panic!("query gagal: {e}"))
}

fn query_and_objects(conn: &str, label: &str) {
    let c = crate::store::get(conn).unwrap();
    let mut m = db::connect(&c, None).unwrap();
    for q in [
        "DROP DATABASE IF EXISTS qtest",
        "CREATE DATABASE qtest",
        "CREATE TABLE qtest.t (id INT PRIMARY KEY, v VARCHAR(20)) ENGINE=InnoDB",
        "INSERT INTO qtest.t VALUES (1,'a'),(2,'b'),(3,'c')",
    ] {
        m.query_drop(q).unwrap();
    }
    let s = format!("sess_{conn}");

    // Mode baca: SELECT jalan, maksimal 2 baris ditampilkan, total tetap dihitung.
    let r = qrun(&s, conn, "SELECT * FROM t ORDER BY id; SHOW TABLES", "read", false);
    assert_eq!(r.results.len(), 2, "[{label}]");
    assert_eq!(r.results[0].rows.len(), 2);
    assert_eq!(r.results[0].total_rows, 3);
    assert!(r.results[0].truncated);
    // Halaman berikutnya: offset melewati baris pertama, truncated mati di halaman terakhir.
    let page = |offset: usize| {
        query::run(&query::RunSpec {
            session: s.clone(),
            conn_id: conn.into(),
            db: "qtest".into(),
            sql: "SELECT id FROM t ORDER BY id".into(),
            mode: "read".into(),
            max_rows: 2,
            offset,
            confirmed: false,
            stop_on_error: None,
        })
        .unwrap()
    };
    let p2 = page(2);
    assert_eq!(p2.results[0].rows, vec![vec![Some("3".to_string())]], "[{label}]");
    assert!(!p2.results[0].truncated && p2.results[0].offset == 2 && p2.results[0].total_rows == 3);
    // Mode baca: statement tulis diblokir tanpa dieksekusi.
    let r = qrun(&s, conn, "SELECT 1; DELETE FROM t WHERE id=1", "read", false);
    assert!(r.blocked.is_some() && r.results.is_empty(), "[{label}]");

    // Mode transaksi: butuh konfirmasi, lalu Rollback membatalkan.
    let r = qrun(&s, conn, "DELETE FROM t", "tx", false);
    assert!(r.needs_confirm && r.plan[0].1.risk.is_some(), "[{label}] DELETE tanpa WHERE harus diminta konfirmasi");
    let r = qrun(&s, conn, "DELETE FROM t", "tx", true);
    assert_eq!(r.results[0].affected, 3);
    assert!(r.in_tx);
    let n: i64 = m.query_first("SELECT COUNT(*) FROM qtest.t").unwrap().unwrap();
    assert_eq!(n, 3, "[{label}] sesi lain belum melihat perubahan sebelum commit");
    // Selama transaksi terbuka, mode baca ditolak.
    assert!(query::run(&query::RunSpec {
        session: s.clone(),
        conn_id: conn.into(),
        db: "qtest".into(),
        sql: "SELECT 1".into(),
        mode: "read".into(),
        max_rows: 10,
        offset: 0,
        confirmed: false,
        stop_on_error: None
    })
    .is_err());
    query::finish(&s, false).unwrap();
    let n: i64 = m.query_first("SELECT COUNT(*) FROM qtest.t").unwrap().unwrap();
    assert_eq!(n, 3, "[{label}] rollback");
    // Commit menyimpan.
    qrun(&s, conn, "UPDATE t SET v='z' WHERE id=2", "tx", true);
    query::finish(&s, true).unwrap();
    let v: String = m.query_first("SELECT v FROM qtest.t WHERE id=2").unwrap().unwrap();
    assert_eq!(v, "z", "[{label}] commit");

    // Tabel MyISAM: mode transaksi memperingatkan bahwa Rollback tidak bisa membatalkan.
    m.query_drop("CREATE TABLE qtest.my (id INT PRIMARY KEY) ENGINE=MyISAM").unwrap();
    m.query_drop("INSERT INTO qtest.my VALUES (1),(2)").unwrap();
    let r = qrun(&s, conn, "DELETE FROM my WHERE id = 1", "tx", false);
    assert!(r.needs_confirm);
    assert!(r.plan[0].1.risk.as_deref().unwrap_or("").contains("MyISAM"), "[{label}] {:?}", r.plan);
    qrun(&s, conn, "DELETE FROM my WHERE id = 1", "tx", true);
    let warn = query::finish(&s, false).unwrap();
    assert!(warn.is_some(), "[{label}] rollback harus memperingatkan tabel non-transaksional");

    // Error berhenti di statement yang gagal; sisanya tidak dijalankan.
    let r = qrun(&s, conn, "SELECT 1; SELECT * FROM tidak_ada; SELECT 3", "read", false);
    assert!(r.results[1].error.is_some());
    assert_eq!(r.not_run, 1);

    // Procedure via DELIMITER (auto-commit) + CALL.
    let r = qrun(
        &s,
        conn,
        "DELIMITER $$\nCREATE PROCEDURE p_hitung(IN x INT)\nBEGIN\n  SELECT x * 2 AS hasil;\nEND$$\nDELIMITER ;\nCALL p_hitung(21);",
        "auto",
        true,
    );
    assert!(r.results.iter().all(|x| x.error.is_none()), "[{label}] {:?}", r.results);
    assert_eq!(r.results[1].rows[0][0].as_deref(), Some("42"));

    // Objek: daftar, DDL, simpan view baru, ubah, definisi salah ditolak & lama utuh, rename, drop.
    let list = objects::list(conn, "qtest").unwrap();
    assert!(list.iter().any(|o| o.kind == "PROCEDURE" && o.name == "p_hitung"));
    let save = |original: &str, sql: &str, kind: &str| {
        objects::save(&objects::SaveSpec {
            conn_id: conn.into(),
            db: "qtest".into(),
            kind: kind.into(),
            original: original.into(),
            sql: sql.into(),
            strip_definer: true,
        })
    };
    save("", "CREATE VIEW v_t AS SELECT id, v FROM t", "VIEW").unwrap();
    save("v_t", "CREATE VIEW v_t AS SELECT id, UPPER(v) AS v FROM t", "VIEW").unwrap();
    let up: String = m.query_first("SELECT v FROM qtest.v_t WHERE id=1").unwrap().unwrap();
    assert_eq!(up, "A");
    assert!(save("v_t", "CREATE VIEW v_t AS SELECT kolom_salah FROM t", "VIEW").is_err());
    let still: String = m.query_first("SELECT v FROM qtest.v_t WHERE id=1").unwrap().unwrap();
    assert_eq!(still, "A", "[{label}] view lama harus utuh setelah definisi salah");
    let ddl = objects::ddl(conn, "qtest", "VIEW", "v_t").unwrap();
    let l = ddl.to_lowercase();
    assert!(l.contains("upper") || l.contains("ucase"), "{ddl}");
    // Function: buat, ubah, definisi salah ditolak & fungsi lama tetap jalan.
    save("", "CREATE FUNCTION f_dobel(a INT) RETURNS INT DETERMINISTIC\nBEGIN\n  RETURN a * 2;\nEND", "FUNCTION").unwrap();
    let fsql = objects::ddl(conn, "qtest", "FUNCTION", "f_dobel").unwrap();
    save("f_dobel", &fsql.replace("a * 2", "a * 3"), "FUNCTION").unwrap();
    let x: i64 = m.query_first("SELECT qtest.f_dobel(5)").unwrap().unwrap();
    assert_eq!(x, 15, "[{label}]");
    assert!(save("f_dobel", "CREATE FUNCTION f_dobel(a INT) RETURNS INT\nBEGIN\n  RETURN a +* 2;\nEND", "FUNCTION").is_err());
    let x: i64 = m.query_first("SELECT qtest.f_dobel(5)").unwrap().unwrap();
    assert_eq!(x, 15, "[{label}] fungsi lama harus utuh");
    // Rename procedure.
    let psql = objects::ddl(conn, "qtest", "PROCEDURE", "p_hitung").unwrap();
    save("p_hitung", &psql.replace("p_hitung", "p_kali"), "PROCEDURE").unwrap();
    let names: Vec<String> = objects::list(conn, "qtest").unwrap().into_iter().map(|o| o.name).collect();
    assert!(names.contains(&"p_kali".to_string()) && !names.contains(&"p_hitung".to_string()), "[{label}] {names:?}");
    // Jalankan & pratinjau routine: beberapa result set + OUT/INOUT, mode baca saja aman.
    qrun(
        &s,
        conn,
        "DELIMITER $$\nCREATE PROCEDURE p_multi(IN a INT, OUT b INT, INOUT c VARCHAR(20))\nBEGIN\n  SELECT a AS x;\n  SELECT 'dua' AS y, 2 AS z;\n  SET b = a * 10;\n  SET c = CONCAT(c, '!');\nEND$$\nCREATE PROCEDURE p_tulis()\nBEGIN\n  INSERT INTO t (id, v) VALUES (99, 'x');\nEND$$\nCREATE PROCEDURE p_lolos()\nBEGIN\n  COMMIT;\n  SET SESSION TRANSACTION READ WRITE;\n  INSERT INTO t (id, v) VALUES (98, 'x');\nEND$$\nCREATE PROCEDURE p_bungkus()\nBEGIN\n  CALL p_lolos();\nEND$$\nDELIMITER ;",
        "auto",
        true,
    );
    // Editor query: CALL menampilkan semua result set.
    let r = qrun(&s, conn, "CALL p_multi(4, @b, @c)", "auto", true);
    assert_eq!(r.results[0].rows[0][0].as_deref(), Some("4"), "[{label}]");
    assert_eq!(r.results[0].extra_sets.len(), 1, "[{label}] {:?}", r.results[0]);
    assert_eq!(r.results[0].extra_sets[0].columns, vec!["y", "z"]);
    let ps = objects::params(conn, "qtest", "PROCEDURE", "p_multi").unwrap();
    assert_eq!(ps.iter().map(|p| p.mode.as_str()).collect::<Vec<_>>(), vec!["IN", "OUT", "INOUT"], "[{label}]");
    let rrun = |name: &str, kind: &str, args: Vec<Option<String>>, mode: &str, confirmed: bool| {
        objects::run(&objects::RoutineRunSpec {
            session: format!("it-rt-{label}"),
            conn_id: conn.into(),
            db: "qtest".into(),
            kind: kind.into(),
            name: name.into(),
            args,
            mode: mode.into(),
            max_rows: 100,
            confirmed,
        })
        .unwrap()
    };
    let r = rrun("p_multi", "PROCEDURE", vec![Some("7".into()), None, Some("hai".into())], "read", false);
    let res = r.result.as_ref().unwrap();
    assert!(res.error.is_none(), "[{label}] {res:?}");
    assert_eq!(res.rows[0][0].as_deref(), Some("7"));
    assert_eq!(res.extra_sets[0].rows[0], vec![Some("dua".to_string()), Some("2".to_string())]);
    assert_eq!(r.outs, vec![("b".to_string(), Some("70".to_string())), ("c".to_string(), Some("hai!".to_string()))], "[{label}]");
    let r = rrun("f_dobel", "FUNCTION", vec![Some("5".into())], "read", false);
    assert_eq!(r.result.unwrap().rows[0][0].as_deref(), Some("15"), "[{label}]");
    // Baca saja: tulisan ditolak server; procedure yang bisa lolos dari READ ONLY ditolak sebelum dijalankan.
    let r = rrun("p_tulis", "PROCEDURE", vec![], "read", false);
    assert!(r.result.unwrap().error.unwrap_or_default().contains("READ ONLY"), "[{label}]");
    assert!(rrun("p_lolos", "PROCEDURE", vec![], "read", false).blocked.is_some(), "[{label}]");
    assert!(rrun("p_bungkus", "PROCEDURE", vec![], "read", false).blocked.is_some(), "[{label}] procedure bersarang");
    let n: i64 = m.query_first("SELECT COUNT(*) FROM qtest.t WHERE id IN (98, 99)").unwrap().unwrap();
    assert_eq!(n, 0, "[{label}] mode baca saja tidak boleh menulis");
    // Auto-commit wajib konfirmasi dari backend.
    let r = rrun("p_tulis", "PROCEDURE", vec![], "auto", false);
    assert!(r.needs_confirm && r.result.is_none());
    let r = rrun("p_tulis", "PROCEDURE", vec![], "auto", true);
    assert!(r.result.unwrap().error.is_none(), "[{label}]");
    let n: i64 = m.query_first("SELECT COUNT(*) FROM qtest.t WHERE id = 99").unwrap().unwrap();
    assert_eq!(n, 1, "[{label}] auto-commit menulis");

    assert!(objects::drop(conn, "qtest", "VIEW", "v_t", "salah").is_err());
    objects::drop(conn, "qtest", "VIEW", "v_t", "v_t").unwrap();
    query::close(&s);
    eprintln!("[{label}] query & objek OK");
}

#[test]
fn it_query_and_objects_both_versions() {
    if !enabled() {
        return;
    }
    let _ = setup();
    query_and_objects("src", "MariaDB 10.1");
    query_and_objects("tgt", "MariaDB 11.4");

    // Query tersimpan & riwayat (lokal).
    for x in query::saved_list() {
        if x.name.eq_ignore_ascii_case("Cek pelanggan") {
            query::saved_delete(&x.id).unwrap();
        }
    }
    let q = query::saved_save(query::SavedQuery { name: "Cek pelanggan".into(), sql: "SELECT 1".into(), ..Default::default() }).unwrap();
    assert!(
        query::saved_save(query::SavedQuery { name: "cek PELANGGAN".into(), sql: "x".into(), ..Default::default() }).is_err(),
        "nama kembar ditolak"
    );
    assert!(query::saved_list().iter().any(|x| x.id == q.id));
    query::saved_delete(&q.id).unwrap();
    assert!(!query::saved_list().iter().any(|x| x.id == q.id));
}

// ============================================================================
// Edit data langsung di grid
// ============================================================================

use crate::grid;

fn grid_flow(conn: &str, label: &str) {
    let c = crate::store::get(conn).unwrap();
    let mut m = db::connect(&c, None).unwrap();
    for q in [
        "DROP DATABASE IF EXISTS gtest",
        "CREATE DATABASE gtest",
        "CREATE TABLE gtest.barang (id INT PRIMARY KEY AUTO_INCREMENT, nama VARCHAR(10) NOT NULL, harga DECIMAL(10,2) NULL, stok INT NOT NULL DEFAULT 0) ENGINE=InnoDB",
        "INSERT INTO gtest.barang (nama, harga, stok) VALUES ('Pupuk',1500.50,10),('Benih',200,5),('Alat',NULL,1)",
        "CREATE TABLE gtest.tanpa_pk (a INT, b INT) ENGINE=InnoDB",
        "CREATE VIEW gtest.v_barang AS SELECT id, nama FROM gtest.barang",
        "CREATE VIEW gtest.v_geser AS SELECT a.id, b.nama FROM gtest.barang a JOIN gtest.barang b ON b.id = a.id + 1",
        "CREATE ALGORITHM=TEMPTABLE VIEW gtest.v_temp AS SELECT a.id, b.nama FROM gtest.barang a JOIN gtest.barang b ON b.id = a.id + 1",
        "CREATE TABLE gtest.jual (id INT PRIMARY KEY, barang_id INT NULL, qty INT NOT NULL) ENGINE=InnoDB",
        "INSERT INTO gtest.jual VALUES (1, 1, 3), (2, 1, 4), (3, NULL, 5)",
    ] {
        m.query_drop(q).unwrap();
    }
    let s = format!("grid_{conn}");
    let run = |sql: &str| {
        query::run(&query::RunSpec {
            session: s.clone(),
            conn_id: conn.into(),
            db: "gtest".into(),
            sql: sql.into(),
            mode: "read".into(),
            max_rows: 100,
            offset: 0,
            confirmed: false,
            stop_on_error: None,
        })
        .unwrap()
        .results
        .remove(0)
    };
    // Bisa diedit
    let r = run("SELECT id, nama, harga, stok, stok * 2 AS dobel FROM barang ORDER BY id");
    let e = r.edit.clone().unwrap_or_else(|| panic!("[{label}] harus bisa diedit: {:?}", r.edit_reason));
    assert_eq!((e.table.as_str(), e.key.clone(), e.key_idx.clone()), ("barang", vec!["id".to_string()], vec![0]));
    assert!(e.columns[1].editable && !e.columns[4].editable, "[{label}] kolom hitungan harus terkunci");
    // Tidak bisa diedit
    for (sql, why) in [
        ("SELECT * FROM v_barang", "VIEW"),
        ("SELECT * FROM tanpa_pk", "PRIMARY KEY"),
        ("SELECT nama, COUNT(*) FROM barang GROUP BY nama", "GROUP"),
        ("SELECT nama FROM barang", "kunci"),
    ] {
        let r = run(sql);
        assert!(r.edit.is_none(), "[{label}] {sql} harus hanya-baca");
        assert!(r.edit_reason.as_deref().unwrap_or("").contains(why), "[{label}] {sql}: {:?}", r.edit_reason);
    }
    // Self-join di dalam subquery: `id` dan `nama` berasal dari baris berbeda.
    for sql in [
        "SELECT x.id, x.nama FROM (SELECT a.id, b.nama FROM barang a, barang b WHERE b.id = a.id + 1) x",
        "SELECT x.id, x.nama FROM (SELECT a.id, b.nama FROM barang a, barang b WHERE b.id = a.id + 1 LIMIT 5) x",
        "SELECT a.id, (SELECT b.nama FROM barang b WHERE b.id = a.id + 1) AS nama FROM barang a",
        "SELECT x.id, x.nama FROM (SELECT * FROM v_geser LIMIT 5) x",
        "SELECT x.id, x.nama FROM (SELECT * FROM v_geser) x",
        "SELECT v.id, v.nama FROM barang b JOIN v_temp v ON v.id = b.id",
    ] {
        let r = run(sql);
        assert!(!r.edit.is_some_and(|e| e.columns[1].editable), "[{label}] {sql}: `nama` milik baris lain, tidak boleh bisa diedit");
    }

    // JOIN: tiap tabel menjadi sumber sendiri; hanya kolomnya yang terbuka.
    let r = run("SELECT j.id, j.qty, b.id, b.nama FROM jual j LEFT JOIN barang b ON b.id = j.barang_id ORDER BY j.id");
    let src: Vec<_> = r.edit_sources.iter().map(|s| (s.label.as_str(), s.info.clone().unwrap())).collect();
    assert!(r.edit_join);
    assert_eq!(src.iter().map(|(l, i)| (*l, i.key_idx.clone())).collect::<Vec<_>>(), [("jual (j)", vec![0]), ("barang (b)", vec![2])]);
    assert_eq!(src[1].1.columns.iter().map(|c| c.editable).collect::<Vec<_>>(), [false, false, true, true], "[{label}]");
    // Self-join: dibedakan lewat alias.
    let r = run("SELECT a.id, a.nama, b.id, b.nama FROM barang a JOIN barang b ON b.id = a.id + 1");
    let idx: Vec<_> = r.edit_sources.iter().map(|s| (s.label.as_str(), s.info.as_ref().unwrap().key_idx.clone())).collect();
    assert_eq!(idx, [("barang (a)", vec![0]), ("barang (b)", vec![2])], "[{label}]");
    assert!(!r.edit_sources[0].info.as_ref().unwrap().columns[3].editable, "[{label}] kolom alias b tidak boleh ikut alias a");
    // Tabel yang sama di dua subquery tidak bisa dibedakan.
    let r = run("SELECT x.id, y.nama FROM (SELECT * FROM barang LIMIT 9) x JOIN (SELECT * FROM barang LIMIT 9) y ON y.id = x.id + 1");
    assert!(r.edit.is_none(), "[{label}] {:?}", r.edit_sources);

    let spec = |changes: Vec<grid::Change>, confirmed: bool| grid::GridSpec {
        conn_id: conn.into(),
        schema: "gtest".into(),
        table: "barang".into(),
        key: vec!["id".into()],
        changes,
        confirmed,
        ..Default::default()
    };
    let upd = |id: &str, col: &str, new: Option<&str>, old: Option<&str>| grid::Change {
        op: "update".into(),
        key: vec![Some(id.into())],
        set: vec![(col.into(), new.map(Into::into))],
        orig: vec![(col.into(), old.map(Into::into))],
    };

    // Pratinjau tanpa eksekusi
    let p = grid::apply(&spec(vec![upd("1", "nama", Some("Pupuk A"), Some("Pupuk"))], false)).unwrap();
    assert!(p.needs_confirm && p.statements[0].contains("UPDATE"));
    let n: String = m.query_first("SELECT nama FROM gtest.barang WHERE id=1").unwrap().unwrap();
    assert_eq!(n, "Pupuk", "[{label}] pratinjau tidak boleh mengubah data");

    // Update + set NULL + insert + delete dalam satu transaksi
    let r = grid::apply(&spec(
        vec![
            upd("1", "nama", Some("Pupuk A"), Some("Pupuk")),
            upd("2", "harga", None, Some("200.00")),
            grid::Change {
                op: "insert".into(),
                key: vec![],
                set: vec![("nama".into(), Some("Baru".into())), ("harga".into(), Some("9.99".into()))],
                orig: vec![],
            },
            grid::Change { op: "delete".into(), key: vec![Some("3".into())], set: vec![], orig: vec![] },
        ],
        true,
    ))
    .unwrap_or_else(|e| panic!("[{label}] {e}"));
    assert_eq!(r.applied, 4);
    let rows: Vec<(i64, String, Option<String>, i64)> =
        m.query("SELECT id, nama, CAST(harga AS CHAR), stok FROM gtest.barang ORDER BY id").unwrap();
    assert_eq!(rows.len(), 3, "[{label}] {rows:?}");
    assert_eq!(rows[0].1, "Pupuk A");
    assert_eq!(rows[1].2, None);
    assert_eq!((rows[2].1.as_str(), rows[2].2.as_deref(), rows[2].3), ("Baru", Some("9.99"), 0), "[{label}] insert memakai DEFAULT stok");

    // Strict mode: nilai terlalu panjang ditolak, tidak dipotong; semua di-rollback.
    let e = grid::apply(&spec(
        vec![upd("2", "stok", Some("7"), Some("5")), upd("1", "nama", Some("Nama yang terlalu panjang"), Some("Pupuk A"))],
        true,
    ))
    .unwrap_err();
    assert!(e.contains("ROLLBACK"), "[{label}] {e}");
    let stok: i64 = m.query_first("SELECT stok FROM gtest.barang WHERE id=2").unwrap().unwrap();
    assert_eq!(stok, 5, "[{label}] perubahan pertama harus ikut dibatalkan");

    // Konkurensi: baris diubah pihak lain sejak dimuat -> ditolak & rollback.
    m.query_drop("UPDATE gtest.barang SET nama='Diubah' WHERE id=1").unwrap();
    let e = grid::apply(&spec(vec![upd("2", "stok", Some("8"), Some("5")), upd("1", "nama", Some("Punyaku"), Some("Pupuk A"))], true))
        .unwrap_err();
    assert!(e.contains("SUDAH DIUBAH"), "[{label}] {e}");
    let (nama, stok): (String, i64) =
        m.query_first("SELECT (SELECT nama FROM gtest.barang WHERE id=1), (SELECT stok FROM gtest.barang WHERE id=2)").unwrap().unwrap();
    assert_eq!((nama.as_str(), stok), ("Diubah", 5), "[{label}]");

    // Kunci palsu dari frontend ditolak.
    let mut bad = spec(vec![upd("2", "stok", Some("1"), Some("5"))], true);
    bad.key = vec!["nama".into()];
    assert!(grid::apply(&bad).is_err());
    query::close(&s);
    eprintln!("[{label}] grid OK");
}

/// Tab Data DB Designer: pemotongan nilai besar di server, transaksi manual (Commit/Rollback),
/// dan edit grid Query Editor di dalam transaksi terbuka (sesi tanpa CLIENT_FOUND_ROWS).
fn data_tab_flow(conn: &str, label: &str) {
    use crate::designer::{self, TableDataReq};
    let c = crate::store::get(conn).unwrap();
    let mut m = db::connect(&c, None).unwrap();
    for q in [
        "DROP DATABASE IF EXISTS dtest",
        "CREATE DATABASE dtest",
        "CREATE TABLE dtest.t (id INT PRIMARY KEY AUTO_INCREMENT, nama VARCHAR(20) NOT NULL, harga DECIMAL(10,2) NULL, isi LONGTEXT NULL, foto BLOB NULL) ENGINE=InnoDB",
        "INSERT INTO dtest.t (nama, harga, isi, foto) VALUES ('Besar', 1500.50, REPEAT('x', 30000), REPEAT('a', 100)), ('Kecil', 200, 'pendek', NULL)",
    ] {
        m.query_drop(q).unwrap();
    }
    let req = |tx: Option<&str>| TableDataReq {
        conn_id: conn.into(),
        db_name: "dtest".into(),
        table: "t".into(),
        limit: 50,
        sort_col: "id".into(),
        sort_dir: "ASC".into(),
        tx_session: tx.map(Into::into),
        ..Default::default()
    };

    // 1. Nilai besar dipotong di server dan dikunci; nilai kecil utuh dan bisa diedit.
    let page = designer::table_data_query(&req(None)).unwrap();
    let edit = page.edit.clone().unwrap_or_else(|| panic!("[{label}] tab Data harus bisa diedit: {:?}", page.edit_reason));
    assert_eq!(edit.key, vec!["id".to_string()]);
    assert!(!edit.columns[4].editable, "[{label}] kolom BLOB harus terkunci");
    assert!(page.rows[0][3].as_deref().unwrap().ends_with("(lebih dari 20000 karakter)"), "[{label}]");
    assert!(page.locked_cells.contains(&(0, 3)), "[{label}] teks terpotong harus terkunci");
    assert!(!page.locked_cells.contains(&(1, 3)), "[{label}] teks pendek harus bisa diedit");
    assert_eq!(page.rows[1][3].as_deref(), Some("pendek"));

    let change = |id: &str, col: &str, new: &str, old: &str| grid::Change {
        op: "update".into(),
        key: vec![Some(id.into())],
        set: vec![(col.into(), Some(new.into()))],
        orig: vec![(col.into(), Some(old.into()))],
    };
    let spec = |changes: Vec<grid::Change>, session: &str| grid::GridSpec {
        conn_id: conn.into(),
        schema: "dtest".into(),
        table: "t".into(),
        key: vec!["id".into()],
        changes,
        confirmed: true,
        session: Some(session.into()),
        update_only: false,
    };
    let nama2 = |m: &mut mysql::Conn| -> String { m.query_first("SELECT nama FROM dtest.t WHERE id=2").unwrap().unwrap() };

    // 2. Transaksi tab Data: perubahan terlihat di sesi transaksi saja, lalu ROLLBACK.
    let sess = format!("dtx_{conn}");
    query::begin_tx(&sess, conn, "dtest").unwrap();
    let r = grid::apply(&spec(vec![change("2", "nama", "Sementara", "Kecil")], &sess)).unwrap();
    assert_eq!(r.applied, 1);
    let in_tx = designer::table_data_query(&req(Some(&sess))).unwrap();
    assert_eq!(in_tx.rows[1][1].as_deref(), Some("Sementara"), "[{label}] sesi transaksi melihat perubahannya");
    assert_eq!(nama2(&mut m), "Kecil", "[{label}] sesi lain belum melihat perubahan");
    // Batch gagal di dalam transaksi: hanya batch itu yang batal (SAVEPOINT), transaksi tetap hidup.
    let e = grid::apply(&spec(vec![change("2", "nama", "Lagi", "BUKAN-NILAI-LAMA")], &sess)).unwrap_err();
    assert!(e.contains("SAVEPOINT"), "[{label}] {e}");
    let still = designer::table_data_query(&req(Some(&sess))).unwrap();
    assert_eq!(still.rows[1][1].as_deref(), Some("Sementara"), "[{label}] perubahan sebelumnya tetap ada di transaksi");
    query::finish(&sess, false).unwrap();
    assert_eq!(nama2(&mut m), "Kecil", "[{label}] ROLLBACK harus membatalkan");

    // 3. Transaksi tab Data: COMMIT menyimpan permanen.
    query::begin_tx(&sess, conn, "dtest").unwrap();
    grid::apply(&spec(vec![change("2", "nama", "Permanen", "Kecil")], &sess)).unwrap();
    query::finish(&sess, true).unwrap();
    query::close(&sess);
    assert_eq!(nama2(&mut m), "Permanen", "[{label}] COMMIT harus tersimpan");

    // 4. Query Editor mode Transaksi: nilai baru yang sama secara numerik (1500.50 → 1500.5) tidak boleh
    //    dianggap "baris tidak ditemukan" walau sesi editor tidak memakai CLIENT_FOUND_ROWS.
    let qs = format!("qtx_{conn}");
    query::run(&query::RunSpec {
        session: qs.clone(),
        conn_id: conn.into(),
        db: "dtest".into(),
        sql: "SELECT id, harga FROM t".into(),
        mode: "tx".into(),
        max_rows: 10,
        offset: 0,
        confirmed: false,
        stop_on_error: None,
    })
    .unwrap();
    assert!(query::status(&qs), "[{label}] sesi editor harus dalam transaksi");
    let r = grid::apply(&spec(vec![change("1", "harga", "1500.5", "1500.50")], &qs))
        .unwrap_or_else(|e| panic!("[{label}] update bernilai sama di transaksi editor gagal: {e}"));
    assert_eq!(r.applied, 1);
    query::finish(&qs, false).unwrap();
    query::close(&qs);
    eprintln!("[{label}] tab Data OK");
}

#[test]
fn it_grid_edit_both_versions() {
    if !enabled() {
        return;
    }
    let _ = setup();
    grid_flow("src", "MariaDB 10.1");
    grid_flow("tgt", "MariaDB 11.4");
    data_tab_flow("src", "MariaDB 10.1");
    data_tab_flow("tgt", "MariaDB 11.4");
}

// ============================================================================
// TLS: verifikasi sertifikat (butuh ADS_TLS_DIR + server di 3393 & 3394)
// ============================================================================

#[test]
fn it_tls_modes() {
    let Ok(dir) = std::env::var("ADS_TLS_DIR") else { return };
    let cfg = |port: u16, mode: &str, ca: &str| ConnConfig {
        id: String::new(),
        name: "tls".into(),
        host: "127.0.0.1".into(),
        port,
        user: "root".into(),
        pass: std::env::var("ADS_PW").unwrap_or_default(),
        tls_mode: mode.into(),
        tls_ca: if ca.is_empty() { String::new() } else { format!("{dir}/{ca}") },
        ..Default::default()
    };
    let try_conn = |c: ConnConfig| -> Result<(String, String), String> {
        let mut m = db::connect(&c, None)?;
        Ok(db::tls_status(&mut m))
    };
    // Server dengan sertifikat yang cocok (IP 127.0.0.1)
    let (ver, cipher) = try_conn(cfg(3393, "verify", "ca.pem")).expect("verify + CA benar harus berhasil");
    assert!(!ver.is_empty() && !cipher.is_empty(), "sesi harus terenkripsi");
    eprintln!("TLS verify OK: {ver} {cipher}");
    let e = try_conn(cfg(3393, "verify", "")).unwrap_err();
    eprintln!("verify tanpa CA ditolak: {}", e.lines().next().unwrap_or(""));
    assert!(e.contains("Verifikasi sertifikat TLS gagal"), "harus memberi petunjuk TLS: {e}");
    assert!(try_conn(cfg(3393, "verify", "other-ca.pem")).is_err(), "CA lain harus ditolak");
    assert!(try_conn(cfg(3393, "off", "")).is_err(), "server mewajibkan TLS");
    assert!(try_conn(cfg(3393, "insecure", "")).is_ok());
    // Server dengan sertifikat untuk nama host lain
    let e = try_conn(cfg(3394, "verify", "ca.pem")).unwrap_err();
    eprintln!("nama host salah ditolak: {}", e.lines().next().unwrap_or(""));
    let (ver, _) = try_conn(cfg(3394, "verify_ca", "ca.pem")).expect("verify_ca mengabaikan nama host");
    assert!(!ver.is_empty());
    assert!(try_conn(cfg(3394, "verify_ca", "other-ca.pem")).is_err(), "verify_ca tetap memeriksa rantai CA");
    // Validasi profil
    assert!(crate::store::validate_tls(&cfg(3393, "verify_ca", "")).is_err());
    assert!(crate::store::validate_tls(&cfg(3393, "verify", "tidak-ada.pem")).is_err());
    // Profil lama `tls: true` diperlakukan sebagai "insecure" (perilaku sebelumnya), bukan diam-diam berubah.
    let legacy = ConnConfig { tls: true, ..Default::default() };
    assert_eq!(legacy.tls_effective(), "insecure");
}

// ============================================================================
// Lookup: kunci teks / id lama → id baru (gaya Laravel)
// ============================================================================

fn lookup_map(target: &str, sources: &[&str], steps: &[(&str, &str, &[&str], &str)], on_missing: &str) -> Mapping {
    Mapping {
        target: target.into(),
        mode: "lookup".into(),
        sources: sources.iter().map(|s| s.to_string()).collect(),
        lookup: steps
            .iter()
            .map(|(side, table, m, r)| crate::transfer::LookupStep {
                side: side.to_string(),
                table: table.to_string(),
                match_cols: m.iter().map(|s| s.to_string()).collect(),
                result_col: r.to_string(),
            })
            .collect(),
        on_missing: on_missing.into(),
        ..Default::default()
    }
}

#[test]
fn it_transfer_lookup() {
    if !enabled() {
        return;
    }
    let (mut src, mut tgt) = setup();
    let log = |p: transfer::Progress| eprintln!("  [{}] {}", p.stage, p.message);
    for q in [
        "CREATE TABLE legacy.kota_lama (id_lama INT PRIMARY KEY, keterangan VARCHAR(50) NOT NULL) ENGINE=InnoDB",
        "INSERT INTO legacy.kota_lama VALUES (7,'Jakarta'),(8,' surabaya '),(9,'Medan')",
        // Nilai teks beda spasi/huruf, NULL, dan satu kota yang tidak ada (Bogor / id 99).
        "CREATE TABLE legacy.alamat_lama (id INT PRIMARY KEY, kota VARCHAR(50) NULL, kota_id_lama INT NULL, jalan VARCHAR(100)) ENGINE=InnoDB",
        "INSERT INTO legacy.alamat_lama VALUES (1,'jakarta ',7,'Sudirman'),(2,'SURABAYA',8,'Tunjungan'),(3,'Jakarta',7,'Thamrin'),(4,NULL,NULL,'Tanpa kota'),(5,'Bogor',99,'Pajajaran')",
        "CREATE TABLE legacy.pegawai_lama (id INT PRIMARY KEY, wil VARCHAR(5) NOT NULL, kd VARCHAR(5) NOT NULL) ENGINE=InnoDB",
        "INSERT INTO legacy.pegawai_lama VALUES (1,'JK','02'),(2,'sb',' 01'),(3,'JK','01')",
    ] {
        src.query_drop(q).unwrap_or_else(|e| panic!("seed gagal: {e}\n{q}"));
    }
    for q in [
        "CREATE TABLE app.kotas (id INT AUTO_INCREMENT PRIMARY KEY, nama VARCHAR(50) NOT NULL, UNIQUE KEY (nama)) ENGINE=InnoDB",
        "CREATE TABLE app.alamats (id INT PRIMARY KEY, kota_id INT NULL, nama_kota VARCHAR(50) NULL, jalan VARCHAR(100),
            CONSTRAINT fk_alamats_kota FOREIGN KEY (kota_id) REFERENCES app.kotas (id)) ENGINE=InnoDB",
        "CREATE TABLE app.kota_alias (id INT AUTO_INCREMENT PRIMARY KEY, nama VARCHAR(50) COLLATE utf8mb4_bin NOT NULL, UNIQUE KEY (nama)) ENGINE=InnoDB",
        "INSERT INTO app.kota_alias (nama) VALUES ('Jakarta'),('jakarta')",
        "CREATE TABLE app.cabang (id INT AUTO_INCREMENT PRIMARY KEY, kode_wil VARCHAR(5) NOT NULL, kode VARCHAR(5) NOT NULL, UNIQUE KEY (kode_wil, kode)) ENGINE=InnoDB",
        "INSERT INTO app.cabang (kode_wil, kode) VALUES ('JK','01'),('JK','02'),('SB','01')",
        "CREATE TABLE app.pegawai (id INT PRIMARY KEY, cabang_id INT NOT NULL) ENGINE=InnoDB",
    ] {
        tgt.query_drop(q).unwrap_or_else(|e| panic!("seed tujuan gagal: {e}\n{q}"));
    }
    seed_valuemap(&mut src, &mut tgt); // dipakai E2E UI (langkah "ganti nilai")
    seed_firstfilled(&mut src, &mut tgt); // dipakai E2E UI (langkah "kolom terisi")
    seed_skip(&mut src, &mut tgt); // dipakai E2E UI (langkah "bantuan perbaikan")
    let child = |maps: Vec<Mapping>| TransferSpec {
        src_table: "alamat_lama".into(),
        ..spec("alamats", [vec![map("id", "column", &["id"], &[]), map("jalan", "column", &["jalan"], &[])], maps].concat())
    };
    let kota_ids = |tgt: &mut mysql::Conn| -> Vec<(i32, Option<i32>, Option<String>)> {
        tgt.query("SELECT a.id, a.kota_id, k.nama FROM app.alamats a LEFT JOIN app.kotas k ON k.id = a.kota_id ORDER BY a.id").unwrap()
    };

    // 1. Induk dulu: id baru dibuat AUTO_INCREMENT.
    let parent = TransferSpec { src_table: "kota_lama".into(), ..spec("kotas", vec![map("nama", "column", &["keterangan"], &["trim"])]) };
    let r = transfer::execute(&parent, "it", &log);
    assert_eq!(r.verdict, "TERVERIFIKASI", "{:#?}", r);

    // 2. Anak, lookup teks → id. 'Bogor' tidak ada → default blokir, tujuan tidak berubah.
    let blocked = child(vec![lookup_map("kota_id", &["kota"], &[("tgt", "kotas", &["nama"], "id")], "")]);
    let r = transfer::execute(&blocked, "it", &log);
    assert!(r.error.is_some(), "harus diblokir: {:#?}", r);
    assert!(r.issues.iter().any(|i| i.level == "error" && i.category == "lookup" && i.message.contains("'bogor'")), "{:#?}", r.issues);
    assert_eq!(db::count_rows(&mut tgt, "app", "alamats").unwrap(), 0);

    // 3. Mode isi NULL: 'Bogor' → NULL, sisanya id yang benar; verifikasi balik tetap identik.
    let r = transfer::execute(&child(vec![lookup_map("kota_id", &["kota"], &[("tgt", "kotas", &["nama"], "id")], "null")]), "it", &log);
    assert_eq!(r.verdict, "TERVERIFIKASI", "{:#?}", r);
    assert!(r.issues.iter().any(|i| i.level == "warn" && i.category == "lookup"));
    let expect = |names: [Option<&str>; 5]| -> Vec<Option<String>> { names.iter().map(|n| n.map(String::from)).collect() };
    let got: Vec<Option<String>> = kota_ids(&mut tgt).into_iter().map(|(_, _, n)| n).collect();
    assert_eq!(got, expect([Some("Jakarta"), Some("surabaya"), Some("Jakarta"), None, None]));

    // 4. Rantai asal → tujuan (id lama → keterangan → id baru) + lookup yang berakhir di asal (nama_kota).
    tgt.query_drop("DELETE FROM app.alamats").unwrap();
    let chain = child(vec![
        lookup_map(
            "kota_id",
            &["kota_id_lama"],
            &[("src", "kota_lama", &["id_lama"], "keterangan"), ("tgt", "kotas", &["nama"], "id")],
            "null",
        ),
        lookup_map("nama_kota", &["kota_id_lama"], &[("src", "kota_lama", &["id_lama"], "keterangan")], "null"),
    ]);
    let pf = transfer::preflight(&chain, true).unwrap();
    assert!(pf.can_run, "{:#?}", pf.issues);
    let r = transfer::execute(&chain, "it", &log);
    assert_eq!(r.verdict, "TERVERIFIKASI", "{:#?}", r);
    let got: Vec<Option<String>> = kota_ids(&mut tgt).into_iter().map(|(_, _, n)| n).collect();
    assert_eq!(got, expect([Some("Jakarta"), Some("surabaya"), Some("Jakarta"), None, None]));
    let nk: Option<String> = tgt.query_first("SELECT nama_kota FROM app.alamats WHERE id=2").unwrap().unwrap();
    assert_eq!(nk.as_deref(), Some(" surabaya "), "hasil lookup asal disalin apa adanya");

    // 5. Ambigu: 'Jakarta' dan 'jakarta' sama bila huruf diabaikan → diblokir; mode persis tidak ambigu.
    tgt.query_drop("DELETE FROM app.alamats").unwrap();
    let amb = child(vec![lookup_map("kota_id", &["kota"], &[("tgt", "kota_alias", &["nama"], "id")], "null")]);
    let pf = transfer::preflight(&amb, true).unwrap();
    assert!(!pf.can_run && pf.issues.iter().any(|i| i.level == "error" && i.message.contains("ambigu")), "{:#?}", pf.issues);
    let mut exact = amb.clone();
    exact.mappings.last_mut().unwrap().match_mode = "exact".into();
    let pf = transfer::preflight(&exact, true).unwrap();
    assert!(pf.can_run, "{:#?}", pf.issues);

    // 6. Kunci gabungan (kode_wil + kode), dengan spasi/huruf berbeda.
    let peg = TransferSpec {
        src_table: "pegawai_lama".into(),
        ..spec(
            "pegawai",
            vec![
                map("id", "column", &["id"], &[]),
                lookup_map("cabang_id", &["wil", "kd"], &[("tgt", "cabang", &["kode_wil", "kode"], "id")], ""),
            ],
        )
    };
    let r = transfer::execute(&peg, "it", &log);
    assert_eq!(r.verdict, "TERVERIFIKASI", "{:#?}", r);
    let rows: Vec<(i32, String, String)> =
        tgt.query("SELECT p.id, c.kode_wil, c.kode FROM app.pegawai p JOIN app.cabang c ON c.id = p.cabang_id ORDER BY p.id").unwrap();
    assert_eq!(rows, vec![(1, "JK".into(), "02".into()), (2, "SB".into(), "01".into()), (3, "JK".into(), "01".into())]);

    // 6b. Nilai kosong/spasi: tanpa opsi → "tidak ketemu" (blokir); dengan "kosong → NULL" lolos, nilai salah tetap memblokir.
    src.query_drop("CREATE TABLE legacy.alamat_kosong (id INT PRIMARY KEY, kota VARCHAR(50) NULL) ENGINE=InnoDB").unwrap();
    src.query_drop("INSERT INTO legacy.alamat_kosong VALUES (1,'Jakarta'),(2,''),(3,'   ')").unwrap();
    let mk_empty = |empty: bool| {
        let mut l = lookup_map("kota_id", &["kota"], &[("tgt", "kotas", &["nama"], "id")], "");
        l.empty_as_null = empty;
        TransferSpec { src_table: "alamat_kosong".into(), ..spec("alamats", vec![map("id", "column", &["id"], &[]), l]) }
    };
    assert!(!transfer::preflight(&mk_empty(false), true).unwrap().can_run);
    let pf = transfer::preflight(&mk_empty(true), true).unwrap();
    assert!(pf.can_run, "{:#?}", pf.issues);
    src.query_drop("INSERT INTO legacy.alamat_kosong VALUES (4,'Bogor')").unwrap();
    assert!(!transfer::preflight(&mk_empty(true), true).unwrap().can_run, "nilai yang salah tetap memblokir");

    // 7. Kolom hasil tujuan harus PRIMARY/UNIQUE satu kolom.
    let bad = child(vec![lookup_map("kota_id", &["kota"], &[("tgt", "cabang", &["kode"], "kode_wil")], "null")]);
    assert!(transfer::preflight(&bad, false).err().unwrap_or_default().contains("PRIMARY KEY atau UNIQUE"));
}

// ============================================================================
// Ganti nilai: kode lama → nilai enum yang didefinisikan di kode aplikasi (kolom varchar)
// ============================================================================

fn value_map(target: &str, source: &str, pairs: &[(&str, Option<&str>)], on_missing: &str, match_mode: &str) -> Mapping {
    Mapping {
        target: target.into(),
        mode: "valuemap".into(),
        sources: vec![source.into()],
        value_map: pairs.iter().map(|(f, t)| crate::transfer::ValueMapEntry { from: f.to_string(), to: t.map(String::from) }).collect(),
        on_missing: on_missing.into(),
        match_mode: match_mode.into(),
        ..Default::default()
    }
}

/// Data uji "ganti nilai". Juga dipanggil it_transfer_lookup (test terakhir) agar tabelnya masih ada untuk E2E UI.
fn seed_valuemap(src: &mut mysql::Conn, tgt: &mut mysql::Conn) {
    for q in [
        // VARCHAR (bukan CHAR): CHAR membuang spasi di ujung sehingga 'k ' akan tersimpan sebagai 'k'.
        "CREATE TABLE legacy.peg_lama (id INT PRIMARY KEY, agama VARCHAR(4) NULL, jk TINYINT NULL) ENGINE=InnoDB",
        // Kode: I=islam, K=kristen, 'k ' (spasi, huruf kecil), 7 = kode tak dikenal, '' = kosong, NULL.
        "INSERT INTO legacy.peg_lama VALUES (1,'I',1),(2,'K',2),(3,'k ',1),(4,'H',2),(5,'7',1),(6,'',2),(7,NULL,NULL),(8,'I',1)",
    ] {
        src.query_drop(q).unwrap_or_else(|e| panic!("seed gagal: {e}\n{q}"));
    }
    for q in [
        "CREATE TABLE app.pegawai2 (id INT PRIMARY KEY, religion VARCHAR(10) NULL, gender VARCHAR(10) NULL) ENGINE=InnoDB",
        "CREATE TABLE app.pegawai3 (id INT PRIMARY KEY, religion VARCHAR(10) NOT NULL) ENGINE=InnoDB",
        "CREATE TABLE app.pegawai4 (id INT PRIMARY KEY, religion VARCHAR(3) NULL) ENGINE=InnoDB",
    ] {
        tgt.query_drop(q).unwrap_or_else(|e| panic!("seed tujuan gagal: {e}\n{q}"));
    }
}

// Diberi nama "gantinilai" agar berjalan SEBELUM it_transfer_lookup (urut abjad): E2E UI memakai data test yang terakhir.
#[test]
fn it_transfer_gantinilai() {
    if !enabled() {
        return;
    }
    let (mut src, mut tgt) = setup();
    let log = |p: transfer::Progress| eprintln!("  [{}] {}", p.stage, p.message);
    seed_valuemap(&mut src, &mut tgt);
    let agama: &[(&str, Option<&str>)] = &[("I", Some("islam")), ("K", Some("kristen")), ("H", Some("hindu")), ("7", Some("lainnya"))];
    let jk: &[(&str, Option<&str>)] = &[("1", Some("laki-laki")), ("2", Some("perempuan"))];
    let mk = |on_missing: &str, mode: &str| TransferSpec {
        src_table: "peg_lama".into(),
        ..spec(
            "pegawai2",
            vec![
                map("id", "column", &["id"], &[]),
                value_map("religion", "agama", agama, on_missing, mode),
                value_map("gender", "jk", jk, "keep", "loose"),
            ],
        )
    };
    let rows = |tgt: &mut mysql::Conn| -> Vec<(i32, Option<String>, Option<String>)> {
        tgt.query("SELECT id, religion, gender FROM app.pegawai2 ORDER BY id").unwrap()
    };

    // 1. Default blokir: '' tidak terdaftar → validasi menolak, tujuan tidak berubah.
    let pf = transfer::preflight(&mk("", ""), true).unwrap();
    assert!(!pf.can_run, "{:#?}", pf.issues);
    let issue = pf.issues.iter().find(|i| i.level == "error" && i.category == "ganti-nilai").expect("temuan ganti-nilai");
    assert!(
        issue.message.contains("1 nilai asal belum terdaftar di pemetaan (1 baris)") && issue.message.contains("''"),
        "{}",
        issue.message
    );
    let r = transfer::execute(&mk("", ""), "it", &log);
    assert!(r.error.is_some());
    assert_eq!(db::count_rows(&mut tgt, "app", "pegawai2").unwrap(), 0);

    // 1b. "Nilai kosong → NULL": '' tidak perlu didaftarkan dan tidak lagi memblokir (mode blokir tetap aktif).
    let mut empty = mk("", "");
    for m in empty.mappings.iter_mut().filter(|m| m.target == "religion") {
        m.empty_as_null = true;
    }
    let pf = transfer::preflight(&empty, true).unwrap();
    assert!(pf.can_run, "{:#?}", pf.issues);

    // 2. Isi NULL: '' → NULL; 'k ' cocok dengan 'K' (spasi & huruf diabaikan); terverifikasi.
    let r = transfer::execute(&mk("null", ""), "it", &log);
    assert_eq!(r.verdict, "TERVERIFIKASI", "{:#?}", r);
    assert!(r.issues.iter().any(|i| i.level == "warn" && i.category == "ganti-nilai"));
    let got = rows(&mut tgt);
    let s = |x: &str| Some(x.to_string());
    assert_eq!(
        got,
        vec![
            (1, s("islam"), s("laki-laki")),
            (2, s("kristen"), s("perempuan")),
            (3, s("kristen"), s("laki-laki")),
            (4, s("hindu"), s("perempuan")),
            (5, s("lainnya"), s("laki-laki")),
            (6, None, s("perempuan")),
            (7, None, None),
            (8, s("islam"), s("laki-laki")),
        ]
    );

    // 3. Mode persis: 'k ' tidak cocok dengan 'K' → tidak terdaftar.
    tgt.query_drop("DELETE FROM app.pegawai2").unwrap();
    let pf = transfer::preflight(&mk("null", "exact"), true).unwrap();
    let msg = pf.issues.iter().find(|i| i.category == "ganti-nilai").map(|i| i.message.clone()).unwrap_or_default();
    assert!(msg.contains("2 nilai asal belum terdaftar") && msg.contains("'k '"), "{msg}");

    // 4. "Biarkan": kode tak terdaftar masuk apa adanya ('' tetap '').
    let mut keep = mk("keep", "");
    keep.mappings.retain(|m| m.target != "gender");
    let r = transfer::execute(&keep, "it", &log);
    assert_eq!(r.verdict, "TERVERIFIKASI", "{:#?}", r);
    let rel: Vec<Option<String>> = tgt.query("SELECT religion FROM app.pegawai2 ORDER BY id").unwrap();
    assert_eq!(rel[5], s(""), "kode kosong dibiarkan");

    // Daftar nilai untuk UI: dikelompokkan per byte ('K' dan 'k ' terpisah), NULL dihitung sendiri.
    let dv = transfer::distinct_values("src", "legacy", "peg_lama", "agama", 100).unwrap();
    assert!(!dv.truncated);
    let get = |v: Option<&str>| dv.values.iter().find(|x| x.value.as_deref() == v).map(|x| x.count);
    assert_eq!((get(Some("I")), get(Some("K")), get(Some("k ")), get(Some("")), get(None)), (Some(2), Some(1), Some(1), Some(1), Some(1)));
    assert!(transfer::distinct_values("src", "legacy", "peg_lama", "tidak_ada", 10).is_err());
    assert!(transfer::distinct_values("src", "legacy", "peg_lama", "agama", 2).unwrap().truncated);

    // 4b. Kolom tujuan terlalu pendek: error menyebut jumlah baris dan contoh (kunci primer, nilai, panjang).
    let short = TransferSpec {
        src_table: "peg_lama".into(),
        ..spec("pegawai4", vec![map("id", "column", &["id"], &[]), value_map("religion", "agama", agama, "null", "")])
    };
    let pf = transfer::preflight(&short, true).unwrap();
    let msg = pf.issues.iter().find(|i| i.category == "panjang").map(|i| i.message.clone()).unwrap_or_default();
    assert!(
        msg.contains("baris melebihi") && msg.contains("[id=1, religion=islam (5 karakter)]") && msg.contains("jangan sekadar memperbesar"),
        "{msg}"
    );

    // 4c. "Lebih panjang → NULL": 'kristen'/'lainnya' (> 3) jadi NULL, sisanya ('---' 3 karakter) tetap; terverifikasi.
    let mut ov = TransferSpec {
        src_table: "peg_lama".into(),
        ..spec(
            "pegawai4",
            vec![
                map("id", "column", &["id"], &[]),
                value_map(
                    "religion",
                    "agama",
                    &[("I", Some("isl")), ("K", Some("kristen")), ("H", Some("hin")), ("7", Some("lainnya"))],
                    "null",
                    "",
                ),
            ],
        )
    };
    let blocked = transfer::preflight(&ov, true).unwrap();
    assert!(!blocked.can_run, "tanpa opsi tetap memblokir");
    ov.mappings[1].on_overflow = "null".into();
    let pf = transfer::preflight(&ov, true).unwrap();
    assert!(pf.can_run, "{:#?}", pf.issues);
    let w = pf.issues.iter().find(|i| i.level == "warn" && i.category == "panjang").map(|i| i.message.clone()).unwrap_or_default();
    assert!(w.contains("3 baris lebih panjang") && w.contains("religion=kristen (7 karakter)"), "{w}");
    let r = transfer::execute(&ov, "it", &log);
    assert_eq!(r.verdict, "TERVERIFIKASI", "{:#?}", r);
    let got: Vec<(i32, Option<String>)> = tgt.query("SELECT id, religion FROM app.pegawai4 ORDER BY id").unwrap();
    assert_eq!(got[0], (1, Some("isl".into())));
    assert_eq!(got[1], (2, None), "kristen (7) > 3 → NULL");
    assert_eq!(got[3], (4, Some("hin".into())));
    // Kolom tujuan NOT NULL: opsi ditolak.
    let mut nn2 = ov.clone();
    nn2.tgt_table = "pegawai3".into();
    assert!(transfer::preflight(&nn2, false).err().unwrap_or_default().contains("NOT NULL"));

    // 5. Kolom tujuan NOT NULL: nilai NULL/isi NULL ditolak sebelum transfer.
    let nn = TransferSpec {
        src_table: "peg_lama".into(),
        ..spec("pegawai3", vec![map("id", "column", &["id"], &[]), value_map("religion", "agama", agama, "null", "")])
    };
    assert!(transfer::preflight(&nn, false).err().unwrap_or_default().contains("NOT NULL"));
}

// ============================================================================
// Kolom terisi pertama: 3 kolom tanggal (tgk/tgp/tph) → exit_type + exit_date
// ============================================================================

/// Data uji "kolom terisi". Juga dipanggil it_transfer_lookup (test terakhir) agar tabelnya masih ada untuk E2E UI.
fn seed_firstfilled(src: &mut mysql::Conn, tgt: &mut mysql::Conn) {
    for q in [
        "CREATE TABLE legacy.peg_keluar (id INT PRIMARY KEY, tgk DATE NULL, tgp DATE NULL, tph DATE NULL) ENGINE=InnoDB",
        // 1 resign · 2 pensiun · 3 phk · 4 belum keluar (semua NULL) · 5 tanggal nol di tgk dan pensiun di tgp ·
        // 6 bentrok: resign dan phk sama-sama terisi.
        "INSERT INTO legacy.peg_keluar VALUES (1,'2020-03-01',NULL,NULL),(2,NULL,'2021-07-15',NULL),(3,NULL,NULL,'2022-11-30'),\
         (4,NULL,NULL,NULL),(5,'0000-00-00','2023-05-05',NULL),(6,'2019-01-01',NULL,'2019-02-02')",
    ] {
        src.query_drop(q).unwrap_or_else(|e| panic!("seed gagal: {e}\n{q}"));
    }
    for q in [
        "CREATE TABLE app.pegawai_keluar (id INT PRIMARY KEY, exit_type VARCHAR(12) NULL, exit_date DATE NULL) ENGINE=InnoDB",
        "CREATE TABLE app.pegawai_keluar2 (id INT PRIMARY KEY, exit_type VARCHAR(12) NOT NULL, exit_date DATE NULL) ENGINE=InnoDB",
    ] {
        tgt.query_drop(q).unwrap_or_else(|e| panic!("seed tujuan gagal: {e}\n{q}"));
    }
}

fn first_filled(target: &str, labels: &[(&str, &str)], on_conflict: &str) -> Mapping {
    Mapping {
        target: target.into(),
        mode: "firstfilled".into(),
        sources: ["tgk", "tgp", "tph"].iter().map(|s| s.to_string()).collect(),
        value_map: labels.iter().map(|(f, t)| crate::transfer::ValueMapEntry { from: f.to_string(), to: Some(t.to_string()) }).collect(),
        on_conflict: on_conflict.into(),
        ..Default::default()
    }
}

// Nama "firstfilled" agar berjalan SEBELUM it_transfer_lookup (urut abjad): E2E UI memakai data test yang terakhir.
#[test]
fn it_transfer_firstfilled() {
    if !enabled() {
        return;
    }
    let (mut src, mut tgt) = setup();
    let log = |p: transfer::Progress| eprintln!("  [{}] {}", p.stage, p.message);
    seed_firstfilled(&mut src, &mut tgt);
    let labels: &[(&str, &str)] = &[("tgk", "resigned"), ("tgp", "retired"), ("tph", "terminated")];
    let mk = |target_table: &str, on_conflict: &str| TransferSpec {
        src_table: "peg_keluar".into(),
        ..spec(
            target_table,
            vec![
                map("id", "column", &["id"], &[]),
                first_filled("exit_type", labels, on_conflict),
                first_filled("exit_date", &[], on_conflict),
            ],
        )
    };
    let rows = |tgt: &mut mysql::Conn| -> Vec<(i32, Option<String>, Option<String>)> {
        tgt.query("SELECT id, exit_type, CAST(exit_date AS CHAR) FROM app.pegawai_keluar ORDER BY id").unwrap()
    };

    // 1. Baris 6 punya resign DAN phk → diblokir, dilaporkan per kolom tujuan beserta contohnya.
    let pf = transfer::preflight(&mk("pegawai_keluar", ""), true).unwrap();
    assert!(!pf.can_run, "{:#?}", pf.issues);
    let issue = pf.issues.iter().find(|i| i.level == "error" && i.category == "kolom-terisi").expect("temuan kolom-terisi");
    assert!(
        issue.message.contains("1 baris terisi bersamaan di tgk + tph") && issue.message.contains("[id=6, tgk=2019-01-01, tph=2019-02-02]"),
        "{}",
        issue.message
    );
    assert_eq!(pf.ff_conflicts.len(), 2, "satu per kolom tujuan");
    let c = &pf.ff_conflicts[0];
    assert_eq!((c.cols.clone(), c.rows, c.pick.clone()), (vec!["tgk".to_string(), "tph".to_string()], 1, None));
    assert!(transfer::execute(&mk("pegawai_keluar", ""), "it", &log).error.is_some());
    assert_eq!(db::count_rows(&mut tgt, "app", "pegawai_keluar").unwrap(), 0);

    // 2. "Pakai yang pertama": tgk menang di baris 6; tanggal nol di baris 5 dianggap kosong → tgp.
    let r = transfer::execute(&mk("pegawai_keluar", "first"), "it", &log);
    assert_eq!(r.verdict, "TERVERIFIKASI", "{:#?}", r);
    assert!(r.issues.iter().any(|i| i.level == "warn" && i.category == "kolom-terisi"));
    let s = |x: &str| Some(x.to_string());
    assert_eq!(
        rows(&mut tgt),
        vec![
            (1, s("resigned"), s("2020-03-01")),
            (2, s("retired"), s("2021-07-15")),
            (3, s("terminated"), s("2022-11-30")),
            (4, None, None),
            (5, s("retired"), s("2023-05-05")),
            (6, s("resigned"), s("2019-01-01")),
        ]
    );

    // 2b. Pilih kolom yang diakui untuk kombinasi tgk+tph: tph (PHK) menang di baris 6; baris lain tidak berubah.
    tgt.query_drop("DELETE FROM app.pegawai_keluar").unwrap();
    let mut rule = mk("pegawai_keluar", "");
    for m in rule.mappings.iter_mut().filter(|m| m.mode == "firstfilled") {
        m.conflict_rules = vec![crate::transfer::ConflictRule { cols: vec!["tph".into(), "tgk".into()], pick: "tph".into() }];
    }
    let pf = transfer::preflight(&rule, true).unwrap();
    assert!(pf.can_run, "{:#?}", pf.issues);
    assert!(pf.ff_conflicts.iter().all(|c| c.pick.as_deref() == Some("tph")));
    let r = transfer::execute(&rule, "it", &log);
    assert_eq!(r.verdict, "TERVERIFIKASI", "{:#?}", r);
    let got = rows(&mut tgt);
    assert_eq!(got[5], (6, s("terminated"), s("2019-02-02")));
    assert_eq!(got[0], (1, s("resigned"), s("2020-03-01")));

    // 3. Kolom tujuan exit_type NOT NULL: baris 4 (tidak ada yang terisi) → NULL ditolak sebelum menulis.
    let pf = transfer::preflight(&mk("pegawai_keluar2", "first"), true).unwrap();
    assert!(!pf.can_run && pf.issues.iter().any(|i| i.level == "error" && i.category == "null"), "{:#?}", pf.issues);

    // 4. Nilai tanggal kosong/spasi juga dianggap kosong: string kosong di kolom teks.
    let mut one = mk("pegawai_keluar", "first");
    one.mappings.retain(|m| m.target == "id" || m.target == "exit_date");
    assert!(transfer::preflight(&one, false).is_ok());
}

// ============================================================================
// Bantuan perbaikan: aksi per temuan & "lewati baris bermasalah"
// ============================================================================

/// Data uji: shift lama merujuk NIP; dua NIP tidak ada di employees, satu NIP kosong, KTP kotor/terlalu panjang.
/// Juga dipanggil it_transfer_lookup (test terakhir) agar tabelnya masih ada untuk E2E UI.
fn seed_skip(src: &mut mysql::Conn, tgt: &mut mysql::Conn) {
    for q in [
        "CREATE TABLE legacy.shift_lama (id INT PRIMARY KEY, nip VARCHAR(20) NULL, ktp VARCHAR(30) NULL, tgl DATE NULL) ENGINE=InnoDB",
        "INSERT INTO legacy.shift_lama VALUES
            (1,'1001','3201010101010001','2020-01-01'),
            (2,'1002','3201.0101.0101.0002','0000-00-00'),
            (3,'1445.01.14','3201010101010003','2020-01-03'),
            (4,'k253..11.18',NULL,'2020-01-04'),
            (5,'1003','32010101010100045','2020-01-05'),
            (6,NULL,'3201010101010006','2020-01-06')",
    ] {
        src.query_drop(q).unwrap_or_else(|e| panic!("seed gagal: {e}\n{q}"));
    }
    for q in [
        "CREATE TABLE app.employees (id INT AUTO_INCREMENT PRIMARY KEY, nip VARCHAR(20) NOT NULL, UNIQUE KEY (nip)) ENGINE=InnoDB",
        "INSERT INTO app.employees (nip) VALUES ('1001'),('1002'),('1003')",
        "CREATE TABLE app.hr_shift (id INT PRIMARY KEY, employee_id INT NOT NULL, ktp VARCHAR(16) NULL, tgl DATE NULL) ENGINE=InnoDB",
    ] {
        tgt.query_drop(q).unwrap_or_else(|e| panic!("seed tujuan gagal: {e}\n{q}"));
    }
}

#[test]
fn it_transfer_bantuan_lewati() {
    if !enabled() {
        return;
    }
    let (mut src, mut tgt) = setup();
    let log = |p: transfer::Progress| eprintln!("  [{}] {}", p.stage, p.message);
    seed_skip(&mut src, &mut tgt);
    let shift = |maps: Vec<Mapping>| TransferSpec { src_table: "shift_lama".into(), ..spec("hr_shift", maps) };
    let emp = || lookup_map("employee_id", &["nip"], &[("tgt", "employees", &["nip"], "id")], "");
    let ktp = || map("ktp", "column", &["ktp"], &[]);
    let fix_ids = |i: &transfer::Issue| i.fixes.iter().map(|f| f.id.clone()).collect::<Vec<_>>();
    let find = |issues: &[transfer::Issue], level: &str, cat: &str, target: &str| {
        issues.iter().find(|i| i.level == level && i.category == cat && i.target == target).cloned()
    };

    // 1. Default: tiap error membawa aksi perbaikan; lookup tak ketemu & NULL di NOT NULL & terlalu panjang.
    let base = shift(vec![map("id", "column", &["id"], &[]), emp(), ktp()]);
    let pf = transfer::preflight(&base, true).unwrap();
    assert!(!pf.can_run);
    let lk = find(&pf.issues, "error", "lookup", "employee_id").expect("error lookup");
    assert_eq!((fix_ids(&lk), lk.rows), (vec!["skip_rows".to_string()], 2), "{lk:?}");
    let nl = find(&pf.issues, "error", "null", "employee_id").expect("error null");
    assert_eq!(fix_ids(&nl), ["skip_rows"]);
    let ln = find(&pf.issues, "error", "panjang", "ktp").expect("error panjang");
    assert_eq!(
        (fix_ids(&ln), ln.rows),
        (vec!["overflow_null".to_string(), "overflow_trunc".into(), "digits_only".into(), "skip_rows".into()], 2)
    );
    assert_eq!(pf.rows_excluded, 0);

    // 2. Lewati baris bermasalah di employee_id: 3 baris (2 NIP tak ketemu + NIP kosong) dihitung sekali per baris.
    let mut s2 = base.clone();
    s2.mappings[1].skip_bad = true;
    let pf = transfer::preflight(&s2, true).unwrap();
    assert!(find(&pf.issues, "error", "lookup", "employee_id").is_none() && find(&pf.issues, "error", "null", "employee_id").is_none());
    let w = find(&pf.issues, "warn", "lewati", "employee_id").expect("peringatan lewati");
    assert_eq!(w.rows, 3, "{}", w.message);
    assert!(
        w.message.contains("tidak ketemu") && w.message.contains("NULL di kolom NOT NULL") && w.message.contains("[id=3"),
        "{}",
        w.message
    );
    assert_eq!(pf.rows_excluded, 3);
    assert!(!pf.can_run, "ktp masih terlalu panjang");

    // 3. KTP: hapus selain angka (baris 2 jadi 16 digit), sisanya (17 digit) dilewati → total 4 baris dilewati.
    let mut s3 = s2.clone();
    s3.mappings[2].transforms = vec!["digits_only".into()];
    s3.mappings[2].skip_bad = true;
    let pf = transfer::preflight(&s3, true).unwrap();
    assert!(pf.can_run, "{:#?}", pf.issues);
    assert_eq!((pf.rows_excluded, pf.source_rows), (4, Some(2)));

    // 3b. Potong sesuai panjang kolom: nilai 17 digit dipotong ke 16 karakter ("3201010101010004"), dilaporkan warn, lolos validasi.
    let mut tr = s2.clone();
    tr.mappings[2].on_overflow = "truncate".into();
    let pf = transfer::preflight(&tr, true).unwrap();
    assert!(pf.can_run, "{:#?}", pf.issues);
    let wt = pf
        .issues
        .iter()
        .find(|i| i.level == "warn" && i.category == "panjang" && i.message.contains("dipotong"))
        .unwrap_or_else(|| panic!("peringatan potong panjang kolom {:#?}", pf.issues));
    assert!(wt.message.contains("16 karakter"), "{}", wt.message);
    assert!(pf.sample_rows.iter().any(|r| r.iter().any(|v| v.as_deref() == Some("3201010101010004"))), "{:#?}", pf.sample_rows);

    // 4. Tanpa konfirmasi: ditolak sebelum menulis. Dengan konfirmasi: terverifikasi untuk baris yang dimigrasikan.
    let r = transfer::execute(&s3, "it", &log);
    assert!(r.error.as_deref().unwrap_or("").contains("butuh konfirmasi"), "{:?}", r.error);
    assert_eq!(db::count_rows(&mut tgt, "app", "hr_shift").unwrap(), 0);
    let mut ok = s3.clone();
    ok.confirm_skip = true;
    let r = transfer::execute(&ok, "it", &log);
    assert_eq!(r.verdict, "TERVERIFIKASI", "{:#?}", r);
    assert_eq!((r.rows_written, r.rows_excluded), (2, 4));
    let got: Vec<(i32, String, String)> =
        tgt.query("SELECT h.id, e.nip, h.ktp FROM app.hr_shift h JOIN app.employees e ON e.id = h.employee_id ORDER BY h.id").unwrap();
    assert_eq!(got, vec![(1, "1001".into(), "3201010101010001".into()), (2, "1002".into(), "3201010101010002".into())]);
    assert_eq!(db::count_rows(&mut src, "legacy", "shift_lama").unwrap(), 6, "database asal tidak berubah");

    // 5. Bersama filter baris pengguna dan batas baris (WHERE disambung dengan benar).
    let mut fw = s3.clone();
    fw.where_clause = "id <> 1".into();
    let pf = transfer::preflight(&fw, true).unwrap();
    assert_eq!((pf.rows_excluded, pf.source_rows), (4, Some(1)), "{:#?}", pf.issues);
    let mut lim = s3.clone();
    lim.limit = 3;
    let pf = transfer::preflight(&lim, true).unwrap();
    assert_eq!((pf.rows_excluded, pf.source_rows), (1, Some(2)), "{:#?}", pf.issues);

    // 6. Tanggal 0000: aksi "Tanggal 0000 → NULL" ditawarkan, dan baris bisa dilewati.
    let tg = shift(vec![
        map("id", "column", &["id"], &[]),
        lookup_map("employee_id", &["nip"], &[("tgt", "employees", &["nip"], "id")], ""),
        map("tgl", "column", &["tgl"], &[]),
    ]);
    let mut tg = tg;
    tg.mappings[1].skip_bad = true;
    let pf = transfer::preflight(&tg, true).unwrap();
    let zd = find(&pf.issues, "error", "tanggal", "tgl").expect("error tanggal");
    assert_eq!(fix_ids(&zd), ["zero_date_null", "fill_default", "fallback_col", "custom_expr", "skip_rows"]);
    // Nilai pengganti tanggal '0000-00-00' ditolak; tanggal valid '1970-01-01' menggantikan tanggal nol & NULL dan lolos validasi.
    tg.mappings[2].if_null = Some("0000-00-00".into());
    assert!(transfer::preflight(&tg, false).err().unwrap_or_default().contains("0000-00-00"));
    tg.mappings[2].if_null = Some("1970-01-01".into());
    let pf = transfer::preflight(&tg, true).unwrap();
    assert!(pf.can_run, "{:#?}", pf.issues);
    let w = find(&pf.issues, "warn", "null", "tgl").unwrap_or_else(|| panic!("peringatan nilai pengganti {:#?}", pf.issues));
    assert!(w.message.contains("1970-01-01"), "{}", w.message);

    // 7. Ekspor CSV baris yang dilewati: kunci primer, kolom, alasan, nilai asal; tidak menimpa tanpa izin; izin 0600.
    let dir = std::env::temp_dir().join(format!("ads-skip-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("dilewati");
    let ex = transfer::export_skipped(&s3, file.to_str().unwrap(), false).unwrap();
    assert_eq!(ex["rows"], 4);
    let path = ex["path"].as_str().unwrap().to_string();
    assert!(path.ends_with("dilewati.csv"));
    let csv = std::fs::read_to_string(&path).unwrap();
    let lines: Vec<&str> = csv.trim_end().split("\r\n").collect();
    assert_eq!(lines[0], "\u{feff}id,kolom_tujuan,alasan,nilai_asal");
    assert_eq!(lines.len(), 5, "{csv}");
    assert!(
        csv.contains("3,employee_id,") && csv.contains("1445.01.14") && csv.contains("5,ktp,lebih dari 16 karakter,32010101010100045"),
        "{csv}"
    );
    assert!(transfer::export_skipped(&s3, file.to_str().unwrap(), false).unwrap_err().contains("sudah ada"));
    assert!(transfer::export_skipped(&s3, file.to_str().unwrap(), true).is_ok());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    }
    assert!(transfer::export_skipped(&base, dir.join("x").to_str().unwrap(), false).unwrap_err().contains("lewati baris"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn it_transfer_expr_dan_boolean() {
    if !enabled() {
        return;
    }
    let (mut src, mut tgt) = setup();
    let log = |p: transfer::Progress| eprintln!("  [{}] {}", p.stage, p.message);
    for q in [
        "SET SESSION sql_mode = ''",
        "CREATE TABLE legacy.peg_expr_lama (
            id INT PRIMARY KEY,
            tg2 DATE NULL,
            tgl DATE NOT NULL,
            ckd VARCHAR(10) NULL,
            aktif VARCHAR(10) NULL
         ) ENGINE=InnoDB",
        "INSERT INTO legacy.peg_expr_lama VALUES
            (1, '2024-02-01', '2020-01-01', 'Y', 'Ya'),
            (2, '0000-00-00', '2020-01-02', 'N', 'Tidak'),
            (3, NULL, '2020-01-03', 'Y', 'true'),
            (4, '2024-04-04', '2020-01-04', 'X', 'false')",
        "CREATE TABLE app.peg_expr (
            id INT PRIMARY KEY,
            tanggal DATE NOT NULL,
            is_ckd TINYINT(1) NOT NULL,
            is_aktif TINYINT(1) NOT NULL
         ) ENGINE=InnoDB",
    ] {
        if q.contains("app.") {
            tgt.query_drop(q).unwrap_or_else(|e| panic!("seed tujuan gagal: {e}\n{q}"));
        } else {
            src.query_drop(q).unwrap_or_else(|e| panic!("seed gagal: {e}\n{q}"));
        }
    }

    let expr_map =
        |target: &str, expr: &str| Mapping { target: target.into(), mode: "expr".into(), expr: expr.into(), ..Default::default() };
    let s = |maps: Vec<Mapping>| TransferSpec { src_table: "peg_expr_lama".into(), ..spec("peg_expr", maps) };

    // 1. Data mentah memblokir: tg2 punya NULL & '0000-00-00', ckd & aktif bukan angka; tombol Perbaiki menawarkan aksi baru.
    let bad = s(vec![
        map("id", "column", &["id"], &[]),
        map("tanggal", "column", &["tg2"], &[]),
        map("is_ckd", "column", &["ckd"], &[]),
        map("is_aktif", "column", &["aktif"], &[]),
    ]);
    let pf = transfer::preflight(&bad, true).unwrap();
    assert!(!pf.can_run);
    let find = |cat: &str, target: &str| pf.issues.iter().find(|i| i.level == "error" && i.category == cat && i.target == target).cloned();
    let fix_ids = |i: &transfer::Issue| i.fixes.iter().map(|f| f.id.clone()).collect::<Vec<_>>();
    assert_eq!(fix_ids(&find("null", "tanggal").unwrap()), ["fill_default", "fallback_col", "custom_expr", "skip_rows"]);
    assert_eq!(fix_ids(&find("tanggal", "tanggal").unwrap()), ["fill_default", "fallback_col", "custom_expr", "skip_rows"]);
    assert_eq!(fix_ids(&find("angka", "is_ckd").unwrap()), ["bool_to_01", "digits_only", "custom_expr", "skip_rows"]);

    // 2. Ekspresi kustom (COALESCE + NULLIF, CASE WHEN) dan transformasi bool_to_01 dievaluasi saat preflight & sample_rows.
    let good = s(vec![
        map("id", "column", &["id"], &[]),
        expr_map("tanggal", "COALESCE(NULLIF(tg2, '0000-00-00'), tgl)"),
        expr_map("is_ckd", "CASE WHEN ckd = 'Y' THEN 1 ELSE 0 END"),
        map("is_aktif", "column", &["aktif"], &["bool_to_01"]),
    ]);
    let pf = transfer::preflight(&good, true).unwrap();
    assert!(pf.can_run, "{:#?}", pf.issues);
    assert_eq!(
        pf.sample_rows,
        vec![
            vec![Some("1".into()), Some("2024-02-01".into()), Some("1".into()), Some("1".into())],
            vec![Some("2".into()), Some("2020-01-02".into()), Some("0".into()), Some("0".into())],
            vec![Some("3".into()), Some("2020-01-03".into()), Some("1".into()), Some("1".into())],
            vec![Some("4".into()), Some("2024-04-04".into()), Some("0".into()), Some("0".into())],
        ]
    );

    // 3. Eksekusi penuh selesai TERVERIFIKASI checksum.
    let r = transfer::execute(&good, "it", &log);
    assert_eq!(r.verdict, "TERVERIFIKASI", "{:#?}", r);
    assert_eq!(r.rows_written, 4);
}

// ============================================================================
// BLOB besar (batas max_allowed_packet) & detail server
// ============================================================================

#[test]
fn it_large_blob_batches() {
    if !enabled() {
        return;
    }
    let (mut src, mut tgt) = setup();
    let log = |p: transfer::Progress| eprintln!("  [{}] {}", p.stage, p.message);
    src.query_drop("CREATE TABLE legacy.berkas (id INT PRIMARY KEY, isi LONGBLOB NOT NULL) ENGINE=InnoDB").unwrap();
    // 200 baris x 200 KB = ±40 MB: satu batch 1000 baris akan melebihi max_allowed_packet (16 MB).
    for i in 0..200 {
        src.exec_drop("INSERT INTO legacy.berkas VALUES (?, REPEAT(CHAR(?), 204800))", (i, i % 256)).unwrap();
    }
    let packet: u64 = tgt.query_first("SELECT @@max_allowed_packet").unwrap().unwrap();
    assert!(packet < 200 * 204_800, "uji ini butuh max_allowed_packet tujuan < 40 MB (sekarang {packet})");
    tgt.query_drop("DROP DATABASE IF EXISTS legacy_blob").unwrap();
    let mut s = clone_spec();
    s.tgt_db = "legacy_blob".into();
    s.tables = vec!["berkas".into()];
    s.copy_objects = false;
    let r = clone::run(&s, "it", &log);
    for t in &r.tables {
        eprintln!("  {} {} {} rows={} {}", t.table, t.status, t.verdict, t.rows, t.message);
    }
    assert!(r.ok, "{:#?}", r);
    assert_eq!(r.tables[0].rows, 200);
    assert_eq!(r.tables[0].verdict, "TERVERIFIKASI");
    tgt.query_drop("DROP DATABASE legacy_blob").unwrap();
}

// ============================================================================
// Gabung beberapa database → satu database dengan prefix
// ============================================================================

fn merge_spec(prefix_a: &str, prefix_b: &str) -> crate::merge::MergeSpec {
    use crate::merge::{MergeSource, MergeSpec};
    MergeSpec {
        src_conn: "src".into(),
        sources: vec![
            MergeSource { db: "legacy".into(), prefix: prefix_a.into(), tables: vec![] },
            MergeSource { db: "legacy_b".into(), prefix: prefix_b.into(), tables: vec![] },
        ],
        tgt_conn: "tgt".into(),
        tgt_db: "merged".into(),
        convert_innodb: true,
        fix_zero_dates: true,
        row_format_dynamic: true,
        to_utf8mb4: true,
        existing: "skip".into(),
        confirm_drop: false,
        copy_objects: true,
    }
}

#[test]
fn it_merge_with_prefix() {
    if !enabled() {
        return;
    }
    let (mut src, mut tgt) = setup();
    let log = |p: transfer::Progress| eprintln!("  [{}] {}", p.stage, p.message);
    // Database kedua: nama tabel `kota` sama dengan legacy.kota; FK lintas database ke legacy.kota.
    for q in [
        "DROP DATABASE IF EXISTS legacy_b",
        "CREATE DATABASE legacy_b CHARACTER SET utf8mb4",
        "CREATE TABLE legacy_b.kota (id INT PRIMARY KEY, nama VARCHAR(50) NOT NULL) ENGINE=InnoDB",
        "INSERT INTO legacy_b.kota VALUES (1,'Bandung'),(2,'Medan'),(3,'Makassar')",
        "CREATE TABLE legacy_b.catatan (id INT PRIMARY KEY, kota_id INT NOT NULL, asal_id INT NOT NULL, isi TEXT,
            KEY kota_id (kota_id), KEY asal_id (asal_id),
            CONSTRAINT fk_catatan_kota FOREIGN KEY (kota_id) REFERENCES kota (id),
            CONSTRAINT fk_catatan_asal FOREIGN KEY (asal_id) REFERENCES legacy.kota (id)) ENGINE=InnoDB",
        "INSERT INTO legacy_b.catatan VALUES (1,3,1,'satu'),(2,1,2,'dua')",
        "CREATE VIEW legacy_b.v_catatan AS SELECT c.id, k.nama, l.nama AS asal FROM legacy_b.catatan c JOIN legacy_b.kota k ON k.id=c.kota_id JOIN legacy.kota l ON l.id=c.asal_id",
    ] {
        src.query_drop(q).unwrap_or_else(|e| panic!("seed gagal: {e}\n{q}"));
    }
    tgt.query_drop("DROP DATABASE IF EXISTS merged").unwrap();

    // Tanpa prefix: `kota` bentrok → pratinjau & eksekusi diblokir, tujuan tidak disentuh.
    let p = crate::merge::preflight(&merge_spec("", "")).unwrap();
    assert!(!p.ok, "bentrok harus terdeteksi");
    assert!(p.issues.iter().any(|i| i.level == "error" && i.object == "legacy_b.kota"), "{:#?}", p.issues);
    let r = crate::merge::run(&merge_spec("", ""), "it", &log);
    assert!(!r.ok && r.tables.is_empty());
    let exists: Option<String> = tgt.query_first("SELECT SCHEMA_NAME FROM information_schema.SCHEMATA WHERE SCHEMA_NAME='merged'").unwrap();
    assert_eq!(exists, None, "eksekusi yang diblokir tidak boleh membuat database tujuan");

    // Dengan prefix.
    let p = crate::merge::preflight(&merge_spec("lg_", "b_")).unwrap();
    assert!(p.ok, "{:#?}", p.issues);
    let r = crate::merge::run(&merge_spec("lg_", "b_"), "it", &log);
    eprintln!("MERGE: {}", r.summary);
    for t in r.tables.iter().chain(&r.foreign_keys).chain(&r.objects) {
        eprintln!("  {} ({}) {} {} {}", t.table, t.source, t.status, t.verdict, t.message);
    }
    assert!(r.ok, "{:#?}", r.issues);
    let mut names: Vec<&str> = r.tables.iter().map(|t| t.table.as_str()).collect();
    names.sort();
    assert_eq!(names, ["b_catatan", "b_kota", "lg_alamat", "lg_kota", "lg_pelanggan"]);
    assert!(r.tables.iter().all(|t| t.verdict == "TERVERIFIKASI"), "semua tabel harus identik");
    assert_eq!(r.foreign_keys.len(), 3);
    assert!(r.foreign_keys.iter().all(|f| f.status == "ok"), "{:#?}", r.foreign_keys);
    // FK merujuk tabel berprefix di database tujuan, termasuk rujukan lintas database.
    let refs: Vec<(String, String)> = tgt
        .query("SELECT CONSTRAINT_NAME, REFERENCED_TABLE_NAME FROM information_schema.REFERENTIAL_CONSTRAINTS WHERE CONSTRAINT_SCHEMA='merged' ORDER BY 1")
        .unwrap();
    assert_eq!(
        refs,
        vec![
            ("b_fk_catatan_asal".to_string(), "lg_kota".to_string()),
            ("b_fk_catatan_kota".to_string(), "b_kota".to_string()),
            ("lg_fk_alamat_kota".to_string(), "lg_kota".to_string()),
        ]
    );

    // Objek: view berprefix dan merujuk tabel berprefix; trigger di tabel berprefix.
    let st = |name: &str| r.objects.iter().find(|o| o.table == name).map(|o| o.status.clone()).unwrap_or_default();
    for n in ["lg_v_alamat", "lg_a_ringkas", "lg_f_pajak", "lg_trg_kota", "b_v_catatan"] {
        assert_eq!(st(n), "ok", "objek {n}");
    }
    // p_hitung (FROM kota) & ev_bersih (DELETE FROM alamat) menyebut tabel tanpa prefix → peringatan.
    assert_eq!(st("lg_p_hitung"), "peringatan");
    assert_eq!(st("lg_ev_bersih"), "peringatan");
    let n: i64 = tgt.query_first("SELECT n FROM merged.lg_a_ringkas").unwrap().unwrap();
    assert_eq!(n, 3);
    let asal: String = tgt.query_first("SELECT asal FROM merged.b_v_catatan WHERE id=2").unwrap().unwrap();
    assert_eq!(asal, "Surabaya", "view lintas database harus merujuk lg_kota");
    let trg: String = tgt
        .query_first(
            "SELECT EVENT_OBJECT_TABLE FROM information_schema.TRIGGERS WHERE TRIGGER_SCHEMA='merged' AND TRIGGER_NAME='lg_trg_kota'",
        )
        .unwrap()
        .unwrap();
    assert_eq!(trg, "lg_kota");
    let view_sql: String = tgt
        .query_first("SELECT VIEW_DEFINITION FROM information_schema.VIEWS WHERE TABLE_SCHEMA='merged' AND TABLE_NAME='b_v_catatan'")
        .unwrap()
        .unwrap();
    assert!(!view_sql.contains("`legacy"), "view masih merujuk database sumber: {view_sql}");

    // Jalankan ulang: semua dilewati, tidak ada yang ditimpa.
    let r2 = crate::merge::run(&merge_spec("lg_", "b_"), "it", &log);
    assert!(r2.tables.iter().all(|t| t.status == "dilewati"), "{:#?}", r2.tables);
    assert!(r2.objects.iter().all(|t| t.status == "dilewati"), "{:#?}", r2.objects);
    // Database `legacy_b` dibiarkan untuk uji UI (Gabung).
}

#[test]
fn it_server_detail() {
    if !enabled() {
        return;
    }
    let _ = setup();
    let d = crate::serverinfo::detail("src").unwrap();
    let dl = d.lifecycle.as_ref().expect("lifecycle src");
    eprintln!("SRC: {} {} urgensi {} — {}", d.info.version, dl.status, dl.urgency, dl.headline);
    assert_eq!(dl.series, "10.1");
    assert_eq!(dl.status, "kritis");
    assert!(d.upgrade_needed);
    assert!(!d.upgrade_steps.is_empty());
    let legacy = d.databases.iter().find(|x| x.name == "legacy").expect("database legacy");
    assert_eq!(legacy.tables, 3);
    assert_eq!(legacy.views, 3);
    assert_eq!((legacy.routines, legacy.triggers, legacy.events), (2, 1, 1));
    assert_eq!(legacy.non_innodb, 1);
    assert_eq!(legacy.charset, "latin1");
    assert!(d.findings.iter().any(|f| f.category == "versi" && f.level == "error"));
    assert!(d.variables.contains_key("innodb_version"));

    let t = crate::serverinfo::detail("tgt").unwrap();
    let tl = t.lifecycle.as_ref().expect("lifecycle tgt");
    eprintln!("TGT: {} {} — {}", t.info.version, tl.status, tl.headline);
    assert_eq!(tl.status, "terbaru");
    assert!(!t.upgrade_needed);
}

// ============================================================================
// Export ke file → import ke server lain (dengan verifikasi checksum)
// ============================================================================

fn export_spec(path: &std::path::Path) -> crate::dump::ExportSpec {
    crate::dump::ExportSpec {
        owners: false,
        large_objects: false,
        conn: "src".into(),
        db: "legacy".into(),
        path: path.to_string_lossy().into_owned(),
        tables: vec![],
        structure: true,
        data: true,
        objects: true,
        drop_tables: false,
        verify: true,
        overwrite: false,
    }
}

fn import_spec(conn: &str, db_name: &str, path: &std::path::Path) -> crate::dump::ImportSpec {
    crate::dump::ImportSpec {
        conn: conn.into(),
        db: db_name.into(),
        path: path.to_string_lossy().into_owned(),
        create_db: true,
        stop_on_error: true,
        confirm_destructive: false,
    }
}

#[test]
fn it_export_import() {
    use crate::dump;
    if !enabled() {
        return;
    }
    let (_src, mut tgt) = setup();
    let log = |p: transfer::Progress| eprintln!("  [{}] {}", p.stage, p.message);
    let dir = std::env::temp_dir().join(format!("ads_it_dump_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("legacy.sql");
    tgt.query_drop("DROP DATABASE IF EXISTS legacy_imp").unwrap();

    // 1) Export 10.1 → file: 3 tabel, 1 FK, 7 objek, checksum per tabel.
    let r = dump::export(&export_spec(&file), "it", &log).unwrap();
    assert!(r.ok, "{:#?}", r);
    assert_eq!(r.tables.len(), 3);
    assert_eq!(r.foreign_keys, 1);
    assert_eq!(r.objects.len(), 7, "{:#?}", r.objects);
    assert!(r.rows > 2500);
    assert!(!dir.join("legacy.sql.part").exists());
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("-- ADS-DUMP "));
    assert_eq!(text.matches("-- ADS-VERIFY ").count(), 3);
    assert!(!text.contains("`legacy`."), "rujukan database asal harus dibuang dari view");
    assert!(!text.contains("DEFINER="), "DEFINER harus dilepas");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    }
    // File sudah ada: wajib konfirmasi timpa.
    assert!(dump::export(&export_spec(&file), "it", &log).unwrap_err().starts_with("FILE_EXISTS"));

    // 2) Pratinjau & import ke 11.4: semua tabel terverifikasi identik.
    let p = dump::import_preview(&import_spec("tgt", "legacy_imp", &file)).unwrap();
    assert!(!p.target_exists);
    assert_eq!(p.verify_tables, 3);
    assert_eq!(p.destructive_count, 0);
    assert_eq!(p.header.as_ref().unwrap()["db"], "legacy");
    let r = dump::import(&import_spec("tgt", "legacy_imp", &file), "it", &log).unwrap();
    for t in &r.tables {
        eprintln!("  {} {} {}", t.table, t.verdict, t.message);
    }
    assert!(r.ok, "{:#?}", r);
    assert!(r.verified);
    assert_eq!(r.tables.len(), 3);
    assert!(r.tables.iter().all(|t| t.verdict == "TERVERIFIKASI"));
    let n: u64 = tgt.query_first("SELECT n FROM legacy_imp.a_ringkas").unwrap().unwrap();
    assert_eq!(n, 3);
    let fk: u64 = tgt
        .query_first("SELECT COUNT(*) FROM information_schema.REFERENTIAL_CONSTRAINTS WHERE CONSTRAINT_SCHEMA='legacy_imp'")
        .unwrap()
        .unwrap();
    assert_eq!(fk, 1);
    let pajak: String = tgt.query_first("SELECT CAST(legacy_imp.f_pajak(100) AS CHAR)").unwrap().unwrap();
    assert_eq!(pajak, "11.00");
    let ev: String = tgt.query_first("SELECT STATUS FROM information_schema.EVENTS WHERE EVENT_SCHEMA='legacy_imp'").unwrap().unwrap();
    assert_eq!(ev, "DISABLED");
    let trg: u64 = tgt.query_first("SELECT COUNT(*) FROM information_schema.TRIGGERS WHERE TRIGGER_SCHEMA='legacy_imp'").unwrap().unwrap();
    assert_eq!(trg, 1);

    // 3) Import ulang ke database yang sama: CREATE TABLE bentrok → berhenti di error pertama.
    let p = dump::import_preview(&import_spec("tgt", "legacy_imp", &file)).unwrap();
    assert_eq!(p.conflicts.len(), 3);
    let r = dump::import(&import_spec("tgt", "legacy_imp", &file), "it", &log).unwrap();
    assert!(!r.ok);
    assert_eq!(r.failed, 1);

    // 4) Export dengan DROP TABLE: import butuh konfirmasi statement berisiko.
    let file_drop = dir.join("legacy_drop.sql.gz");
    let mut s = export_spec(&file_drop);
    s.drop_tables = true;
    let r = dump::export(&s, "it", &log).unwrap();
    assert!(r.ok && r.compressed, "{:#?}", r);
    let p = dump::import_preview(&import_spec("tgt", "legacy_imp", &file_drop)).unwrap();
    assert!(p.compressed);
    assert_eq!(p.destructive_count, 3);
    let r = dump::import(&import_spec("tgt", "legacy_imp", &file_drop), "it", &log).unwrap();
    assert!(!r.ok);
    assert!(r.issues.iter().any(|i| i.level == "error" && i.message.contains("berisiko")), "{:#?}", r.issues);
    let still: u64 = tgt.query_first("SELECT COUNT(*) FROM legacy_imp.kota").unwrap().unwrap();
    assert_eq!(still, 2, "tabel tidak boleh di-DROP tanpa konfirmasi");
    // Objek program sudah ada di tujuan (CREATE-nya akan gagal): export ulang tanpa objek, lalu import dengan konfirmasi.
    let mut s = export_spec(&file_drop);
    s.drop_tables = true;
    s.objects = false;
    s.overwrite = true;
    dump::export(&s, "it", &log).unwrap();
    let mut is = import_spec("tgt", "legacy_imp", &file_drop);
    is.confirm_destructive = true;
    let r = dump::import(&is, "it", &log).unwrap();
    assert!(r.ok && r.verified, "{:#?}", r);

    // 5) File gaya mysqldump: USE/CREATE DATABASE dilewati, strict dipasang lagi setelah file mengubah sql_mode.
    let ext = dir.join("luar.sql");
    std::fs::write(
        &ext,
        "/*!40101 SET NAMES utf8 */;\n/*!40014 SET @OLD_FOREIGN_KEY_CHECKS=@@FOREIGN_KEY_CHECKS, FOREIGN_KEY_CHECKS=0 */;\n\
         /*!40101 SET @OLD_SQL_MODE=@@SQL_MODE, SQL_MODE='NO_AUTO_VALUE_ON_ZERO' */;\n\
         CREATE DATABASE /*!32312 IF NOT EXISTS*/ `lain`;\nUSE `lain`;\n\
         CREATE TABLE `t` (`v` varchar(3));\nINSERT INTO `t` VALUES ('ok');\nINSERT INTO `t` VALUES ('kepanjangan');\n",
    )
    .unwrap();
    tgt.query_drop("DROP DATABASE IF EXISTS legacy_ext").unwrap();
    let r = dump::import(&import_spec("tgt", "legacy_ext", &ext), "it", &log).unwrap();
    assert_eq!(r.skipped, 2, "{:#?}", r);
    assert_eq!(r.failed, 1, "nilai terpotong harus ditolak (strict): {:#?}", r);
    assert!(r.errors[0].message.contains("1406") || r.errors[0].message.to_lowercase().contains("too long"), "{:#?}", r.errors);
    assert!(r.issues.iter().any(|i| i.category == "foreign key"));
    let lain: Option<String> = tgt.query_first("SHOW DATABASES LIKE 'lain'").unwrap();
    assert!(lain.is_none(), "CREATE DATABASE dari file harus dilewati");
    let n: u64 = tgt.query_first("SELECT COUNT(*) FROM legacy_ext.t").unwrap().unwrap();
    assert_eq!(n, 1);

    for d in ["legacy_imp", "legacy_ext"] {
        tgt.query_drop(format!("DROP DATABASE {d}")).unwrap();
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn it_transfer_left_join_and_view() {
    if !enabled() {
        return;
    }
    let (mut src, mut tgt) = setup();
    let log = |p: transfer::Progress| eprintln!("  [{}] {}", p.stage, p.message);
    for q in [
        "DROP VIEW IF EXISTS legacy.v_peg_join",
        "DROP TABLE IF EXISTS legacy.peg_induk",
        "DROP TABLE IF EXISTS legacy.peg_kontak",
        "CREATE TABLE legacy.peg_induk (id INT PRIMARY KEY, nik VARCHAR(20) NOT NULL, nama VARCHAR(60) NOT NULL) ENGINE=InnoDB",
        "INSERT INTO legacy.peg_induk VALUES (1,'001','Budi'),(2,'002','Siti'),(3,'003','Agus')",
        "CREATE TABLE legacy.peg_kontak (id INT PRIMARY KEY, nik VARCHAR(20) NOT NULL, hp VARCHAR(30) NULL, kota VARCHAR(40) NULL) ENGINE=InnoDB",
        "INSERT INTO legacy.peg_kontak VALUES (10,'001','08111','Jakarta'),(11,'002 ','08222','Bandung')",
        "CREATE VIEW legacy.v_peg_join AS SELECT i.id, i.nik, i.nama, IFNULL(k.kota,'-') AS kota FROM legacy.peg_induk i LEFT JOIN legacy.peg_kontak k ON LOWER(TRIM(i.nik)) = LOWER(TRIM(k.nik))",
    ] {
        src.query_drop(q).unwrap_or_else(|e| panic!("seed join gagal: {e}\n{q}"));
    }
    tgt.query_drop("DROP TABLE IF EXISTS app.peg_gabung").unwrap();
    tgt.query_drop(
        "CREATE TABLE app.peg_gabung (id INT PRIMARY KEY, nik VARCHAR(20) NOT NULL, nama VARCHAR(60) NOT NULL, hp VARCHAR(30) NULL, info_kota VARCHAR(60) NOT NULL) ENGINE=InnoDB",
    )
    .unwrap();

    // 1) LEFT JOIN (loose): semua 3 baris induk masuk (baris 3 tanpa pasangan tetap terbawa dengan hp NULL & info_kota fallback),
    //    kolom id & nik sama-sama ada di kedua tabel namun tetap terverifikasi 100%.
    let mut s = TransferSpec {
        src_conn: "src".into(),
        src_db: "legacy".into(),
        src_table: "peg_induk".into(),
        joins: vec![transfer::SourceJoin {
            kind: "LEFT".into(),
            table: "peg_kontak".into(),
            alias: "j1".into(),
            on: vec![transfer::JoinOn { left: "nik".into(), right: "nik".into() }],
            loose: true,
        }],
        tgt_conn: "tgt".into(),
        tgt_db: "app".into(),
        tgt_table: "peg_gabung".into(),
        where_clause: String::new(),
        write_mode: "INSERT".into(),
        truncate_first: true,
        confirm_overwrite: true,
        atomic: true,
        batch_size: 100,
        limit: 0,
        confirm_skip: false,
        mappings: vec![
            map("id", "column", &["id"], &[]),
            map("nik", "column", &["nik"], &[]),
            map("nama", "column", &["nama"], &[]),
            map("hp", "column", &["j1.hp"], &[]),
            Mapping {
                target: "info_kota".into(),
                mode: "column".into(),
                sources: vec!["j1.kota".into()],
                if_null: Some("-".into()),
                ..Default::default()
            },
        ],
    };
    let pf = transfer::preflight(&s, true).unwrap();
    assert!(pf.can_run, "{:#?}", pf.issues);
    assert_eq!(pf.source_rows, Some(3));
    assert!(pf.issues.iter().any(|i| i.category == "join" && i.level == "info"), "{:#?}", pf.issues);
    let rep = transfer::execute(&s, "it", &log);
    assert_eq!(rep.verdict, "TERVERIFIKASI", "{:#?}", rep);
    assert_eq!(rep.rows_written, 3);
    let agus: (Option<String>, String) = tgt.query_first("SELECT hp, info_kota FROM app.peg_gabung WHERE id=3").unwrap().unwrap();
    assert_eq!(agus, (None, "-".to_string()));

    // 2) Fan-out warning terdeteksi bila tabel join punya baris ganda.
    src.query_drop("INSERT INTO legacy.peg_kontak VALUES (12,'001','08999','Surabaya')").unwrap();
    let pf_fan = transfer::preflight(&s, true).unwrap();
    assert_eq!(pf_fan.source_rows, Some(4));
    assert!(
        pf_fan.issues.iter().any(|i| i.category == "join" && i.level == "warn" && i.message.contains("fan-out")),
        "{:#?}",
        pf_fan.issues
    );

    // 3) VIEW sebagai sumber Transfer Kustom.
    src.query_drop("DELETE FROM legacy.peg_kontak WHERE id = 12").unwrap();
    s.joins.clear();
    s.src_table = "v_peg_join".into();
    s.mappings = vec![
        map("id", "column", &["id"], &[]),
        map("nik", "column", &["nik"], &[]),
        map("nama", "column", &["nama"], &[]),
        Mapping { target: "hp".into(), mode: "null".into(), ..Default::default() },
        map("info_kota", "column", &["kota"], &[]),
    ];
    let rep_view = transfer::execute(&s, "it", &log);
    assert_eq!(rep_view.verdict, "TERVERIFIKASI", "{:#?}", rep_view);
    assert_eq!(rep_view.rows_written, 3);
}

#[test]
fn it_mysql8_flow() {
    let Ok(addr) = std::env::var("ADS_MYSQL") else { return };
    let (host, port) = addr.split_once(':').expect("ADS_MYSQL harus host:port");
    let pass = std::env::var("ADS_PW").unwrap_or_else(|_| "testpw".into());
    let cfg = ConnConfig {
        id: "mysql8_it".into(),
        name: "MySQL 8 IT".into(),
        engine: "mysql".into(),
        host: host.into(),
        port: port.parse().unwrap(),
        user: "root".into(),
        pass,
        ..Default::default()
    };
    {
        let mut reg = TEST_CONNS.lock().unwrap_or_else(|e| e.into_inner());
        reg.retain(|c| c.id != cfg.id);
        reg.push(cfg.clone());
    }

    // 1. Test connection & Server Detail (MySQL 8)
    let tc = crate::driver::test_connection(&cfg).expect("konek MySQL 8");
    assert_eq!(tc["info"]["engine"], "mysql");
    assert_eq!(tc["info"]["is_mariadb"], false);
    assert_eq!(tc["info"]["major"], 8);
    assert_eq!(tc["lifecycle"]["vendor"], "MySQL");

    let detail = crate::serverinfo::detail(&cfg.id).expect("server_detail MySQL 8");
    assert_eq!(detail.info.engine, "mysql");

    // 2. DB Designer: create DB, create table, load, data grid
    let mut conn = db::connect(&cfg, None).unwrap();
    conn.query_drop("DROP DATABASE IF EXISTS ads_mysql_it").unwrap();
    crate::designer::create_database(&cfg.id, "ads_mysql_it", "utf8mb4_unicode_ci").unwrap();
    let d = crate::designer::TableDesign {
        name: "produk".into(),
        original: None,
        engine: "InnoDB".into(),
        collation: "utf8mb4_unicode_ci".into(),
        comment: String::new(),
        columns: vec![
            crate::designer::ColumnDef {
                name: "id".into(),
                data_type: "BIGINT".into(),
                unsigned: true,
                auto_increment: true,
                ..Default::default()
            },
            crate::designer::ColumnDef { name: "nama".into(), data_type: "VARCHAR".into(), length: "100".into(), ..Default::default() },
            crate::designer::ColumnDef {
                name: "harga".into(),
                data_type: "DECIMAL".into(),
                length: "12,2".into(),
                default_kind: "value".into(),
                default_value: "0".into(),
                ..Default::default()
            },
        ],
        indexes: vec![crate::designer::IndexDef {
            name: "PRIMARY".into(),
            original: None,
            kind: "PRIMARY".into(),
            columns: vec!["id".into()],
            constraint: false,
            ..Default::default()
        }],
        fks: vec![],
        index_concurrently: false,
    };
    let plan = crate::designer::plan(&cfg.id, "ads_mysql_it", &d).unwrap();
    crate::designer::apply(&cfg.id, "ads_mysql_it", &d, &plan.statements, plan.needs_confirm).unwrap();
    let loaded = crate::designer::load(&cfg.id, "ads_mysql_it", "produk").unwrap();
    assert_eq!(loaded.columns.len(), 3);

    conn.query_drop("INSERT INTO ads_mysql_it.produk (nama, harga) VALUES ('Kopi', 15000.00), ('Teh', 10000.00)").unwrap();
    let page = crate::designer::table_data_query(&crate::designer::TableDataReq {
        conn_id: cfg.id.clone(),
        db_name: "ads_mysql_it".into(),
        table: "produk".into(),
        limit: 10,
        sort_col: "harga".into(),
        sort_dir: "DESC".into(),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(page.rows.len(), 2);
    assert_eq!(page.rows[0][1].as_deref(), Some("Kopi"));

    // 3. Query Editor + Grid Apply
    let qr = crate::query::run(&crate::query::RunSpec {
        session: "my8_q".into(),
        conn_id: cfg.id.clone(),
        db: "ads_mysql_it".into(),
        sql: "SELECT id, nama, harga FROM produk ORDER BY id".into(),
        mode: "read".into(),
        max_rows: 100,
        offset: 0,
        confirmed: false,
        stop_on_error: None,
    })
    .unwrap();
    assert!(qr.results[0].edit.is_some());

    let ga = crate::grid::apply(&crate::grid::GridSpec {
        conn_id: cfg.id.clone(),
        schema: "ads_mysql_it".into(),
        table: "produk".into(),
        key: vec!["id".into()],
        changes: vec![crate::grid::Change {
            op: "update".into(),
            key: vec![Some("1".into())],
            set: vec![("nama".into(), Some("Kopi Tubruk".into()))],
            orig: vec![("nama".into(), Some("Kopi".into()))],
        }],
        confirmed: true,
        ..Default::default()
    })
    .unwrap();
    assert_eq!(ga.applied, 1);

    // 4. Tabular export
    let csv_p = std::env::temp_dir().join("ads_mysql8_produk.csv");
    let exp = crate::tabular::export_table(
        &crate::tabular::ExportTableReq {
            conn_id: cfg.id.clone(),
            db_name: "ads_mysql_it".into(),
            table: "produk".into(),
            path: csv_p.to_string_lossy().into_owned(),
            format: "csv".into(),
            overwrite: true,
            ..Default::default()
        },
        &|_| {},
    )
    .unwrap();
    assert_eq!(exp.rows, 2);

    let _ = std::fs::remove_file(&csv_p);
    conn.query_drop("DROP DATABASE IF EXISTS ads_mysql_it").unwrap();
}

#[test]
fn it_erd_schema() {
    if !enabled() {
        return;
    }
    let _ = setup();
    let erd = crate::erd::load(&cfg("src", "ADS_SRC"), "legacy").unwrap();
    let kota = erd.tables.iter().find(|t| t.name == "kota").expect("tabel kota");
    assert!(!kota.is_view);
    assert!(kota.columns.iter().any(|c| c.name == "id" && c.pk && !c.nullable));
    assert!(erd.tables.iter().any(|t| t.name == "v_alamat" && t.is_view && t.columns.len() == 2));
    let rel = erd.relations.iter().find(|r| r.name == "fk_alamat_kota").expect("relasi alamat → kota");
    assert_eq!((rel.table.as_str(), rel.ref_table.as_str()), ("alamat", "kota"));
    assert_eq!(rel.columns, vec!["kota_id"]);
    assert_eq!(rel.ref_columns, vec!["id"]);
    assert!(rel.ref_schema.is_empty());
    assert!(crate::erd::load(&cfg("src", "ADS_SRC"), "").is_err());
}

// ============================================================================
// Label engine: profil MariaDB tampil sebagai "MariaDB", bukan "MySQL"
// ============================================================================

#[test]
fn it_xtransfer_label_mariadb() {
    if !enabled() {
        eprintln!("ADS_IT != 1, integration test dilewati");
        return;
    }
    let mut src_cfg = cfg("xl_src", "ADS_SRC");
    src_cfg.engine = "mariadb".into();
    let path = std::env::temp_dir().join(format!("ads_it_xlabel_{}.sqlite", std::process::id()));
    let _ = std::fs::remove_file(&path);
    rusqlite::Connection::open(&path).unwrap().execute_batch("CREATE TABLE t (id INTEGER PRIMARY KEY, isi TEXT)").unwrap();
    let tgt_cfg = ConnConfig {
        id: "xl_tgt".into(),
        name: "xl_tgt".into(),
        engine: "sqlite".into(),
        host: path.to_string_lossy().into_owned(),
        ..Default::default()
    };
    {
        let mut reg = TEST_CONNS.lock().unwrap_or_else(|e| e.into_inner());
        reg.retain(|c| c.id != "xl_src" && c.id != "xl_tgt");
        reg.push(src_cfg.clone());
        reg.push(tgt_cfg);
    }
    let mut c = db::connect(&src_cfg, None).unwrap();
    for q in [
        "DROP DATABASE IF EXISTS xlabel",
        "CREATE DATABASE xlabel",
        "CREATE TABLE xlabel.t (id INT PRIMARY KEY, isi VARCHAR(20))",
        "INSERT INTO xlabel.t VALUES (1, 'a'), (2, 'b')",
    ] {
        c.query_drop(q).unwrap();
    }

    let mut sp = spec("t", vec![map("id", "column", &["id"], &[]), map("isi", "column", &["isi"], &[])]);
    sp.src_conn = "xl_src".into();
    sp.src_db = "xlabel".into();
    sp.src_table = "t".into();
    sp.tgt_conn = "xl_tgt".into();
    sp.tgt_db = "main".into();
    let pf = transfer::preflight(&sp, false).unwrap();
    assert_eq!(pf.src_engine, "MariaDB");
    assert_eq!(pf.tgt_engine, "SQLite");
    assert!(
        pf.issues.iter().any(|i| i.category == "engine" && i.message.contains("MariaDB → SQLite")),
        "pesan lintas-engine harus menyebut MariaDB: {:?}",
        pf.issues.iter().map(|i| &i.message).collect::<Vec<_>>()
    );

    c.query_drop("DROP DATABASE xlabel").unwrap();
    TEST_CONNS.lock().unwrap_or_else(|e| e.into_inner()).retain(|c| c.id != "xl_src" && c.id != "xl_tgt");
    let _ = std::fs::remove_file(&path);
}

// ============================================================================
// Asal & tujuan database yang sama lewat dua profil koneksi berbeda
// ============================================================================

/// Dua profil ke server yang sama: Clone/Gabung ke database sumber ditolak sebelum menulis apa pun.
#[test]
fn it_same_server_two_profiles_rejected() {
    if !enabled() {
        return;
    }
    let (mut src, mut tgt) = setup();
    let alias = ConnConfig { id: "src_alias".into(), name: "alias".into(), ..cfg("src", "ADS_SRC") };
    TEST_CONNS.lock().unwrap_or_else(|e| e.into_inner()).push(alias);
    let rows = |c: &mut mysql::Conn| c.query_first::<u64, _>("SELECT COUNT(*) FROM legacy.pelanggan").ok().flatten();
    let before = rows(&mut src);
    assert_eq!(before, Some(2504));

    for existing in ["drop", "skip"] {
        let mut s = clone_spec();
        s.tgt_conn = "src_alias".into();
        s.tgt_db = "legacy".into();
        s.existing = existing.into();
        s.confirm_drop = true;
        let r = clone::run(&s, "t", &|_| {});
        assert_eq!(rows(&mut src), before, "data sumber harus utuh ({existing}): {:?}", r.issues);
        assert!(!r.ok && r.tables.is_empty(), "{existing}: {:?}", r.tables);
        assert!(r.issues.iter().any(|i| i.message.contains("database yang sama")), "{:?}", r.issues);
    }

    let mut m = merge_spec("", "b_");
    m.sources.truncate(1);
    m.tgt_conn = "src_alias".into();
    m.tgt_db = "legacy".into();
    m.existing = "drop".into();
    m.confirm_drop = true;
    assert!(crate::merge::preflight(&m).err().unwrap_or_default().contains("salah satu database sumber"));
    let r = crate::merge::run(&m, "t", &|_| {});
    assert_eq!(rows(&mut src), before, "data sumber harus utuh (gabung): {:?}", r.issues);
    assert!(!r.ok && r.tables.is_empty());

    // Server yang sama dengan nama database lain tetap boleh.
    src.query_drop("DROP DATABASE IF EXISTS legacy_salinan").unwrap();
    let mut s = clone_spec();
    s.tgt_conn = "src_alias".into();
    s.tgt_db = "legacy_salinan".into();
    s.tables = vec!["kota".into()];
    s.copy_objects = false;
    let r = clone::run(&s, "t", &|_| {});
    assert!(r.ok, "{:?} {:?}", r.issues, r.tables);
    src.query_drop("DROP DATABASE legacy_salinan").unwrap();

    // Server lain dengan nama database yang sama tetap boleh.
    tgt.query_drop("DROP DATABASE IF EXISTS legacy").unwrap();
    s.tgt_conn = "tgt".into();
    s.tgt_db = "legacy".into();
    let r = clone::run(&s, "t", &|_| {});
    assert!(r.ok, "{:?} {:?}", r.issues, r.tables);
    tgt.query_drop("DROP DATABASE legacy").unwrap();
}

/// Transfer Kustom ke tabel sumber (atau tabel JOIN) lewat profil lain ditolak; tanpa cek ini opsi
/// "Kosongkan tujuan" menghapus kolom yang tidak dipetakan.
///
/// Nama test sengaja urut sebelum `it_transfer_lookup`: E2E UI memakai database yang ditinggalkan test itu,
/// sedangkan `setup()` di sini membuat ulang `legacy` & `app`.
#[test]
fn it_transfer_asal_sama_dua_profil_ditolak() {
    if !enabled() {
        return;
    }
    let (mut src, _tgt) = setup();
    let alias = ConnConfig { id: "src_alias".into(), name: "alias".into(), ..cfg("src", "ADS_SRC") };
    TEST_CONNS.lock().unwrap_or_else(|e| e.into_inner()).push(alias);

    let mut s = spec("alamat", vec![map("id", "column", &["id"], &[]), map("kota_id", "column", &["kota_id"], &[])]);
    s.src_table = "alamat".into();
    s.tgt_conn = "src_alias".into();
    s.tgt_db = "legacy".into();
    s.truncate_first = true;
    s.confirm_overwrite = true;
    let mut joined = s.clone();
    joined.src_table = "kota".into();
    joined.joins = vec![transfer::SourceJoin {
        kind: "LEFT".into(),
        table: "alamat".into(),
        alias: "j1".into(),
        on: vec![transfer::JoinOn { left: "id".into(), right: "kota_id".into() }],
        loose: false,
    }];
    joined.mappings = vec![map("id", "column", &["id"], &[]), map("kota_id", "column", &["id"], &[])];

    for sp in [&s, &joined] {
        let r = transfer::execute(sp, "t", &|_| {});
        let n: Option<u64> = src.query_first("SELECT COUNT(jalan) FROM legacy.alamat").unwrap();
        assert_eq!(n, Some(3), "data sumber harus utuh: {:?}", r.error);
        assert!(r.error.unwrap_or_default().contains("tidak boleh sama"));
        assert!(transfer::preflight(sp, true).err().unwrap_or_default().contains("tidak boleh sama"));
    }

    // Tabel lain di database yang sama lewat profil lain tetap boleh.
    src.query_drop("CREATE TABLE legacy.alamat_salin LIKE legacy.alamat").unwrap();
    s.tgt_table = "alamat_salin".into();
    let r = transfer::execute(&s, "t", &|_| {});
    assert!(r.error.is_none() && r.rows_written == 3, "{:?}", r.error);
    src.query_drop("DROP TABLE legacy.alamat_salin").unwrap();
}

// ============================================================================
// Data Transfer: banyak tabel sekaligus ke tabel yang sudah ada
// ============================================================================

/// MariaDB/MySQL ↔ PostgreSQL: nilai di tujuan dibandingkan langsung, bukan hanya lewat laporan verifikasi,
/// karena sebagian bug lama menyimpan nilai yang salah tetapi tetap melaporkan "terverifikasi".
/// Butuh `ADS_X_PG` (host:port PostgreSQL) selain server MariaDB/MySQL.
#[test]
fn it_multi_lintas_engine_tipe_kolom() {
    use crate::multi::{self, MultiSpec, PlanReq};
    if !enabled() {
        return;
    }
    if std::env::var("ADS_X_PG").is_err() {
        eprintln!("ADS_X_PG tidak diset: test tipe kolom MariaDB/MySQL <-> PostgreSQL dilewati");
        return;
    }
    const UUID: &str = "a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11";
    // (tipe asal, tipe tujuan, nilai SQL, nilai yang diharapkan di tujuan)
    let to_pg = [
        ("TIME", "time", "'08:30:00'", "08:30:00"),
        ("TIME", "text", "'08:30:00'", "08:30:00"),
        ("TIME", "text", "'-01:30:00'", "-01:30:00"),
        ("TIME", "interval", "'838:59:59'", "838:59:59"),
        ("TIME(6)", "time(6)", "'08:30:00.12'", "08:30:00.12"),
        ("DATETIME", "timestamp", "'2024-01-01 00:00:00'", "2024-01-01 00:00:00"),
        ("DATETIME", "text", "'2024-01-01 00:00:00'", "2024-01-01 00:00:00"),
        ("DATE", "timestamp", "'2024-01-01'", "2024-01-01 00:00:00"),
        ("DATE", "text", "'2024-01-01'", "2024-01-01"),
        ("FLOAT", "real", "0.1", "0.1"),
        ("FLOAT", "numeric", "0.1", "0.1"),
        ("FLOAT", "real", "1e20", "1e+20"),
        ("CHAR(36)", "uuid", "'A0EEBC99-9C0B-4EF8-BB6D-6BB9BD380A11'", UUID),
        ("CHAR(32)", "uuid", "'A0EEBC999C0B4EF8BB6D6BB9BD380A11'", UUID),
        ("BIT(8)", "int", "200", "200"),
        ("BIT(8)", "text", "53", "53"),
        ("BIT(64)", "numeric", "18446744073709551615", "18446744073709551615"),
        ("BIT(1)", "boolean", "1", "true"),
        ("BIT(8)", "bit(16)", "10", "0000000000001010"),
        ("BIT(8)", "bit varying(8)", "10", "00001010"),
        ("BIT(8)", "bytea", "200", "\\xc8"),
    ];
    let to_my = [
        ("int", "BIT(8)", "5", "5"),
        ("bit(8)", "BIT(8)", "B'00001010'", "10"),
        ("boolean", "BIT(1)", "true", "1"),
        ("time", "TIME", "'08:30:00'", "08:30:00"),
        ("real", "FLOAT", "0.1", "0.1"),
        ("timestamp", "DATETIME", "'2024-01-01 00:00:00'", "2024-01-01 00:00:00"),
    ];
    let (src, tgt) = setup();
    let pg_cfg =
        ConnConfig { engine: "postgres".into(), user: "postgres".into(), default_db: "postgres".into(), ..cfg("x_pg", "ADS_X_PG") };
    TEST_CONNS.lock().unwrap_or_else(|e| e.into_inner()).push(pg_cfg.clone());
    let mut pg = crate::driver::pg::connect(&pg_cfg).unwrap();

    let cols = |list: &[(&str, &str, &str, &str)], target: bool| -> String {
        list.iter().enumerate().map(|(i, c)| format!(", c{i} {} NULL", if target { c.1 } else { c.0 })).collect()
    };
    let vals = |list: &[(&str, &str, &str, &str)]| list.iter().map(|c| format!(", {}", c.2)).collect::<String>();
    let transfer = |src: &str, src_db: &str, tgt: &str, tgt_db: &str| {
        let conn = serde_json::json!({"src_conn": src, "src_db": src_db, "tgt_conn": tgt, "tgt_db": tgt_db});
        let plan = multi::plan(&serde_json::from_value::<PlanReq>(conn.clone()).unwrap()).unwrap();
        let mut v = conn;
        v["tables"] = serde_json::json!([{"src_table": "t", "tgt_table": "t", "action": "append", "columns": plan.tables[0].columns}]);
        multi::run(&serde_json::from_value::<MultiSpec>(v).unwrap(), "t", &|_| {}).unwrap()
    };

    for (id, mut my) in [("src", src), ("tgt", tgt)] {
        for q in [
            "DROP DATABASE IF EXISTS tipe_x".to_string(),
            "CREATE DATABASE tipe_x".into(),
            format!("CREATE TABLE tipe_x.t (id INT PRIMARY KEY{}) ENGINE=InnoDB", cols(&to_pg, false)),
            format!("INSERT INTO tipe_x.t VALUES (1{})", vals(&to_pg)),
            "INSERT INTO tipe_x.t (id) VALUES (2)".into(),
        ] {
            my.query_drop(q).unwrap();
        }
        pg.batch_execute(&format!(
            "DROP SCHEMA IF EXISTS tipe_x CASCADE; CREATE SCHEMA tipe_x; CREATE TABLE tipe_x.t (id int PRIMARY KEY{})",
            cols(&to_pg, true)
        ))
        .unwrap();
        let r = transfer(id, "tipe_x", "x_pg", "tipe_x");
        assert!(r.ok, "{id}: {:?}", r.steps);
        for (i, c) in to_pg.iter().enumerate() {
            let got: String = pg.query_one(&format!("SELECT c{i}::text FROM tipe_x.t WHERE id = 1"), &[]).unwrap().get(0);
            assert_eq!(got, c.3, "{id}: {} -> {}", c.0, c.1);
        }

        pg.batch_execute(&format!(
            "DROP TABLE tipe_x.t; CREATE TABLE tipe_x.t (id int PRIMARY KEY{}); INSERT INTO tipe_x.t VALUES (1{})",
            cols(&to_my, false),
            vals(&to_my)
        ))
        .unwrap();
        my.query_drop("DROP TABLE tipe_x.t").unwrap();
        my.query_drop(format!("CREATE TABLE tipe_x.t (id INT PRIMARY KEY{}) ENGINE=InnoDB", cols(&to_my, true))).unwrap();
        let r = transfer("x_pg", "tipe_x", id, "tipe_x");
        assert!(r.ok, "{id}: {:?}", r.steps);
        for (i, c) in to_my.iter().enumerate() {
            let expr = if c.1.starts_with("BIT") { format!("c{i}+0") } else { format!("c{i}") };
            let got: Option<String> = my.query_first(format!("SELECT CAST({expr} AS CHAR) FROM tipe_x.t WHERE id = 1")).unwrap();
            assert_eq!(got.as_deref(), Some(c.3), "{id}: {} -> {}", c.0, c.1);
        }

        // BIT yang tidak muat ditolak server dan di-ROLLBACK, bukan dipotong.
        pg.batch_execute("DROP TABLE tipe_x.t; CREATE TABLE tipe_x.t (id int PRIMARY KEY, c0 bit(2))").unwrap();
        my.query_drop("DROP TABLE tipe_x.t").unwrap();
        my.query_drop("CREATE TABLE tipe_x.t (id INT PRIMARY KEY, c0 BIT(8)) ENGINE=InnoDB").unwrap();
        my.query_drop("INSERT INTO tipe_x.t VALUES (1, 1), (2, 200)").unwrap();
        assert!(!transfer(id, "tipe_x", "x_pg", "tipe_x").ok);
        let n: i64 = pg.query_one("SELECT count(*) FROM tipe_x.t", &[]).unwrap().get(0);
        assert_eq!(n, 0);
        my.query_drop("DROP DATABASE tipe_x").unwrap();
    }
    pg.batch_execute("DROP SCHEMA tipe_x CASCADE").unwrap();
}

#[test]
fn it_multi_many_tables() {
    use crate::multi::{self, ColPair, MultiSpec, PlanReq, TableItem};
    if !enabled() {
        return;
    }
    let (_src, mut tgt) = setup();
    for q in [
        "USE app",
        "CREATE TABLE Kota (id INT PRIMARY KEY, nama VARCHAR(50) NOT NULL, catatan TEXT NULL) ENGINE=InnoDB",
        "CREATE TABLE alamat (id INT PRIMARY KEY, kota_id INT NOT NULL, jalan VARCHAR(100),
            CONSTRAINT fk_multi FOREIGN KEY (kota_id) REFERENCES Kota (id) ON DELETE CASCADE) ENGINE=InnoDB",
        "CREATE TABLE pelanggan (id INT PRIMARY KEY, nama_depan VARCHAR(30) NOT NULL, tgl_daftar DATE NULL) ENGINE=InnoDB",
    ] {
        tgt.query_drop(q).unwrap();
    }
    let req: PlanReq =
        serde_json::from_value(serde_json::json!({"src_conn": "src", "src_db": "legacy", "tgt_conn": "tgt", "tgt_db": "app"})).unwrap();
    let p = multi::plan(&req).unwrap();
    assert_eq!(p.tables.len(), 3, "view tidak ikut: {:?}", p.tables);
    let item = |src: &str, action: &str| {
        let t = p.tables.iter().find(|t| t.src_table == src).unwrap();
        TableItem {
            src_table: src.into(),
            tgt_table: t.tgt_table.clone(),
            action: action.into(),
            columns: t.columns.iter().map(|c| ColPair { target: c.target.clone(), source: c.source.clone() }).collect(),
        }
    };
    assert_eq!(item("kota", "append").tgt_table, "Kota", "cocok tanpa membedakan huruf besar/kecil");
    let spec = |tables: Vec<TableItem>| MultiSpec {
        src_conn: "src".into(),
        src_db: "legacy".into(),
        tgt_conn: "tgt".into(),
        tgt_db: "app".into(),
        tables,
        fix_zero_dates: true,
        stop_on_error: true,
        confirm_overwrite: false,
    };
    let count = |c: &mut mysql::Conn, t: &str| c.query_first::<u64, _>(format!("SELECT COUNT(*) FROM app.{t}")).unwrap().unwrap();

    // Anak dipilih lebih dulu; urutan jalan tetap induk (kota) sebelum anak (alamat).
    let s = spec(vec![item("alamat", "append"), item("kota", "append"), item("pelanggan", "append")]);
    let pf = multi::preflight(&s, &|_| {}).unwrap();
    assert!(pf.can_run, "{:?}", pf.steps);
    assert_eq!(count(&mut tgt, "Kota"), 0, "validasi tidak menulis");
    let r = multi::run(&s, "t", &|_| {}).unwrap();
    assert!(r.ok, "{:?}", r.steps);
    let order: Vec<&str> = r.steps.iter().map(|x| x.mapping_name.as_str()).collect();
    assert_eq!(order, ["kota", "alamat", "pelanggan"]);
    assert_eq!((count(&mut tgt, "Kota"), count(&mut tgt, "alamat"), count(&mut tgt, "pelanggan")), (2, 3, 2504));

    // Mengosongkan induk yang masih dirujuk ditolak: ON DELETE CASCADE akan menghapus `alamat` yang tidak dipilih.
    let mut s = spec(vec![item("kota", "empty")]);
    s.confirm_overwrite = true;
    let pf = multi::preflight(&s, &|_| {}).unwrap();
    assert!(!pf.can_run && pf.steps[0].message.contains("alamat"), "{:?}", pf.steps);
    assert!(multi::run(&s, "t", &|_| {}).is_err());
    assert_eq!((count(&mut tgt, "Kota"), count(&mut tgt, "alamat")), (2, 3));

    // Mengosongkan tabel anak boleh, tetapi wajib dikonfirmasi.
    let mut s = spec(vec![item("alamat", "empty")]);
    assert!(multi::run(&s, "t", &|_| {}).unwrap_err().contains("konfirmasi"));
    s.confirm_overwrite = true;
    let r = multi::run(&s, "t", &|_| {}).unwrap();
    assert!(r.ok && count(&mut tgt, "alamat") == 3, "{:?}", r.steps);

    // Duplikat: tambah data gagal & di-rollback, tabel berikutnya dilewati; upsert berhasil.
    let r = multi::run(&spec(vec![item("kota", "append"), item("alamat", "upsert")]), "t", &|_| {}).unwrap();
    assert!(!r.ok && r.failed == 1 && r.skipped == 1, "{:?}", r.steps);
    let r = multi::run(&spec(vec![item("kota", "upsert"), item("alamat", "ignore")]), "t", &|_| {}).unwrap();
    assert!(r.ok, "{:?}", r.steps);
    assert_eq!((count(&mut tgt, "Kota"), count(&mut tgt, "alamat")), (2, 3));

    // Dua tabel sumber ke satu tujuan ditolak.
    let mut dup = item("alamat", "append");
    dup.tgt_table = "Kota".into();
    assert!(!multi::preflight(&spec(vec![item("kota", "append"), dup]), &|_| {}).unwrap().can_run);

    // Tujuan yang juga tabel sumber (database sama lewat profil lain) ditolak.
    TEST_CONNS.lock().unwrap_or_else(|e| e.into_inner()).push(ConnConfig { id: "src_alias".into(), ..cfg("src", "ADS_SRC") });
    let mut s = spec(vec![item("alamat", "append"), item("kota", "empty")]);
    s.tgt_conn = "src_alias".into();
    s.tgt_db = "legacy".into();
    s.confirm_overwrite = true;
    s.tables[1].tgt_table = "alamat".into();
    s.tables[0].tgt_table = "pelanggan".into();
    let pf = multi::preflight(&s, &|_| {}).unwrap();
    assert!(pf.steps.iter().any(|x| x.message.contains("juga menjadi tabel sumber")), "{:?}", pf.steps);
    assert!(multi::run(&s, "t", &|_| {}).is_err());
}
