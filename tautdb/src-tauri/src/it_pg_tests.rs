//! Integration test terhadap PostgreSQL sungguhan (Find & Monitor).
//! Jalankan:  ADS_IT_PG=127.0.0.1:5499 ADS_PW=testpw cargo test --lib it_pg_ -- --test-threads=1 --nocapture
//! Tanpa ADS_IT_PG test ini dilewati. User `postgres` dengan password ADS_PW.

use crate::driver::pg;
use crate::find::{self, FindReq};
use crate::monitor::{self, KillReq};
use crate::store::{ConnConfig, TEST_CONNS};

fn cfg() -> Option<ConnConfig> {
    let addr = std::env::var("ADS_IT_PG").ok()?;
    let (host, port) = addr.split_once(':')?;
    Some(ConnConfig {
        id: "pg".into(),
        name: "pg".into(),
        engine: "postgres".into(),
        host: host.into(),
        port: port.parse().ok()?,
        user: "postgres".into(),
        pass: std::env::var("ADS_PW").unwrap_or_default(),
        ..Default::default()
    })
}

fn register(c: &ConnConfig) {
    let mut reg = TEST_CONNS.lock().unwrap_or_else(|e| e.into_inner());
    reg.clear();
    reg.push(c.clone());
}

fn seed(c: &ConnConfig) {
    let mut cl = pg::connect(c).unwrap();
    cl.batch_execute(
        "DROP SCHEMA IF EXISTS it_find CASCADE;
         CREATE SCHEMA it_find;
         CREATE TABLE it_find.karyawan (id serial PRIMARY KEY, nama text NOT NULL, ket text, foto bytea);
         COMMENT ON COLUMN it_find.karyawan.nama IS 'Nama lengkap';
         INSERT INTO it_find.karyawan (nama, ket, foto) VALUES ('Budi Santoso', 'staf', '\\x42554449'), ('Sari', 'BUDI di catatan', NULL), ('O''Brien', NULL, NULL);
         CREATE TABLE it_find.kosong (id int);
         CREATE VIEW it_find.v_budi AS SELECT nama FROM it_find.karyawan;
         CREATE FUNCTION it_find.hitung_budi() RETURNS int LANGUAGE sql AS 'SELECT 1';",
    )
    .unwrap();
}

fn req(db: &str, q: &str, scope: &str) -> FindReq {
    FindReq {
        conn_id: "pg".into(),
        db_name: db.into(),
        query: q.into(),
        scope: scope.into(),
        max_per_table: 20,
        max_total: 200,
        ..Default::default()
    }
}

#[test]
fn it_pg_find_schema_and_data() {
    let Some(c) = cfg() else { return };
    register(&c);
    seed(&c);
    let noop = |_p: crate::transfer::Progress| {};

    // Skema: tabel/view/kolom/fungsi yang namanya memuat "budi" atau komentar kolom "lengkap".
    let r = find::search(&req("it_find", "budi", "schema"), &noop).unwrap();
    let kinds: Vec<(&str, &str)> = r.schema_hits.iter().map(|h| (h.kind.as_str(), h.name.as_str())).collect();
    assert!(kinds.contains(&("VIEW", "v_budi")), "{kinds:?}");
    assert!(kinds.contains(&("FUNCTION", "hitung_budi")), "{kinds:?}");
    let r = find::search(&req("it_find", "lengkap", "schema"), &noop).unwrap();
    assert!(r.schema_hits.iter().any(|h| h.kind == "COLUMN" && h.name == "nama"));

    // Data: tidak peka huruf besar-kecil, menemukan di dua baris; kolom bytea tidak dipindai.
    let r = find::search(&req("it_find", "budi", "data"), &noop).unwrap();
    assert_eq!(r.data_hits.len(), 2, "{:?}", r.data_hits);
    assert!(r.data_hits.iter().all(|h| h.table == "karyawan" && !h.matched_cols.contains(&"foto".to_string())));

    // Peka huruf besar-kecil + persis, dan tanda kutip tunggal tidak merusak SQL.
    let mut q = req("it_find", "BUDI di catatan", "data");
    q.case_sensitive = true;
    q.exact = true;
    assert_eq!(find::search(&q, &noop).unwrap().data_hits.len(), 1);
    assert_eq!(find::search(&req("it_find", "O'Brien", "data"), &noop).unwrap().data_hits.len(), 1);

    // Pilihan tabel membatasi pemindaian.
    let mut q = req("it_find", "budi", "data");
    q.tables = vec!["kosong".into()];
    let r = find::search(&q, &noop).unwrap();
    assert_eq!((r.total_tables, r.data_hits.len()), (1, 0));
}

#[test]
fn it_pg_monitor_snapshot_and_kill() {
    let Some(c) = cfg() else { return };
    register(&c);

    let snap = monitor::snapshot("pg").unwrap();
    assert!(snap.version.contains("PostgreSQL"), "{}", snap.version);
    assert!(snap.stats.max_connections > 0 && snap.stats.threads_connected >= 1);
    assert!(snap.processes.iter().any(|p| p.is_self));
    assert!(snap.processes.iter().any(|p| p.is_system), "harus ada proses latar belakang");

    // Sesi lain menjalankan query lambat → muncul di daftar → dibatalkan lewat monitor_kill.
    let c2 = c.clone();
    let sleeper = std::thread::spawn(move || {
        let mut cl = pg::connect(&c2).unwrap();
        cl.batch_execute("SELECT pg_sleep(30) /* it_pg_sleeper */").map_err(|e| e.to_string())
    });
    let mut pid = 0;
    for _ in 0..50 {
        std::thread::sleep(std::time::Duration::from_millis(100));
        let s = monitor::snapshot("pg").unwrap();
        if let Some(p) = s.processes.iter().find(|p| p.info.contains("it_pg_sleeper") && !p.is_self) {
            pid = p.id;
            assert_eq!(p.command, "Query");
            break;
        }
    }
    assert!(pid > 0, "query lambat tidak terlihat di monitor");
    monitor::kill(&KillReq { conn_id: "pg".into(), process_id: pid, mode: "query".into() }).unwrap();
    let res = sleeper.join().unwrap();
    assert!(res.is_err(), "query seharusnya dibatalkan");

    // PID yang tidak ada → pesan jelas, bukan sukses palsu.
    let err = monitor::kill(&KillReq { conn_id: "pg".into(), process_id: 2_000_000_000, mode: "connection".into() }).unwrap_err();
    assert!(err.contains("tidak ditemukan"), "{err}");
}

// ---------------------------------------------------------------- Designer

use crate::designer::{self, ColumnDef, FkDef, IndexDef, TableDesign};

fn col(name: &str, t: &str, len: &str, nullable: bool) -> ColumnDef {
    ColumnDef { name: name.into(), data_type: t.into(), length: len.into(), nullable, default_kind: "none".into(), ..Default::default() }
}

fn apply(d: &TableDesign) -> designer::ApplyResult {
    let p = designer::plan("pg", "it_design", d).unwrap();
    designer::apply("pg", "it_design", d, &p.statements, true).unwrap()
}

#[test]
fn it_pg_designer_create_load_alter_rollback() {
    let Some(c) = cfg() else { return };
    register(&c);
    let mut cl = pg::connect(&c).unwrap();
    cl.batch_execute("DROP SCHEMA IF EXISTS it_design CASCADE").unwrap();
    // Schema dibuat lewat designer (sama seperti tombol "Database baru").
    designer::create_database("pg", "it_design", "").unwrap();
    assert!(designer::create_database("pg", "pg_buruk", "").is_err());

    let meta = designer::meta("pg").unwrap();
    assert!(meta.types.contains(&"INTEGER") && meta.server.version.contains("17") || !meta.types.is_empty());

    // ---- CREATE: parent + child dengan identity, default, unique, index, FK, komentar
    let parent = TableDesign {
        name: "dept".into(),
        columns: vec![
            ColumnDef { auto_increment: true, ..col("id", "INTEGER", "", false) },
            ColumnDef { default_kind: "value".into(), default_value: "O'Reilly".into(), ..col("nama", "CHARACTER VARYING", "50", false) },
        ],
        indexes: vec![IndexDef { name: "PRIMARY".into(), kind: "PRIMARY".into(), columns: vec!["id".into()], ..Default::default() }],
        ..Default::default()
    };
    let r = apply(&parent);
    assert!(r.error.is_none(), "{:?} {:?}", r.error, r.failed_statement);

    let child = TableDesign {
        name: "pegawai".into(),
        comment: "Data pegawai".into(),
        columns: vec![
            ColumnDef { auto_increment: true, ..col("id", "BIGINT", "", false) },
            ColumnDef { comment: "Nama lengkap".into(), ..col("nama", "CHARACTER VARYING", "100", false) },
            ColumnDef {
                default_kind: "expr".into(),
                default_value: "now()".into(),
                ..col("dibuat", "TIMESTAMP WITH TIME ZONE", "3", false)
            },
            col("dept_id", "INTEGER", "", true),
            col("gaji", "NUMERIC", "10,2", true),
        ],
        indexes: vec![
            IndexDef { name: "PRIMARY".into(), kind: "PRIMARY".into(), columns: vec!["id".into()], ..Default::default() },
            IndexDef { name: "uq_nama".into(), kind: "UNIQUE".into(), columns: vec!["nama".into()], ..Default::default() },
            IndexDef { name: "idx_dept".into(), kind: "INDEX".into(), columns: vec!["dept_id".into()], ..Default::default() },
        ],
        fks: vec![FkDef {
            name: "fk_pegawai_dept".into(),
            columns: vec!["dept_id".into()],
            ref_table: "dept".into(),
            ref_columns: vec!["id".into()],
            on_delete: "SET NULL".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let r = apply(&child);
    assert!(r.error.is_none(), "{:?} {:?}", r.error, r.failed_statement);

    // ---- LOAD: roundtrip harus setia
    let l = designer::load("pg", "it_design", "pegawai").unwrap();
    assert_eq!(l.comment, "Data pegawai");
    let by = |n: &str| l.columns.iter().find(|c| c.name == n).unwrap().clone();
    assert!(by("id").auto_increment && !by("id").nullable && by("id").data_type == "BIGINT");
    assert_eq!((by("nama").data_type.as_str(), by("nama").length.as_str()), ("CHARACTER VARYING", "100"));
    assert_eq!(by("nama").comment, "Nama lengkap");
    assert_eq!((by("dibuat").data_type.as_str(), by("dibuat").length.as_str()), ("TIMESTAMP WITH TIME ZONE", "3"));
    assert_eq!((by("dibuat").default_kind.as_str(), by("dibuat").default_value.as_str()), ("expr", "now()"));
    assert_eq!((by("gaji").data_type.as_str(), by("gaji").length.as_str()), ("NUMERIC", "10,2"));
    let pl = designer::load("pg", "it_design", "dept").unwrap();
    let nama = pl.columns.iter().find(|c| c.name == "nama").unwrap();
    assert_eq!((nama.default_kind.as_str(), nama.default_value.as_str()), ("value", "O'Reilly"));
    let kinds: Vec<(&str, bool)> = l.indexes.iter().map(|i| (i.kind.as_str(), i.constraint)).collect();
    assert!(kinds.contains(&("PRIMARY", true)) && kinds.contains(&("INDEX", false)), "{kinds:?}");
    assert_eq!(l.fks.len(), 1);
    assert_eq!((l.fks[0].on_delete.as_str(), l.fks[0].ref_table.as_str()), ("SET NULL", "dept"));

    // ---- Tanpa perubahan → rencana kosong (tidak ada drift antara load dan render)
    let p = designer::plan("pg", "it_design", &l).unwrap();
    assert!(p.statements.is_empty(), "drift: {:?}", p.statements);

    // ---- ALTER: ganti nama kolom, ubah tipe, default, hapus index, tambah kolom
    let mut n = l.clone();
    n.columns.iter_mut().find(|c| c.name == "nama").unwrap().name = "nama_lengkap".into();
    for i in &mut n.indexes {
        if i.name == "uq_nama" {
            i.columns = vec!["nama_lengkap".into()];
        }
    }
    n.columns.iter_mut().find(|c| c.name == "gaji").unwrap().length = "12,2".into();
    n.columns.iter_mut().find(|c| c.name == "dept_id").unwrap().default_kind = "value".into();
    n.columns.iter_mut().find(|c| c.name == "dept_id").unwrap().default_value = "1".into();
    n.indexes.retain(|i| i.name != "idx_dept");
    n.columns.push(col("aktif", "BOOLEAN", "", true));
    let p = designer::plan("pg", "it_design", &n).unwrap();
    assert!(p.needs_confirm, "ubah tipe kolom harus butuh konfirmasi");
    let blocked = designer::apply("pg", "it_design", &n, &p.statements, false);
    assert!(blocked.is_err(), "tanpa confirm harus ditolak");
    let r = designer::apply("pg", "it_design", &n, &p.statements, true).unwrap();
    assert!(r.error.is_none(), "{:?} {:?}", r.error, r.failed_statement);
    let l2 = designer::load("pg", "it_design", "pegawai").unwrap();
    assert!(l2.columns.iter().any(|c| c.name == "nama_lengkap") && l2.columns.iter().any(|c| c.name == "aktif"));
    assert_eq!(l2.columns.iter().find(|c| c.name == "gaji").unwrap().length, "12,2");
    assert!(!l2.indexes.iter().any(|i| i.name == "idx_dept"));
    assert!(l2.indexes.iter().any(|i| i.name == "uq_nama" && i.columns == vec!["nama_lengkap".to_string()]));
    assert!(designer::plan("pg", "it_design", &l2).unwrap().statements.is_empty());

    // ---- Preview basi ditolak
    assert!(designer::apply("pg", "it_design", &n, &p.statements, true).is_err());

    // ---- ROLLBACK atomik: statement kedua gagal → statement pertama tidak boleh tersisa
    let before = designer::load("pg", "it_design", "pegawai").unwrap();
    let bad = vec![
        "ALTER TABLE \"it_design\".\"pegawai\" ADD COLUMN \"sisa\" integer".to_string(),
        "ALTER TABLE \"it_design\".\"tidak_ada\" ADD COLUMN x int".to_string(),
    ];
    let r = designer::exec_pg_for_test("pg", &bad).unwrap();
    assert!(r.error.as_deref().unwrap_or("").contains("ROLLBACK") && r.executed.is_empty());
    let after = designer::load("pg", "it_design", "pegawai").unwrap();
    assert_eq!(before.columns.len(), after.columns.len(), "kolom 'sisa' tidak boleh tersisa");

    // ---- Hapus kolom + PRIMARY KEY butuh konfirmasi; drop table & schema butuh nama persis
    assert!(designer::drop_table("pg", "it_design", "pegawai", "salah").is_err());
    assert!(designer::drop_table("pg", "it_design", "pegawai", "pegawai").is_ok());
    assert!(designer::drop_database("pg", "it_design", "it_design").is_err(), "schema masih berisi tabel → ditolak tanpa CASCADE");
    assert!(designer::drop_table("pg", "it_design", "dept", "dept").is_ok());
    assert!(designer::drop_database("pg", "pg_catalog", "pg_catalog").is_err());
    assert!(designer::drop_database("pg", "it_design", "it_design").is_ok());
}
