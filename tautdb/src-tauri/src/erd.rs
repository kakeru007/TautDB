//! Pratinjau Diagram ERD: membaca tabel, kolom, primary key, dan foreign key satu database/skema
//! sekaligus (bukan per tabel) untuk digambar di UI.
//!
//! Hanya membaca metadata (information_schema / katalog PostgreSQL / PRAGMA SQLite); isi tabel
//! tidak disentuh. Export menulis file `.svg` yang digambar UI ke path pilihan pengguna.

use crate::db;
use crate::driver::{pg, sqlite, Engine};
use crate::store::ConnConfig;
use mysql::prelude::Queryable;
use mysql::Row;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ErdColumn {
    pub name: String,
    pub col_type: String,
    pub nullable: bool,
    pub pk: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ErdTable {
    pub name: String,
    pub is_view: bool,
    pub columns: Vec<ErdColumn>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ErdRelation {
    pub name: String,
    pub table: String,
    pub columns: Vec<String>,
    /// Kosong bila tabel induk ada di database/skema yang sama.
    pub ref_schema: String,
    pub ref_table: String,
    pub ref_columns: Vec<String>,
    pub on_delete: String,
    pub on_update: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ErdSchema {
    pub engine: String,
    pub db_name: String,
    pub tables: Vec<ErdTable>,
    pub relations: Vec<ErdRelation>,
}

/// Satu baris metadata kolom.
struct ColRow {
    table: String,
    col: ErdColumn,
}

/// Satu pasangan kolom FK; baris dengan (tabel, nama constraint) sama digabung berurutan.
#[derive(Debug, Clone, Default)]
struct FkRow {
    name: String,
    table: String,
    column: String,
    ref_schema: String,
    ref_table: String,
    ref_column: String,
    on_delete: String,
    on_update: String,
}

fn group_fks(rows: Vec<FkRow>, db_name: &str) -> Vec<ErdRelation> {
    let mut out: Vec<ErdRelation> = Vec::new();
    let mut idx: HashMap<(String, String), usize> = HashMap::new();
    for r in rows {
        let key = (r.table.clone(), r.name.clone());
        match idx.get(&key) {
            Some(&i) => {
                out[i].columns.push(r.column);
                out[i].ref_columns.push(r.ref_column);
            }
            None => {
                idx.insert(key, out.len());
                let ref_schema = if r.ref_schema.is_empty() || r.ref_schema == db_name { String::new() } else { r.ref_schema };
                out.push(ErdRelation {
                    name: r.name,
                    table: r.table,
                    columns: vec![r.column],
                    ref_schema,
                    ref_table: r.ref_table,
                    ref_columns: vec![r.ref_column],
                    on_delete: r.on_delete,
                    on_update: r.on_update,
                });
            }
        }
    }
    out
}

/// Gabungkan daftar tabel, kolom, dan relasi. Relasi dari tabel yang tidak ada di daftar
/// (mis. partisi PostgreSQL) dibuang supaya diagram tidak menggambar garis tanpa asal.
fn assemble(engine: Engine, db_name: &str, tables: Vec<(String, bool)>, cols: Vec<ColRow>, relations: Vec<ErdRelation>) -> ErdSchema {
    let mut by_table: BTreeMap<String, Vec<ErdColumn>> = BTreeMap::new();
    for c in cols {
        by_table.entry(c.table).or_default().push(c.col);
    }
    let mut out: Vec<ErdTable> =
        tables.into_iter().map(|(name, is_view)| ErdTable { columns: by_table.remove(&name).unwrap_or_default(), name, is_view }).collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    let names: HashSet<&str> = out.iter().map(|t| t.name.as_str()).collect();
    let relations = relations.into_iter().filter(|r| names.contains(r.table.as_str())).collect();
    ErdSchema { engine: engine.as_str().into(), db_name: db_name.into(), tables: out, relations }
}

pub fn load(c: &ConnConfig, db_name: &str) -> Result<ErdSchema, String> {
    if db_name.trim().is_empty() {
        return Err("Pilih database terlebih dahulu.".into());
    }
    match c.engine_kind() {
        Engine::MariaDb | Engine::MySql => load_mysql(c, db_name),
        Engine::Postgres => load_pg(c, db_name),
        Engine::Sqlite => load_sqlite(c, db_name),
    }
}

fn s(v: &[Option<String>], i: usize) -> String {
    v.get(i).cloned().flatten().unwrap_or_default()
}

fn load_mysql(c: &ConnConfig, db_name: &str) -> Result<ErdSchema, String> {
    let mut conn = db::pooled(c)?;
    let trows: Vec<Row> = conn
        .exec("SELECT TABLE_NAME, TABLE_TYPE FROM information_schema.TABLES WHERE TABLE_SCHEMA=? ORDER BY TABLE_NAME", (db_name,))
        .map_err(db::err)?;
    let tables: Vec<(String, bool)> =
        trows.iter().map(db::row_strings).filter(|r| s(r, 1) != "SEQUENCE").map(|r| (s(&r, 0), s(&r, 1).contains("VIEW"))).collect();

    let pkrows: Vec<Row> = conn
        .exec(
            "SELECT TABLE_NAME, COLUMN_NAME FROM information_schema.KEY_COLUMN_USAGE \
             WHERE TABLE_SCHEMA=? AND CONSTRAINT_NAME='PRIMARY'",
            (db_name,),
        )
        .map_err(db::err)?;
    let pks: HashSet<(String, String)> = pkrows.iter().map(db::row_strings).map(|r| (s(&r, 0), s(&r, 1))).collect();

    let crows: Vec<Row> = conn
        .exec(
            "SELECT TABLE_NAME, COLUMN_NAME, COLUMN_TYPE, IS_NULLABLE FROM information_schema.COLUMNS \
             WHERE TABLE_SCHEMA=? ORDER BY TABLE_NAME, ORDINAL_POSITION",
            (db_name,),
        )
        .map_err(db::err)?;
    let cols = crows
        .iter()
        .map(db::row_strings)
        .map(|r| {
            let (table, name) = (s(&r, 0), s(&r, 1));
            let pk = pks.contains(&(table.clone(), name.clone()));
            ColRow { col: ErdColumn { name, col_type: s(&r, 2), nullable: s(&r, 3) == "YES", pk }, table }
        })
        .collect();

    let frows: Vec<Row> = conn
        .exec(
            "SELECT k.CONSTRAINT_NAME, k.TABLE_NAME, k.COLUMN_NAME, k.REFERENCED_TABLE_SCHEMA, k.REFERENCED_TABLE_NAME, \
             k.REFERENCED_COLUMN_NAME, IFNULL(r.DELETE_RULE,''), IFNULL(r.UPDATE_RULE,'') \
             FROM information_schema.KEY_COLUMN_USAGE k \
             LEFT JOIN information_schema.REFERENTIAL_CONSTRAINTS r \
               ON r.CONSTRAINT_SCHEMA=k.CONSTRAINT_SCHEMA AND r.CONSTRAINT_NAME=k.CONSTRAINT_NAME AND r.TABLE_NAME=k.TABLE_NAME \
             WHERE k.TABLE_SCHEMA=? AND k.REFERENCED_TABLE_NAME IS NOT NULL \
             ORDER BY k.TABLE_NAME, k.CONSTRAINT_NAME, k.ORDINAL_POSITION",
            (db_name,),
        )
        .map_err(db::err)?;
    let fks = frows
        .iter()
        .map(db::row_strings)
        .map(|r| FkRow {
            name: s(&r, 0),
            table: s(&r, 1),
            column: s(&r, 2),
            ref_schema: s(&r, 3),
            ref_table: s(&r, 4),
            ref_column: s(&r, 5),
            on_delete: s(&r, 6),
            on_update: s(&r, 7),
        })
        .collect();
    Ok(assemble(c.engine_kind(), db_name, tables, cols, group_fks(fks, db_name)))
}

/// Kode aksi FK di `pg_constraint.confdeltype/confupdtype`.
fn pg_fk_action(code: &str) -> String {
    match code {
        "r" => "RESTRICT",
        "c" => "CASCADE",
        "n" => "SET NULL",
        "d" => "SET DEFAULT",
        _ => "NO ACTION",
    }
    .into()
}

fn load_pg(c: &ConnConfig, schema: &str) -> Result<ErdSchema, String> {
    let mut client = pg::connect(c)?;
    let tables = client
        .query(
            "SELECT c.relname::text, c.relkind IN ('v', 'm') FROM pg_class c \
             JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND c.relkind IN ('r', 'p', 'v', 'm') AND NOT c.relispartition ORDER BY c.relname",
            &[&schema],
        )
        .map_err(pg::pg_err)?
        .into_iter()
        .map(|r| (r.get::<_, String>(0), r.get::<_, bool>(1)))
        .collect();
    let cols = client
        .query(
            "SELECT c.relname::text, a.attname::text, format_type(a.atttypid, a.atttypmod), NOT a.attnotnull, \
             COALESCE(a.attnum = ANY(pk.conkey), false) \
             FROM pg_attribute a \
             JOIN pg_class c ON c.oid = a.attrelid \
             JOIN pg_namespace n ON n.oid = c.relnamespace \
             LEFT JOIN pg_constraint pk ON pk.conrelid = c.oid AND pk.contype = 'p' \
             WHERE n.nspname = $1 AND c.relkind IN ('r', 'p', 'v', 'm') AND NOT c.relispartition \
               AND a.attnum > 0 AND NOT a.attisdropped \
             ORDER BY c.relname, a.attnum",
            &[&schema],
        )
        .map_err(pg::pg_err)?
        .into_iter()
        .map(|r| ColRow { table: r.get(0), col: ErdColumn { name: r.get(1), col_type: r.get(2), nullable: r.get(3), pk: r.get(4) } })
        .collect();
    let fks = client
        .query(
            "SELECT con.conname::text, src.relname::text, sa.attname::text, rn.nspname::text, ref.relname::text, \
             ra.attname::text, con.confdeltype::text, con.confupdtype::text \
             FROM pg_constraint con \
             JOIN pg_class src ON src.oid = con.conrelid \
             JOIN pg_namespace sn ON sn.oid = src.relnamespace \
             JOIN pg_class ref ON ref.oid = con.confrelid \
             JOIN pg_namespace rn ON rn.oid = ref.relnamespace \
             CROSS JOIN LATERAL unnest(con.conkey, con.confkey) WITH ORDINALITY AS k(src_att, ref_att, ord) \
             JOIN pg_attribute sa ON sa.attrelid = src.oid AND sa.attnum = k.src_att \
             JOIN pg_attribute ra ON ra.attrelid = ref.oid AND ra.attnum = k.ref_att \
             WHERE con.contype = 'f' AND sn.nspname = $1 \
             ORDER BY src.relname, con.conname, k.ord",
            &[&schema],
        )
        .map_err(pg::pg_err)?
        .into_iter()
        .map(|r| FkRow {
            name: r.get(0),
            table: r.get(1),
            column: r.get(2),
            ref_schema: r.get(3),
            ref_table: r.get(4),
            ref_column: r.get(5),
            on_delete: pg_fk_action(&r.get::<_, String>(6)),
            on_update: pg_fk_action(&r.get::<_, String>(7)),
        })
        .collect();
    Ok(assemble(Engine::Postgres, schema, tables, cols, group_fks(fks, schema)))
}

fn load_sqlite(c: &ConnConfig, db_name: &str) -> Result<ErdSchema, String> {
    let conn = sqlite::connect(c)?;
    let q = |n: &str| Engine::Sqlite.quote_ident(n);
    let schema = q(if db_name.trim().is_empty() { "main" } else { db_name.trim() });
    let tables: Vec<(String, bool)> = {
        let mut st = conn
            .prepare(&format!(
                "SELECT name, type = 'view' FROM {schema}.sqlite_master \
                 WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%' ORDER BY name"
            ))
            .map_err(sqlite::sq_err)?;
        let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? != 0))).map_err(sqlite::sq_err)?;
        rows.collect::<Result<_, _>>().map_err(sqlite::sq_err)?
    };

    let mut cols = Vec::new();
    let mut pk_of: HashMap<String, Vec<(i64, String)>> = HashMap::new();
    for (t, _) in &tables {
        let mut st = conn.prepare(&format!("PRAGMA {schema}.table_xinfo({})", q(t))).map_err(sqlite::sq_err)?;
        let rows = st
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    r.get::<_, i64>(3)? != 0,
                    r.get::<_, i64>(5)?,
                    r.get::<_, i64>(6)?,
                ))
            })
            .map_err(sqlite::sq_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(sqlite::sq_err)?;
        for (name, col_type, notnull, pk, hidden) in rows {
            if hidden == 1 {
                continue;
            }
            if pk > 0 {
                pk_of.entry(t.clone()).or_default().push((pk, name.clone()));
            }
            cols.push(ColRow { table: t.clone(), col: ErdColumn { name, col_type, nullable: !notnull && pk == 0, pk: pk > 0 } });
        }
    }
    for v in pk_of.values_mut() {
        v.sort();
    }

    let mut fks = Vec::new();
    for (t, is_view) in &tables {
        if *is_view {
            continue;
        }
        let mut st = conn.prepare(&format!("PRAGMA {schema}.foreign_key_list({})", q(t))).map_err(sqlite::sq_err)?;
        // id, seq, table, from, to, on_update, on_delete
        let rows = st
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                ))
            })
            .map_err(sqlite::sq_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(sqlite::sq_err)?;
        let mut rows = rows;
        rows.sort_by_key(|r| (r.0, r.1));
        for (id, seq, ref_table, from, to, on_update, on_delete) in rows {
            // `REFERENCES induk` tanpa kolom = primary key tabel induk.
            let ref_column =
                to.unwrap_or_else(|| pk_of.get(&ref_table).and_then(|pk| pk.get(seq as usize)).map(|(_, n)| n.clone()).unwrap_or_default());
            fks.push(FkRow {
                name: format!("fk_{t}_{id}"),
                table: t.clone(),
                column: from,
                ref_schema: String::new(),
                ref_table,
                ref_column,
                on_delete,
                on_update,
            });
        }
    }
    Ok(assemble(Engine::Sqlite, db_name, tables, cols, group_fks(fks, db_name)))
}

// --------------------------------------------------------------------------
// Export
// --------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ExportSvgReq {
    pub path: String,
    pub svg: String,
    #[serde(default)]
    pub overwrite: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExportSvgResult {
    pub path: String,
    pub bytes: u64,
}

const MAX_SVG_BYTES: usize = 64 * 1024 * 1024;

pub fn export_svg(req: &ExportSvgReq) -> Result<ExportSvgResult, String> {
    let path = req.path.trim();
    if !path.to_ascii_lowercase().ends_with(".svg") {
        return Err("File tujuan harus berekstensi .svg.".into());
    }
    let body = req.svg.trim_start();
    if !(body.starts_with("<svg") || body.starts_with("<?xml")) {
        return Err("Isi diagram bukan SVG yang valid.".into());
    }
    if req.svg.len() > MAX_SVG_BYTES {
        return Err("Diagram terlalu besar untuk diekspor (> 64 MB).".into());
    }
    crate::tabular::ensure_writable_path(path, req.overwrite)?;
    std::fs::write(path, req.svg.as_bytes()).map_err(|e| format!("Gagal menulis {path}: {e}"))?;
    Ok(ExportSvgResult { path: path.into(), bytes: req.svg.len() as u64 })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    fn fk(name: &str, table: &str, col: &str, rs: &str, rt: &str, rc: &str) -> FkRow {
        FkRow {
            name: name.into(),
            table: table.into(),
            column: col.into(),
            ref_schema: rs.into(),
            ref_table: rt.into(),
            ref_column: rc.into(),
            ..Default::default()
        }
    }

    #[test]
    fn groups_composite_and_cross_schema_fks() {
        let rels = group_fks(
            vec![
                fk("fk_a", "detail", "order_id", "app", "orders", "id"),
                fk("fk_a", "detail", "line_no", "app", "orders", "line"),
                fk("fk_b", "detail", "kota_id", "legacy", "kota", "id"),
                // Nama constraint sama di tabel lain = relasi berbeda.
                fk("fk_a", "other", "x", "app", "orders", "id"),
            ],
            "app",
        );
        assert_eq!(rels.len(), 3);
        assert_eq!(rels[0].columns, vec!["order_id", "line_no"]);
        assert_eq!(rels[0].ref_columns, vec!["id", "line"]);
        assert_eq!(rels[0].ref_schema, "");
        assert_eq!(rels[1].ref_schema, "legacy");
        assert_eq!(rels[2].table, "other");
    }

    #[test]
    fn assemble_drops_relations_from_unknown_tables() {
        let cols =
            vec![ColRow { table: "b".into(), col: ErdColumn { name: "id".into(), col_type: "int".into(), nullable: false, pk: true } }];
        let rels = group_fks(vec![fk("f1", "b", "a_id", "", "a", "id"), fk("f2", "part_1", "a_id", "", "a", "id")], "s");
        let schema = assemble(Engine::Postgres, "s", vec![("b".into(), false), ("a".into(), false)], cols, rels);
        assert_eq!(schema.tables.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), vec!["a", "b"]);
        assert!(schema.tables[0].columns.is_empty());
        assert_eq!(schema.relations.len(), 1);
        assert_eq!(schema.relations[0].name, "f1");
    }

    #[test]
    fn pg_actions_map_to_sql_names() {
        assert_eq!(pg_fk_action("c"), "CASCADE");
        assert_eq!(pg_fk_action("n"), "SET NULL");
        assert_eq!(pg_fk_action("a"), "NO ACTION");
    }

    #[test]
    fn sqlite_erd_reads_pk_fk_and_views() {
        let dir = std::env::temp_dir().join("ads_erd_test");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join(format!("erd_{}.sqlite", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE kota (id INTEGER PRIMARY KEY, nama TEXT NOT NULL);
             CREATE TABLE pesanan (no INTEGER, cabang TEXT, PRIMARY KEY (no, cabang));
             CREATE TABLE alamat (
                 id INTEGER PRIMARY KEY,
                 kota_id INTEGER REFERENCES kota ON DELETE CASCADE,
                 p_no INTEGER, p_cabang TEXT,
                 FOREIGN KEY (p_no, p_cabang) REFERENCES pesanan (no, cabang));
             CREATE VIEW v_alamat AS SELECT a.id, k.nama FROM alamat a JOIN kota k ON k.id = a.kota_id;",
        )
        .unwrap();
        drop(conn);
        let cfg = ConnConfig { engine: "sqlite".into(), host: path.to_string_lossy().into_owned(), ..Default::default() };

        let erd = load(&cfg, "main").unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(erd.engine, "sqlite");
        let names: Vec<_> = erd.tables.iter().map(|t| (t.name.as_str(), t.is_view)).collect();
        assert_eq!(names, vec![("alamat", false), ("kota", false), ("pesanan", false), ("v_alamat", true)]);
        let alamat = &erd.tables[0];
        assert!(alamat.columns[0].pk && !alamat.columns[0].nullable);
        assert!(alamat.columns[1].nullable);
        assert_eq!(erd.tables[3].columns.len(), 2);

        assert_eq!(erd.relations.len(), 2);
        let to_kota = erd.relations.iter().find(|r| r.ref_table == "kota").unwrap();
        assert_eq!(to_kota.columns, vec!["kota_id"]);
        assert_eq!(to_kota.ref_columns, vec!["id"], "kolom induk tersirat = PK induk");
        assert_eq!(to_kota.on_delete, "CASCADE");
        let to_pesanan = erd.relations.iter().find(|r| r.ref_table == "pesanan").unwrap();
        assert_eq!(to_pesanan.columns, vec!["p_no", "p_cabang"]);
        assert_eq!(to_pesanan.ref_columns, vec!["no", "cabang"]);
        assert!(to_pesanan.ref_schema.is_empty());
    }

    #[test]
    fn it_pg_erd() {
        let Ok(addr) = std::env::var("ADS_PG") else { return };
        let (host, port) = addr.split_once(':').expect("ADS_PG harus host:port");
        let cfg = ConnConfig {
            engine: "postgres".into(),
            host: host.into(),
            port: port.parse().unwrap(),
            user: "postgres".into(),
            pass: std::env::var("ADS_PW").unwrap_or_else(|_| "testpw".into()),
            default_db: std::env::var("ADS_PG_DB").unwrap_or_else(|_| "appdb".into()),
            ..Default::default()
        };
        let mut client = pg::connect(&cfg).expect("konek PostgreSQL");
        client
            .batch_execute(
                "DROP SCHEMA IF EXISTS erd_it CASCADE;
                 CREATE SCHEMA erd_it;
                 CREATE TABLE erd_it.induk (a INT, b INT, nama TEXT, PRIMARY KEY (a, b));
                 CREATE TABLE erd_it.anak (id SERIAL PRIMARY KEY, ia INT, ib INT,
                     CONSTRAINT fk_anak_induk FOREIGN KEY (ia, ib) REFERENCES erd_it.induk (a, b) ON DELETE SET NULL);
                 CREATE TABLE erd_it.log (id INT, waktu DATE NOT NULL) PARTITION BY RANGE (waktu);
                 CREATE TABLE erd_it.log_2026 PARTITION OF erd_it.log FOR VALUES FROM ('2026-01-01') TO ('2027-01-01');
                 CREATE VIEW erd_it.v_anak AS SELECT id FROM erd_it.anak;",
            )
            .expect("seed erd_it");
        let erd = load(&cfg, "erd_it").unwrap();
        let _ = client.batch_execute("DROP SCHEMA IF EXISTS erd_it CASCADE");
        let names: Vec<_> = erd.tables.iter().map(|t| (t.name.as_str(), t.is_view)).collect();
        assert_eq!(names, vec![("anak", false), ("induk", false), ("log", false), ("v_anak", true)], "partisi tidak ikut");
        let induk = erd.tables.iter().find(|t| t.name == "induk").unwrap();
        assert_eq!(induk.columns.iter().filter(|c| c.pk).count(), 2);
        assert_eq!(erd.relations.len(), 1);
        let r = &erd.relations[0];
        assert_eq!(r.name, "fk_anak_induk");
        assert_eq!(r.columns, vec!["ia", "ib"]);
        assert_eq!(r.ref_columns, vec!["a", "b"]);
        assert_eq!(r.on_delete, "SET NULL");
        assert!(r.ref_schema.is_empty());
    }

    #[test]
    fn export_svg_validates_and_refuses_overwrite() {
        let dir = std::env::temp_dir().join("ads_erd_test");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join(format!("erd_{}.svg", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let p = path.to_string_lossy().into_owned();
        let req = |svg: &str, path: &str, overwrite| ExportSvgReq { path: path.into(), svg: svg.into(), overwrite };

        assert!(export_svg(&req("<svg/>", &p.replace(".svg", ".png"), false)).is_err());
        assert!(export_svg(&req("<html>", &p, false)).is_err());
        let r = export_svg(&req("<svg xmlns=\"http://www.w3.org/2000/svg\"/>", &p, false)).unwrap();
        assert!(r.bytes > 0);
        assert!(export_svg(&req("<svg/>", &p, false)).unwrap_err().contains("sudah ada"));
        export_svg(&req("<svg/>", &p, true)).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "<svg/>");
        let _ = std::fs::remove_file(&path);
    }
}
