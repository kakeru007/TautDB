//! Integration test terhadap PostgreSQL sungguhan (Find & Monitor).
//! Jalankan:  ADS_PG=127.0.0.1:5499 ADS_PW=testpw cargo test --lib it_pg -- --test-threads=1 --nocapture
//! (`ADS_IT_PG` tetap diterima sebagai nama lama.) Tanpa ADS_PG test ini dilewati. User `postgres` dengan password ADS_PW.

use crate::driver::pg;
use crate::find::{self, FindReq};
use crate::monitor::{self, KillReq};
use crate::store::{ConnConfig, TEST_CONNS};

fn cfg() -> Option<ConnConfig> {
    let addr = std::env::var("ADS_PG").or_else(|_| std::env::var("ADS_IT_PG")).ok()?;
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

/// Penjaga CI: dengan ADS_REQUIRE_PG=1, server PostgreSQL WAJIB terjangkau (bukan dilewati diam-diam).
/// Tanpa variabel itu test integrasi PostgreSQL dilewati seperti biasa.
#[test]
fn it_pg_env_guard() {
    if std::env::var("ADS_REQUIRE_PG").ok().as_deref() != Some("1") {
        return;
    }
    let c = cfg().expect("ADS_REQUIRE_PG=1 tetapi ADS_PG tidak diset");
    pg::connect(&c).expect("server PostgreSQL (ADS_PG) tidak terjangkau");
    if let Ok(t) = std::env::var("ADS_PG_TGT") {
        let (h, p) = t.split_once(':').expect("ADS_PG_TGT harus host:port");
        let mut tc = c.clone();
        tc.host = h.into();
        tc.port = p.parse().expect("port ADS_PG_TGT");
        pg::connect(&tc).expect("server PostgreSQL tujuan (ADS_PG_TGT) tidak terjangkau");
    }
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

/// Hasil hanya boleh diedit bila kunci dan kolomnya berasal dari baris yang sama.
#[test]
fn it_pg_edit_hasil_self_join() {
    let Some(c) = cfg() else { return };
    register(&c);
    let mut cl = pg::connect(&c).unwrap();
    cl.batch_execute(
        "DROP SCHEMA IF EXISTS it_edit CASCADE;
         CREATE SCHEMA it_edit;
         CREATE TABLE it_edit.t (id int PRIMARY KEY, parent_id int, nama text);
         INSERT INTO it_edit.t VALUES (1, NULL, 'Induk'), (2, 1, 'Anak');",
    )
    .unwrap();
    let run = |sql: &str| {
        crate::query::run(&crate::query::RunSpec {
            session: "it_edit".into(),
            conn_id: "pg".into(),
            db: "it_edit".into(),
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
    for sql in [
        "SELECT a.id, b.nama FROM it_edit.t a, it_edit.t b WHERE b.parent_id = a.id",
        "SELECT x.id, x.nama FROM (SELECT a.id, b.nama FROM it_edit.t a, it_edit.t b WHERE b.parent_id = a.id) x",
        "SELECT a.id, (SELECT b.nama FROM it_edit.t b WHERE b.parent_id = a.id) AS nama FROM it_edit.t a",
    ] {
        let r = run(sql);
        assert!(r.error.is_none(), "{sql}: {:?}", r.error);
        assert!(!r.edit.is_some_and(|e| e.columns[1].editable), "{sql}: `nama` milik baris lain, tidak boleh bisa diedit");
    }
    // Alias tidak mengubah kolom asal.
    let r = run("SELECT parent_id AS id, nama FROM it_edit.t");
    assert!(r.edit.is_none(), "kunci asli tidak ada di hasil");
    let e = run("SELECT id AS kode, nama AS label, upper(nama) AS nama FROM it_edit.t").edit.expect("bisa diedit");
    assert_eq!((e.key_idx, e.columns[1].name.as_deref(), e.columns[2].editable), (vec![0], Some("nama"), false));
    // JOIN: tiap tabel menjadi sumber sendiri; self-join tetap hanya-baca karena metadata tidak memuat alias.
    cl.batch_execute(
        "CREATE TABLE it_edit.u (id int PRIMARY KEY, t_id int, ket text);
         INSERT INTO it_edit.u VALUES (10, 1, 'x'), (11, NULL, 'y');",
    )
    .unwrap();
    let r = run("SELECT u.id, u.ket, t.id AS tid, t.nama FROM it_edit.u u LEFT JOIN it_edit.t t ON t.id = u.t_id ORDER BY 1");
    assert!(r.edit_join);
    let idx: Vec<_> = r.edit_sources.iter().map(|s| (s.label.as_str(), s.info.as_ref().unwrap().key_idx.clone())).collect();
    assert_eq!(idx, [("u", vec![0]), ("t", vec![2])]);
    let t = r.edit_sources[1].info.clone().unwrap();
    assert_eq!(t.columns.iter().map(|c| c.editable).collect::<Vec<_>>(), [false, false, true, true]);
    let res = crate::grid::apply(&crate::grid::GridSpec {
        conn_id: "pg".into(),
        schema: t.schema,
        table: t.table,
        key: t.key,
        changes: vec![crate::grid::Change {
            op: "update".into(),
            key: vec![r.rows[0][2].clone()],
            set: vec![("nama".into(), Some("Baru".into()))],
            orig: vec![("nama".into(), r.rows[0][3].clone())],
        }],
        confirmed: true,
        update_only: true,
        ..Default::default()
    })
    .unwrap();
    assert_eq!(res.applied, 1);
    assert_eq!(run("SELECT nama FROM it_edit.t WHERE id = 1").rows[0][0].as_deref(), Some("Baru"));
    let r = run("SELECT a.id, b.id AS bid, b.nama, u.id AS uid, u.ket FROM it_edit.t a JOIN it_edit.t b ON b.parent_id = a.id JOIN it_edit.u u ON u.t_id = a.id");
    assert_eq!(r.edit_sources.iter().map(|s| s.info.is_some()).collect::<Vec<_>>(), [false, true]);
    crate::query::close("it_edit");
    cl.batch_execute("DROP SCHEMA it_edit CASCADE").unwrap();
}
