//! Integration test: Audit Upgrade PostgreSQL.
//! Jalankan:  ADS_PG=127.0.0.1:5513 ADS_PG_TGT=127.0.0.1:5517 ADS_PW=testpw cargo test --lib it_pg_audit -- --test-threads=1 --nocapture
//! Tanpa ADS_PG test ini dilewati. ADS_PG_TGT (opsional) = server tujuan yang lebih baru.

use crate::audit;
use crate::driver::pg;
use crate::store::{ConnConfig, TEST_CONNS};

fn cfg(id: &str, var: &str) -> Option<ConnConfig> {
    let addr = std::env::var(var).or_else(|_| std::env::var("ADS_PG")).ok()?;
    let (host, port) = addr.split_once(':')?;
    Some(ConnConfig {
        id: id.into(),
        name: id.into(),
        engine: "postgres".into(),
        host: host.into(),
        port: port.parse().ok()?,
        user: "postgres".into(),
        pass: std::env::var("ADS_PW").unwrap_or_else(|_| "testpw".into()),
        ..Default::default()
    })
}

#[test]
fn it_pg_audit_upgrade() {
    let (Some(src), Some(tgt)) = (cfg("au_src", "ADS_PG"), cfg("au_tgt", "ADS_PG_TGT")) else { return };
    {
        let mut reg = TEST_CONNS.lock().unwrap_or_else(|e| e.into_inner());
        reg.retain(|c| c.id != "au_src" && c.id != "au_tgt");
        reg.push(src.clone());
        reg.push(tgt.clone());
    }
    let mut s = pg::connect(&src).unwrap();
    s.batch_execute(
        "SELECT lo_unlink(oid) FROM pg_largeobject_metadata WHERE oid = 424242;
         DROP SCHEMA IF EXISTS au_s CASCADE; DROP ROLE IF EXISTS au_role; CREATE ROLE au_role;
         CREATE SCHEMA au_s;
         CREATE EXTENSION IF NOT EXISTS pg_trgm;
         CREATE TYPE au_s.mood AS ENUM ('a', 'b');
         CREATE TABLE au_s.ok_tbl (id serial PRIMARY KEY, nama text);
         CREATE TABLE au_s.tanpa_pk (a int, b text);
         CREATE UNLOGGED TABLE au_s.log_cepat (id int PRIMARY KEY);
         CREATE TABLE au_s.induk (id int PRIMARY KEY, x int);
         CREATE TABLE au_s.anak (y int) INHERITS (au_s.induk);
         CREATE TABLE au_s.always_t (id int GENERATED ALWAYS AS IDENTITY PRIMARY KEY, v text);
         CREATE TABLE au_s.parted (id int, d date) PARTITION BY RANGE (d);
         CREATE TABLE au_s.parted_1 PARTITION OF au_s.parted FOR VALUES FROM ('2020-01-01') TO ('2021-01-01');
         CREATE VIEW au_s.v1 AS SELECT * FROM au_s.ok_tbl;
         CREATE FUNCTION au_s.f1() RETURNS trigger LANGUAGE plpgsql AS 'BEGIN RETURN NEW; END';
         CREATE TRIGGER trg1 BEFORE INSERT ON au_s.ok_tbl FOR EACH ROW EXECUTE FUNCTION au_s.f1();
         CREATE SEQUENCE au_s.seq_mandiri;
         GRANT SELECT ON au_s.ok_tbl TO au_role;
         SELECT lo_create(424242);",
    )
    .unwrap();

    let rep = audit::run("au_src", &["au_s".into()], Some("au_tgt")).unwrap();
    let has = |lvl: &str, cat: &str, obj: &str| rep.issues.iter().any(|i| i.level == lvl && i.category == cat && i.object.contains(obj));
    let dump =
        || rep.issues.iter().map(|i| format!("{} {} {} {}", i.level, i.category, i.object, i.message)).collect::<Vec<_>>().join("\n");
    assert!(has("info", "versi", "server") || has("error", "versi", "server"), "{}", dump());
    assert!(has("warn", "primary_key", "au_s.tanpa_pk"), "{}", dump());
    assert!(!has("warn", "primary_key", "au_s.ok_tbl"), "tabel ber-PK tidak boleh ditandai\n{}", dump());
    assert!(!has("warn", "primary_key", "parted_1"), "partisi tidak ditandai tanpa PK\n{}", dump());
    assert!(has("warn", "pewarisan", "au_s.anak"), "{}", dump());
    assert!(has("info", "unlogged", "au_s.log_cepat"), "{}", dump());
    assert!(has("info", "identity", "au_s.always_t"), "{}", dump());
    assert!(has("info", "hak_akses", "au_s"), "{}", dump());
    assert!(has("info", "ekstensi", "pg_trgm"), "{}", dump());
    assert!(has("warn", "large_object", "server"), "{}", dump());
    for o in ["sequence mandiri", "tabel partisi"] {
        assert!(has("warn", "tidak_disalin", o), "{o} harus dilaporkan\n{}", dump());
    }
    // Fungsi, trigger, dan tipe enum/domain kini disalin Clone, jadi tidak lagi dilaporkan sebagai "tidak disalin".
    for o in ["fungsi/prosedur", "trigger", "tipe enum/domain"] {
        assert!(!has("warn", "tidak_disalin", o), "{o} tidak boleh dilaporkan\n{}", dump());
    }
    assert!(has("info", "objek", "au_s"), "{}", dump());
    let d = &rep.databases[0];
    assert_eq!((d.name.as_str(), d.views, d.triggers, d.events), ("au_s", 1, 1, 0));
    assert_eq!(d.tables, 6, "tabel biasa: partisi induk dan anaknya tidak dihitung");
    assert_eq!(rep.counts.0, rep.issues.iter().filter(|i| i.level == "error").count());

    // Tanpa tujuan: ekstensi dilaporkan sebagai info umum.
    let solo = audit::run("au_src", &["au_s".into()], None).unwrap();
    assert!(solo.target.is_none() && solo.issues.iter().any(|i| i.category == "ekstensi" && i.object == "server"));

    // Downgrade (tujuan lebih lama) harus error — hanya bila kedua server berbeda versi.
    let back = audit::run("au_tgt", &[], Some("au_src")).unwrap();
    let (sm, tm) = (back.source.major, back.target.as_ref().unwrap().major);
    assert_eq!(back.issues.iter().any(|i| i.level == "error" && i.category == "versi"), tm < sm, "src {sm} tgt {tm}");

    s.batch_execute("DROP SCHEMA au_s CASCADE; DROP ROLE au_role; SELECT lo_unlink(424242);").unwrap();
}
