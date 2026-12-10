//! Integration test Designer PostgreSQL: index khusus (GIN/GiST/BRIN/hash, ekspresi, parsial, INCLUDE, WITH, DESC/opclass).
//! Jalankan:  ADS_PG=127.0.0.1:5813 ADS_PW=testpw cargo test --lib it_pg_designer -- --test-threads=1

use crate::designer::{self, IndexDef};
use crate::driver::pg;
use crate::store::{ConnConfig, TEST_CONNS};

fn cfg() -> Option<ConnConfig> {
    let addr = std::env::var("ADS_PG").ok()?;
    let (host, port) = addr.split_once(':')?;
    Some(ConnConfig {
        id: "ds_pg".into(),
        name: "ds_pg".into(),
        engine: "postgres".into(),
        host: host.into(),
        port: port.parse().ok()?,
        user: "postgres".into(),
        pass: std::env::var("ADS_PW").unwrap_or_else(|_| "testpw".into()),
        ..Default::default()
    })
}

fn defs(c: &ConnConfig) -> Vec<String> {
    let mut cl = pg::connect(c).unwrap();
    cl.query("SELECT indexdef FROM pg_indexes WHERE schemaname = 'ds_s' AND tablename = 'dok' ORDER BY indexname", &[])
        .unwrap()
        .into_iter()
        .map(|r| r.get::<_, String>(0).replace("ds_s.dok", "dok"))
        .collect()
}

/// Index khusus tampil di Designer, bulat-pulang tanpa perubahan, bisa ditambah/diubah/dihapus, dan teks mentah berbahaya ditolak.
#[test]
fn it_pg_designer_special_indexes() {
    let Some(c) = cfg() else { return };
    {
        let mut reg = TEST_CONNS.lock().unwrap_or_else(|e| e.into_inner());
        reg.retain(|x| x.id != "ds_pg");
        reg.push(c.clone());
    }
    let mut cl = pg::connect(&c).unwrap();
    cl.batch_execute(
        r#"DROP SCHEMA IF EXISTS ds_s CASCADE; CREATE SCHEMA ds_s; CREATE EXTENSION IF NOT EXISTS pg_trgm;
         CREATE TABLE ds_s.dok (id serial PRIMARY KEY, nama text NOT NULL, kode text, tags text[], masa daterange, dibuat date, aktif boolean DEFAULT true, qty int);
         CREATE UNIQUE INDEX uq_kode ON ds_s.dok (kode);
         CREATE INDEX ix_lower ON ds_s.dok (lower(nama));
         CREATE INDEX ix_aktif ON ds_s.dok (nama) WHERE aktif;
         CREATE INDEX ix_cover ON ds_s.dok (kode) INCLUDE (qty, nama) WITH (fillfactor = 70);
         CREATE INDEX ix_tags ON ds_s.dok USING gin (tags);
         CREATE INDEX ix_masa ON ds_s.dok USING gist (masa);
         CREATE INDEX ix_brin ON ds_s.dok USING brin (dibuat);
         CREATE INDEX ix_hash ON ds_s.dok USING hash (kode);
         CREATE INDEX ix_trgm ON ds_s.dok USING gin (nama gin_trgm_ops);
         CREATE INDEX ix_desc ON ds_s.dok (qty DESC NULLS LAST, nama);
         CREATE INDEX ix_multi ON ds_s.dok ((qty * 2), lower(kode) text_pattern_ops);"#,
    )
    .unwrap();
    let before = defs(&c);
    let mut d = designer::load("ds_pg", "ds_s", "dok").unwrap();
    let names: Vec<&str> = d.indexes.iter().map(|i| i.name.as_str()).collect();
    for n in [
        "dok_pkey", "uq_kode", "ix_lower", "ix_aktif", "ix_cover", "ix_tags", "ix_masa", "ix_brin", "ix_hash", "ix_trgm", "ix_desc",
        "ix_multi",
    ] {
        assert!(names.contains(&n), "{n} harus tampil: {names:?}");
    }
    let by = |d: &designer::TableDesign, n: &str| d.indexes.iter().find(|i| i.name == n).cloned().unwrap();
    assert_eq!(
        (by(&d, "ix_tags").method.as_str(), by(&d, "ix_masa").method.as_str(), by(&d, "ix_hash").method.as_str()),
        ("gin", "gist", "hash")
    );
    assert_eq!(by(&d, "ix_lower").columns, vec!["lower(nama)"]);
    assert!(by(&d, "ix_aktif").predicate.contains("aktif"));
    assert_eq!(by(&d, "ix_cover").include, vec!["qty", "nama"]);
    assert!(by(&d, "ix_cover").options.contains("fillfactor"));
    assert_eq!(by(&d, "ix_desc").columns[0], "qty DESC NULLS LAST");
    assert_eq!(by(&d, "ix_trgm").columns, vec!["nama gin_trgm_ops"]);

    // Bulat-pulang: tidak ada perubahan = tidak ada statement.
    let p = designer::plan("ds_pg", "ds_s", &d).unwrap();
    assert!(p.statements.is_empty(), "{:?}", p.statements);

    // Tambah index GIN trigram + parsial, ubah kondisi ix_aktif, hapus ix_hash.
    d.indexes.push(IndexDef {
        name: "ix_baru".into(),
        kind: "INDEX".into(),
        columns: vec!["kode".into()],
        method: "brin".into(),
        predicate: "qty > 0".into(),
        ..Default::default()
    });
    d.indexes.iter_mut().find(|i| i.name == "ix_aktif").unwrap().predicate = "(aktif AND qty > 5)".into();
    d.indexes.retain(|i| i.name != "ix_hash");
    let p = designer::plan("ds_pg", "ds_s", &d).unwrap();
    let sql = p.statements.join("\n");
    assert!(sql.contains("CREATE INDEX \"ix_baru\"") && sql.contains("USING brin") && sql.contains("WHERE qty > 0"), "{sql}");
    assert!(sql.contains("DROP INDEX") && sql.contains("ix_hash") && sql.contains("ix_aktif"), "{sql}");
    let r = designer::apply("ds_pg", "ds_s", &d, &p.statements, true).unwrap();
    assert!(r.error.is_none(), "{:?} {:?}", r.error, r.failed_statement);
    let after = defs(&c);
    assert!(after.iter().any(|x| x.contains("ix_baru") && x.contains("brin") && x.contains("qty > 0")), "{after:?}");
    assert!(after.iter().any(|x| x.contains("ix_aktif") && x.contains("qty > 5")), "{after:?}");
    assert!(!after.iter().any(|x| x.contains("ix_hash")), "{after:?}");
    // Index yang tidak disentuh tidak berubah sama sekali.
    for n in ["ix_lower", "ix_cover", "ix_tags", "ix_masa", "ix_brin", "ix_trgm", "ix_desc", "ix_multi", "uq_kode"] {
        let b = before.iter().find(|x| x.contains(&format!(" {n} "))).unwrap();
        assert!(after.contains(b), "{n} berubah: {b}");
    }
    // Setelah apply, plan kosong lagi.
    let d2 = designer::load("ds_pg", "ds_s", "dok").unwrap();
    assert!(designer::plan("ds_pg", "ds_s", &d2).unwrap().statements.is_empty());

    // Validasi: tak boleh menyelipkan perintah, UNIQUE non-btree, kolom tidak ada, PRIMARY tidak biasa.
    let bad = |mut i: IndexDef, f: &dyn Fn(&mut IndexDef)| {
        f(&mut i);
        let mut dd = d2.clone();
        dd.indexes.push(i);
        designer::plan("ds_pg", "ds_s", &dd)
    };
    let base = IndexDef { name: "ix_x".into(), kind: "INDEX".into(), columns: vec!["kode".into()], ..Default::default() };
    assert!(bad(base.clone(), &|i| i.predicate = "true; DROP TABLE ds_s.dok".into()).is_err());
    assert!(bad(base.clone(), &|i| i.columns = vec!["lower(kode); DROP TABLE x".into()]).is_err());
    assert!(bad(base.clone(), &|i| i.options = "fillfactor=70) ; --".into()).is_err());
    assert!(bad(base.clone(), &|i| {
        i.kind = "UNIQUE".into();
        i.method = "gin".into();
    })
    .is_err());
    assert!(bad(base.clone(), &|i| i.columns = vec!["tidak_ada".into()]).is_err());
    assert!(bad(base.clone(), &|i| i.include = vec!["tidak_ada".into()]).is_err());
    assert!(bad(base.clone(), &|i| i.method = "gin; x".into()).is_err());
    assert!(bad(base, &|i| i.columns = vec!["kode".into()]).is_ok());

    // Index berurutan dalam CREATE TABLE baru (tabel baru dari Designer).
    let mut nt = designer::TableDesign { name: "baru".into(), ..d2.clone() };
    nt.original = None;
    nt.columns.iter_mut().for_each(|c| c.original = None);
    nt.fks.clear();
    nt.indexes = vec![
        IndexDef { name: "baru_pkey".into(), kind: "PRIMARY".into(), columns: vec!["id".into()], ..Default::default() },
        IndexDef {
            name: "ix_b_tags".into(),
            kind: "INDEX".into(),
            columns: vec!["tags".into()],
            method: "gin".into(),
            ..Default::default()
        },
        IndexDef {
            name: "ix_b_low".into(),
            kind: "INDEX".into(),
            columns: vec!["lower(nama)".into()],
            predicate: "aktif".into(),
            ..Default::default()
        },
    ];
    let np = designer::plan("ds_pg", "ds_s", &nt).unwrap();
    let r = designer::apply("ds_pg", "ds_s", &nt, &np.statements, true).unwrap();
    assert!(r.error.is_none(), "{:?} {:?}", r.error, r.failed_statement);
    let created: i64 = cl.query_one("SELECT count(*) FROM pg_indexes WHERE schemaname = 'ds_s' AND tablename = 'baru' AND (indexdef LIKE '%USING gin (tags)%' OR indexdef LIKE '%lower(nama)%WHERE%')", &[]).unwrap().get(0);
    assert_eq!(created, 2);

    // CONCURRENTLY: tambah/hapus index sekaligus perubahan kolom, dan error duplikat memberi catatan INVALID.
    cl.batch_execute("INSERT INTO ds_s.baru (nama, kode, qty) VALUES ('a', 'DUP', 1), ('b', 'DUP', 2)").unwrap();
    let mut b = designer::load("ds_pg", "ds_s", "baru").unwrap();
    b.index_concurrently = true;
    b.indexes.retain(|i| i.name != "ix_b_low");
    b.indexes.push(IndexDef { name: "ix_b_qty".into(), kind: "INDEX".into(), columns: vec!["qty".into()], ..Default::default() });
    b.columns.push(designer::ColumnDef {
        name: "ket".into(),
        data_type: "text".into(),
        nullable: true,
        default_kind: "null".into(),
        ..Default::default()
    });
    let bp = designer::plan("ds_pg", "ds_s", &b).unwrap();
    assert!(bp.statements.iter().any(|s| s == "DROP INDEX CONCURRENTLY \"ds_s\".\"ix_b_low\""), "{:?}", bp.statements);
    assert!(bp.statements.iter().any(|s| s.contains("CREATE INDEX CONCURRENTLY \"ix_b_qty\"")), "{:?}", bp.statements);
    let r = designer::apply("ds_pg", "ds_s", &b, &bp.statements, true).unwrap();
    assert!(r.error.is_none(), "{:?} {:?}", r.error, r.failed_statement);
    assert_eq!(
        cl.query_one("SELECT count(*) FROM pg_indexes WHERE schemaname = 'ds_s' AND tablename = 'baru' AND indexname = 'ix_b_qty'", &[])
            .unwrap()
            .get::<_, i64>(0),
        1
    );
    assert_eq!(
        cl.query_one("SELECT count(*) FROM pg_indexes WHERE schemaname = 'ds_s' AND tablename = 'baru' AND indexname = 'ix_b_low'", &[])
            .unwrap()
            .get::<_, i64>(0),
        0
    );

    // Duplikat pada CREATE UNIQUE INDEX CONCURRENTLY gagal dan menyebut status INVALID.
    let mut bad_u = designer::load("ds_pg", "ds_s", "baru").unwrap();
    bad_u.index_concurrently = true;
    bad_u.indexes.push(IndexDef { name: "uq_b_kode".into(), kind: "UNIQUE".into(), columns: vec!["kode".into()], ..Default::default() });
    let up = designer::plan("ds_pg", "ds_s", &bad_u).unwrap();
    let ur = designer::apply("ds_pg", "ds_s", &bad_u, &up.statements, true).unwrap();
    assert!(ur.error.as_deref().unwrap_or("").contains("INVALID"), "{:?}", ur.error);

    cl.batch_execute("DROP SCHEMA ds_s CASCADE").unwrap();
}
