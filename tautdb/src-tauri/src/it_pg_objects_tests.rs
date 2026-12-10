//! Integration test editor View/Function/Procedure PostgreSQL (objects.rs → objects_pg.rs).
//! Jalankan:  ADS_PG=127.0.0.1:5813 ADS_PW=testpw cargo test --lib it_pg_objects -- --test-threads=1

use crate::driver::pg;
use crate::objects::{self, RoutineRunSpec, SaveSpec};
use crate::store::{ConnConfig, TEST_CONNS};

const ID: &str = "obj_pg";
const S: &str = "obj_s";

fn cfg() -> Option<ConnConfig> {
    let addr = std::env::var("ADS_PG").ok()?;
    let (host, port) = addr.split_once(':')?;
    Some(ConnConfig {
        id: ID.into(),
        name: ID.into(),
        engine: "postgres".into(),
        host: host.into(),
        port: port.parse().ok()?,
        user: "postgres".into(),
        pass: std::env::var("ADS_PW").unwrap_or_else(|_| "testpw".into()),
        ..Default::default()
    })
}

fn save(kind: &str, original: &str, sql: &str) -> Result<objects::SaveResult, String> {
    objects::save(&SaveSpec {
        conn_id: ID.into(),
        db: S.into(),
        kind: kind.into(),
        original: original.into(),
        sql: sql.into(),
        strip_definer: false,
    })
}

fn one(c: &ConnConfig, sql: &str) -> Option<String> {
    pg::connect(c).unwrap().query_opt(sql, &[]).unwrap().and_then(|r| r.get::<_, Option<String>>(0))
}

fn names(kind: &str) -> Vec<String> {
    objects::list(ID, S).unwrap().into_iter().filter(|o| o.kind == kind).map(|o| o.name).collect()
}

fn run(name: &str, kind: &str, args: Vec<Option<String>>, mode: &str, confirmed: bool) -> objects::RoutineRunResult {
    objects::run(&RoutineRunSpec {
        session: "it-obj".into(),
        conn_id: ID.into(),
        db: S.into(),
        kind: kind.into(),
        name: name.into(),
        args,
        mode: mode.into(),
        max_rows: 100,
        confirmed,
    })
    .unwrap()
}

#[test]
fn it_pg_objects_editor() {
    let Some(c) = cfg() else { return };
    {
        let mut reg = TEST_CONNS.lock().unwrap_or_else(|e| e.into_inner());
        reg.retain(|x| x.id != ID);
        reg.push(c.clone());
    }
    let mut cl = pg::connect(&c).unwrap();
    cl.batch_execute(
        r#"DROP SCHEMA IF EXISTS obj_s CASCADE; DROP SCHEMA IF EXISTS obj_other CASCADE;
           DO $$ BEGIN IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'obj_reader') THEN CREATE ROLE obj_reader; END IF; END $$;
           CREATE SCHEMA obj_s; CREATE SCHEMA obj_other;
           CREATE TABLE obj_s.barang (id int PRIMARY KEY, nama text NOT NULL, harga numeric(10,2), aktif boolean DEFAULT true);
           INSERT INTO obj_s.barang VALUES (1, 'pena', 5000, true), (2, 'buku', 12000, true), (3, 'tas', 90000, false);
           CREATE VIEW obj_s.v_aktif AS SELECT id, nama FROM obj_s.barang WHERE aktif;
           COMMENT ON VIEW obj_s.v_aktif IS 'barang aktif';
           GRANT SELECT ON obj_s.v_aktif TO obj_reader;
           CREATE VIEW obj_s.v_pakai AS SELECT nama FROM obj_s.v_aktif;
           CREATE MATERIALIZED VIEW obj_s.mv_total AS SELECT count(*) AS n FROM obj_s.barang;
           CREATE FUNCTION obj_s.harga_x(p_id int, p_kali int DEFAULT 1) RETURNS numeric LANGUAGE sql AS $$ SELECT harga * p_kali FROM obj_s.barang WHERE id = p_id $$;
           CREATE FUNCTION obj_s.harga_x(p_nama text) RETURNS numeric LANGUAGE sql AS $$ SELECT harga FROM obj_s.barang WHERE nama = p_nama $$;
           COMMENT ON FUNCTION obj_s.harga_x(int, int) IS 'harga dikali';
           REVOKE ALL ON FUNCTION obj_s.harga_x(int, int) FROM PUBLIC;
           GRANT EXECUTE ON FUNCTION obj_s.harga_x(int, int) TO obj_reader;
           CREATE FUNCTION obj_s.daftar(p_min numeric) RETURNS TABLE(id int, nama text) LANGUAGE sql AS $$ SELECT id, nama FROM obj_s.barang WHERE harga >= p_min ORDER BY id $$;
           CREATE PROCEDURE obj_s.naikkan(p_id int, INOUT p_harga numeric) LANGUAGE plpgsql AS $$
             BEGIN UPDATE obj_s.barang SET harga = harga + p_harga WHERE id = p_id; SELECT harga INTO p_harga FROM obj_s.barang WHERE id = p_id; END $$;"#,
    )
    .unwrap();

    // Daftar: view + materialized view, overload function dibedakan tanda tangan, procedure.
    let views = names("VIEW");
    assert_eq!(views, vec!["mv_total", "v_aktif", "v_pakai"]);
    let funcs = names("FUNCTION");
    assert!(funcs.contains(&"harga_x(p_id integer, p_kali integer)".to_string()), "{funcs:?}");
    assert!(funcs.contains(&"harga_x(p_nama text)".to_string()), "{funcs:?}");
    // PG 17 menulis "IN p_id integer", PG 13 "p_id integer".
    let procs = names("PROCEDURE");
    assert_eq!(procs.len(), 1);
    let proc_name = procs[0].clone();
    assert!(proc_name.starts_with("naikkan(") && proc_name.ends_with("INOUT p_harga numeric)"), "{proc_name}");

    // Definisi bulat-pulang: menyimpan definisi yang sama tidak mengubah apa pun (ditolak, transaksi di-ROLLBACK).
    let vdef = objects::ddl(ID, S, "VIEW", "v_aktif").unwrap();
    assert!(vdef.starts_with("CREATE OR REPLACE VIEW \"obj_s\".\"v_aktif\" AS"), "{vdef}");
    assert!(save("VIEW", "v_aktif", &vdef).unwrap_err().contains("Tidak ada VIEW"));
    let fdef = objects::ddl(ID, S, "FUNCTION", "harga_x(p_id integer, p_kali integer)").unwrap();
    assert!(fdef.contains("CREATE OR REPLACE FUNCTION obj_s.harga_x(p_id integer, p_kali integer DEFAULT 1)"), "{fdef}");

    // Ubah isi function (OID sama): komentar & hak akses tetap.
    let fdef2 = fdef.replace("SELECT harga * p_kali", "SELECT harga * p_kali + 0");
    let r = save("FUNCTION", "harga_x(p_id integer, p_kali integer)", &fdef2).unwrap();
    assert!(r.message.contains("diperbarui"), "{}", r.message);
    // Ubah tipe kembalian: CREATE OR REPLACE ditolak → DROP + CREATE dalam satu transaksi, properti dibawa.
    let fdef3 = fdef2.replace("RETURNS numeric", "RETURNS text").replace("SELECT harga * p_kali + 0", "SELECT (harga * p_kali)::text");
    let r = save("FUNCTION", "harga_x(p_id integer, p_kali integer)", &fdef3).unwrap();
    assert!(r.message.contains("Dibuat ulang"), "{}", r.message);
    assert_eq!(one(&c, "SELECT obj_description('obj_s.harga_x(int,int)'::regprocedure, 'pg_proc')").as_deref(), Some("harga dikali"));
    let acl = one(&c, "SELECT proacl::text FROM pg_proc WHERE oid = 'obj_s.harga_x(int,int)'::regprocedure").unwrap();
    assert!(acl.contains("obj_reader=X"), "{acl}");
    assert!(!acl.contains("{=X") && !acl.contains(",=X"), "EXECUTE untuk PUBLIC tidak boleh muncul kembali: {acl}");
    assert_eq!(one(&c, "SELECT pg_get_function_result('obj_s.harga_x(int,int)'::regprocedure)").as_deref(), Some("text"));

    // Function baru dengan tanda tangan yang sudah ada ditolak, yang lama utuh.
    let dup = "CREATE FUNCTION harga_x(p_nama text) RETURNS numeric LANGUAGE sql AS $$ SELECT 0::numeric $$";
    assert!(save("FUNCTION", "", dup).unwrap_err().contains("Sudah ada"));
    assert!(one(&c, "SELECT prosrc FROM pg_proc WHERE oid = 'obj_s.harga_x(text)'::regprocedure").unwrap().contains("nama = p_nama"));
    // Objek yang dibuat di schema lain ditolak, tidak ada yang tertinggal.
    let other = "CREATE FUNCTION obj_other.f() RETURNS int LANGUAGE sql AS $$ SELECT 1 $$";
    assert!(save("FUNCTION", "", other).unwrap_err().contains("schema lain"));
    assert_eq!(one(&c, "SELECT count(*)::text FROM pg_proc WHERE pronamespace = 'obj_other'::regnamespace").as_deref(), Some("0"));
    // Lebih dari satu statement & jenis yang salah ditolak.
    assert!(save("FUNCTION", "", "CREATE FUNCTION a() RETURNS int LANGUAGE sql AS $$ SELECT 1 $$; DROP TABLE barang").is_err());
    assert!(save("PROCEDURE", "", "CREATE FUNCTION a() RETURNS int LANGUAGE sql AS $$ SELECT 1 $$").is_err());

    // Function baru (tanpa OR REPLACE di teks) lalu ganti tanda tangan: yang lama dihapus, tidak ada overload tertinggal.
    let r = save("FUNCTION", "", "CREATE FUNCTION diskon(p numeric) RETURNS numeric LANGUAGE sql AS $$ SELECT p * 0.9 $$").unwrap();
    assert_eq!(r.name, "diskon(p numeric)");
    let r = save(
        "FUNCTION",
        "diskon(p numeric)",
        "CREATE FUNCTION diskon(p numeric, persen int) RETURNS numeric LANGUAGE sql AS $$ SELECT p * (100 - persen) / 100 $$",
    )
    .unwrap();
    assert_eq!(r.name, "diskon(p numeric, persen integer)");
    assert!(r.message.contains("diganti menjadi"), "{}", r.message);
    assert_eq!(names("FUNCTION").iter().filter(|n| n.starts_with("diskon(")).count(), 1);

    // View: hapus kolom → dibuat ulang; ditolak bila dipakai view lain (tidak ada yang berubah).
    let narrow = "CREATE VIEW v_aktif AS SELECT id FROM barang WHERE aktif";
    let e = save("VIEW", "v_aktif", narrow).unwrap_err();
    assert!(e.contains("tidak bisa dihapus"), "{e}");
    assert!(one(&c, "SELECT pg_get_viewdef('obj_s.v_aktif'::regclass)").unwrap().contains("nama"));
    cl.batch_execute("DROP VIEW obj_s.v_pakai").unwrap();
    let r = save("VIEW", "v_aktif", narrow).unwrap();
    assert!(r.message.contains("Dibuat ulang"), "{}", r.message);
    assert_eq!(one(&c, "SELECT obj_description('obj_s.v_aktif'::regclass, 'pg_class')").as_deref(), Some("barang aktif"));
    assert_eq!(one(&c, "SELECT has_table_privilege('obj_reader', 'obj_s.v_aktif', 'SELECT')::text").as_deref(), Some("true"));
    // Ganti nama view: yang lama hilang, komentar dibawa.
    let r = save("VIEW", "v_aktif", "CREATE VIEW v_barang_aktif AS SELECT id FROM barang WHERE aktif").unwrap();
    assert_eq!(r.name, "v_barang_aktif");
    assert_eq!(names("VIEW"), vec!["mv_total", "v_barang_aktif"]);
    assert_eq!(one(&c, "SELECT obj_description('obj_s.v_barang_aktif'::regclass, 'pg_class')").as_deref(), Some("barang aktif"));
    // Materialized view: dibuat ulang dengan definisi baru.
    let mdef = objects::ddl(ID, S, "VIEW", "mv_total").unwrap();
    assert!(mdef.starts_with("CREATE MATERIALIZED VIEW"), "{mdef}");
    save("VIEW", "mv_total", &mdef.replace("count(*) AS n", "count(*) AS n, sum(harga) AS total")).unwrap();
    assert_eq!(one(&c, "SELECT total::text FROM obj_s.mv_total").as_deref(), Some("107000.00"));

    // Parameter & jalankan.
    let ps = objects::params(ID, S, "PROCEDURE", &proc_name).unwrap();
    assert_eq!(ps.iter().map(|p| p.mode.as_str()).collect::<Vec<_>>(), vec!["IN", "INOUT"]);
    let ps = objects::params(ID, S, "FUNCTION", "daftar(p_min numeric)").unwrap();
    assert_eq!(ps.iter().map(|p| p.mode.as_str()).collect::<Vec<_>>(), vec!["IN", "OUT", "OUT"]);
    let r = run("daftar(p_min numeric)", "FUNCTION", vec![Some("10000".into()), None, None], "read", false);
    let x = r.result.unwrap();
    assert!(x.error.is_none(), "{:?}", x.error);
    assert_eq!(x.columns, vec!["id", "nama"]);
    assert_eq!(x.rows.len(), 2);
    let r = run("harga_x(p_nama text)", "FUNCTION", vec![Some("tas'; DROP TABLE obj_s.barang; --".into())], "read", false);
    assert!(r.result.unwrap().rows[0][0].is_none());
    // Baca saja: procedure yang menulis gagal dan tidak mengubah data.
    let r = run(&proc_name, "PROCEDURE", vec![Some("1".into()), Some("500".into())], "read", false);
    assert!(r.result.unwrap().error.unwrap().contains("read-only"));
    assert_eq!(one(&c, "SELECT harga::text FROM obj_s.barang WHERE id = 1").as_deref(), Some("5000.00"));
    // Auto-commit butuh konfirmasi, lalu nilai INOUT dikembalikan.
    assert!(run(&proc_name, "PROCEDURE", vec![Some("1".into()), Some("500".into())], "auto", false).needs_confirm);
    let r = run(&proc_name, "PROCEDURE", vec![Some("1".into()), Some("500".into())], "auto", true);
    assert!(r.result.as_ref().unwrap().error.is_none(), "{:?}", r.result);
    assert_eq!(r.outs, vec![("p_harga".to_string(), Some("5500.00".to_string()))]);
    assert_eq!(one(&c, "SELECT harga::text FROM obj_s.barang WHERE id = 1").as_deref(), Some("5500.00"));

    // RAISE NOTICE tertangkap saat menjalankan function.
    save(
        "FUNCTION",
        "",
        "CREATE FUNCTION sapa(nama text) RETURNS text LANGUAGE plpgsql AS $$ BEGIN RAISE NOTICE 'halo %', nama; RETURN 'ok ' || nama; END $$",
    )
    .unwrap();
    let r = run("sapa(nama text)", "FUNCTION", vec![Some("Dunia".into())], "read", false);
    assert!(r.result.as_ref().unwrap().error.is_none(), "{:?}", r.result);
    assert!(r.notices.iter().any(|n| n.contains("NOTICE") && n.contains("halo Dunia")), "{:?}", r.notices);

    // Hapus: konfirmasi nama tanpa argumen; overload lain tetap ada.
    assert!(objects::drop(ID, S, "FUNCTION", "harga_x(p_nama text)", "salah").is_err());
    let sql = objects::drop(ID, S, "FUNCTION", "harga_x(p_nama text)", "harga_x").unwrap();
    assert_eq!(sql, "DROP FUNCTION obj_s.harga_x(p_nama text)");
    assert_eq!(names("FUNCTION").iter().filter(|n| n.starts_with("harga_x(")).count(), 1);
    objects::drop(ID, S, "VIEW", "mv_total", "mv_total").unwrap();
    assert_eq!(names("VIEW"), vec!["v_barang_aktif"]);

    cl.batch_execute("DROP SCHEMA obj_s CASCADE; DROP SCHEMA obj_other CASCADE").unwrap();
}
