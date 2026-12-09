//! Cari di Database: pencarian cepat melintasi skema (tabel, kolom, view, routine)
//! serta isi data seluruh tabel dalam satu database (hanya baca).

use crate::db::{self, fq, lit, q, row_strings};
use crate::driver::Engine;
use crate::{store, transfer};
use mysql::prelude::*;
use mysql::Row;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::atomic::Ordering;
use std::time::Instant;

fn default_scope() -> String {
    "both".into()
}
fn default_max_per_table() -> usize {
    20
}
fn default_max_total() -> usize {
    200
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct FindReq {
    pub conn_id: String,
    pub db_name: String,
    pub query: String,
    #[serde(default = "default_scope")]
    pub scope: String,
    #[serde(default)]
    pub tables: Vec<String>,
    #[serde(default)]
    pub case_sensitive: bool,
    #[serde(default)]
    pub exact: bool,
    #[serde(default = "default_max_per_table")]
    pub max_per_table: usize,
    #[serde(default = "default_max_total")]
    pub max_total: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct SchemaHit {
    pub kind: String,
    pub table: String,
    pub name: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct DataHit {
    pub table: String,
    pub matched_cols: Vec<String>,
    pub preview: String,
    pub row_key: String,
    pub filter_col: String,
    pub filter_val: String,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct FindReport {
    pub query: String,
    pub db_name: String,
    pub scope: String,
    pub duration_ms: u128,
    pub cancelled: bool,
    pub tables_scanned: usize,
    pub total_tables: usize,
    pub schema_hits: Vec<SchemaHit>,
    pub data_hits: Vec<DataHit>,
    pub truncated: bool,
}

pub fn is_searchable_col(c: &db::ColInfo) -> bool {
    c.class != "bin"
        && !matches!(
            c.data_type.as_str(),
            "geometry" | "point" | "linestring" | "polygon" | "multipoint" | "multilinestring" | "multipolygon" | "geometrycollection"
        )
}

pub fn build_col_predicate(col_name: &str, query: &str, case_sensitive: bool, exact: bool) -> String {
    let qc = q(col_name);
    let ql = lit(query);
    match (case_sensitive, exact) {
        (true, true) => format!("BINARY CAST({qc} AS CHAR) = {ql}"),
        (false, true) => format!("LOWER(CAST({qc} AS CHAR)) = LOWER({ql})"),
        (true, false) => format!("INSTR(BINARY CAST({qc} AS CHAR), {ql}) > 0"),
        (false, false) => format!("INSTR(LOWER(CAST({qc} AS CHAR)), LOWER({ql})) > 0"),
    }
}

fn text_matches(hay: &str, needle: &str, case_sensitive: bool, exact: bool) -> bool {
    if case_sensitive {
        if exact {
            hay == needle
        } else {
            hay.contains(needle)
        }
    } else {
        let h = hay.to_lowercase();
        let n = needle.to_lowercase();
        if exact {
            h == n
        } else {
            h.contains(&n)
        }
    }
}

/// Susun satu hasil data dari nilai baris (kolom pertama = kunci tampilan, sisanya untuk pratinjau).
fn make_data_hit(table: &str, cols: &[&str], vals: &[Option<String>], needle: &str, case_sensitive: bool, exact: bool) -> DataHit {
    let mut matched_cols = Vec::new();
    let mut preview_parts = Vec::new();
    let mut filter_col = String::new();
    let mut filter_val = String::new();
    for (ci, col) in cols.iter().enumerate() {
        if let Some(Some(v)) = vals.get(ci) {
            if text_matches(v, needle, case_sensitive, exact) {
                matched_cols.push((*col).to_string());
                if filter_col.is_empty() {
                    filter_col = (*col).to_string();
                    filter_val = v.chars().take(200).collect();
                }
            }
            if preview_parts.len() < 4 {
                let one: String = v.replace(['\n', '\r', '\t'], " ").chars().take(60).collect();
                preview_parts.push(format!("{col}={one}"));
            }
        }
    }
    if matched_cols.is_empty() && !cols.is_empty() {
        filter_col = cols[0].to_string();
        filter_val = vals.first().and_then(|v| v.clone()).unwrap_or_default();
    }
    let row_key = vals.first().and_then(|v| v.clone()).unwrap_or_default();
    DataHit { table: table.to_string(), matched_cols, preview: preview_parts.join(" · "), row_key, filter_col, filter_val }
}

/// Predikat pencarian PostgreSQL untuk satu kolom (nilai di-cast ke teks).
pub fn build_col_predicate_pg(col_name: &str, query: &str, case_sensitive: bool, exact: bool) -> String {
    let qc = Engine::Postgres.quote_ident(col_name);
    let ql = Engine::Postgres.quote_lit(query);
    match (case_sensitive, exact) {
        (true, true) => format!("{qc}::text = {ql}"),
        (false, true) => format!("lower({qc}::text) = lower({ql})"),
        (true, false) => format!("strpos({qc}::text, {ql}) > 0"),
        (false, false) => format!("strpos(lower({qc}::text), lower({ql})) > 0"),
    }
}

fn pg_select_expr(col_name: &str) -> String {
    let qc = Engine::Postgres.quote_ident(col_name);
    format!("CASE WHEN length({qc}::text) > 300 THEN left({qc}::text, 300) || '…' ELSE {qc}::text END")
}

fn search_pg(
    req: &FindReq,
    sc: &store::ConnConfig,
    needle: &str,
    scope: &str,
    progress: &dyn Fn(transfer::Progress),
) -> Result<FindReport, String> {
    use crate::driver::pg;
    let max_per_table = req.max_per_table.clamp(1, 200);
    let max_total = req.max_total.clamp(1, 2000);
    let t0 = Instant::now();
    let schema = req.db_name.as_str();
    let mut client = pg::connect(sc)?;
    let mut rep = FindReport { query: needle.to_string(), db_name: req.db_name.clone(), scope: scope.to_string(), ..Default::default() };

    if scope == "both" || scope == "schema" {
        for t in pg::tables(&mut client, schema)? {
            let comment = t.row_format;
            if text_matches(&t.name, needle, req.case_sensitive, req.exact)
                || (!req.exact && !comment.is_empty() && text_matches(&comment, needle, req.case_sensitive, false))
            {
                let kind = if t.table_type == "BASE TABLE" { "TABLE" } else { "VIEW" };
                let detail = if comment.is_empty() { t.engine } else { comment };
                rep.schema_hits.push(SchemaHit { kind: kind.into(), table: t.name.clone(), name: t.name, detail });
            }
        }
        let cols = client
            .query(
                "SELECT c.relname::text, a.attname::text, format_type(a.atttypid, a.atttypmod), \
                 COALESCE(col_description(c.oid, a.attnum), '') \
                 FROM pg_attribute a JOIN pg_class c ON c.oid = a.attrelid JOIN pg_namespace n ON n.oid = c.relnamespace \
                 WHERE n.nspname = $1 AND c.relkind IN ('r', 'p', 'v', 'm') AND a.attnum > 0 AND NOT a.attisdropped \
                 ORDER BY c.relname, a.attnum",
                &[&schema],
            )
            .map_err(pg::pg_err)?;
        for r in cols {
            if rep.schema_hits.len() >= max_total {
                rep.truncated = true;
                break;
            }
            let (tname, cname, ctype, comment): (String, String, String, String) = (r.get(0), r.get(1), r.get(2), r.get(3));
            if text_matches(&cname, needle, req.case_sensitive, req.exact)
                || (!req.exact && !comment.is_empty() && text_matches(&comment, needle, req.case_sensitive, false))
            {
                let detail = if comment.is_empty() { ctype } else { format!("{ctype} · {comment}") };
                rep.schema_hits.push(SchemaHit { kind: "COLUMN".into(), table: tname, name: cname, detail });
            }
        }
        let routines = client
            .query(
                "SELECT CASE p.prokind WHEN 'p' THEN 'PROCEDURE' ELSE 'FUNCTION' END, p.proname::text, \
                 COALESCE(pg_get_function_result(p.oid), '') \
                 FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
                 WHERE n.nspname = $1 AND p.prokind IN ('f', 'p') ORDER BY p.proname",
                &[&schema],
            )
            .map_err(pg::pg_err)?;
        for r in routines {
            if rep.schema_hits.len() >= max_total {
                rep.truncated = true;
                break;
            }
            let (kind, name, detail): (String, String, String) = (r.get(0), r.get(1), r.get(2));
            if text_matches(&name, needle, req.case_sensitive, req.exact) {
                rep.schema_hits.push(SchemaHit { kind, table: String::new(), name, detail });
            }
        }
    }

    if scope == "both" || scope == "data" {
        let want: HashSet<&str> = req.tables.iter().map(String::as_str).collect();
        let tables: Vec<String> = pg::tables(&mut client, schema)?
            .into_iter()
            .filter(|t| t.table_type == "BASE TABLE" && (want.is_empty() || want.contains(t.name.as_str())))
            .map(|t| t.name)
            .collect();
        rep.total_tables = tables.len();
        transfer::CANCEL.store(false, Ordering::SeqCst);
        client.batch_execute("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY").map_err(pg::pg_err)?;
        for (i, tname) in tables.iter().enumerate() {
            if transfer::CANCEL.load(Ordering::SeqCst) {
                rep.cancelled = true;
                break;
            }
            if rep.data_hits.len() >= max_total {
                rep.truncated = true;
                break;
            }
            progress(transfer::Progress {
                job: "find".into(),
                stage: "find".into(),
                done: (i + 1) as u64,
                total: tables.len() as u64,
                message: format!("Memindai {}/{}: {}…", i + 1, tables.len(), tname),
            });
            rep.tables_scanned += 1;
            let Ok(cols) = pg::columns(&mut client, schema, tname) else { continue };
            let searchable: Vec<&db::ColInfo> = cols.iter().filter(|c| is_searchable_col(c)).collect();
            if searchable.is_empty() {
                continue;
            }
            let preds: Vec<String> =
                searchable.iter().map(|c| build_col_predicate_pg(&c.name, needle, req.case_sensitive, req.exact)).collect();
            let select = searchable.iter().map(|c| pg_select_expr(&c.name)).collect::<Vec<_>>().join(", ");
            let remain = (max_total - rep.data_hits.len()).min(max_per_table);
            let sql = format!("SELECT {select} FROM {} WHERE ({}) LIMIT {remain}", Engine::Postgres.fq(schema, tname), preds.join(" OR "));
            // SAVEPOINT: satu tabel yang gagal (mis. izin) tidak membatalkan transaksi untuk tabel lain.
            let _ = client.batch_execute("SAVEPOINT find_tbl");
            match client.query(sql.as_str(), &[]) {
                Ok(rows) => {
                    let _ = client.batch_execute("RELEASE SAVEPOINT find_tbl");
                    let names: Vec<&str> = searchable.iter().map(|c| c.name.as_str()).collect();
                    for r in rows {
                        let vals: Vec<Option<String>> = (0..names.len()).map(|ci| r.get::<_, Option<String>>(ci)).collect();
                        rep.data_hits.push(make_data_hit(tname, &names, &vals, needle, req.case_sensitive, req.exact));
                    }
                }
                Err(_) => {
                    let _ = client.batch_execute("ROLLBACK TO SAVEPOINT find_tbl");
                }
            }
        }
        let _ = client.batch_execute("ROLLBACK");
    }
    rep.duration_ms = t0.elapsed().as_millis();
    Ok(rep)
}

pub fn search(req: &FindReq, progress: &dyn Fn(transfer::Progress)) -> Result<FindReport, String> {
    let needle = req.query.trim();
    if needle.is_empty() {
        return Err("Kata kunci pencarian wajib diisi.".into());
    }
    let scope = match req.scope.as_str() {
        "schema" | "data" | "both" => req.scope.as_str(),
        _ => "both",
    };
    let max_per_table = req.max_per_table.clamp(1, 200);
    let max_total = req.max_total.clamp(1, 2000);
    let t0 = Instant::now();
    transfer::CANCEL.store(false, Ordering::SeqCst);

    let sc = store::get(&req.conn_id)?;
    if sc.engine_kind() == Engine::Postgres {
        return search_pg(req, &sc, needle, scope, progress);
    }
    crate::driver::require_mysql_family(&sc, "Cari di Database")?;
    let mut conn = db::connect(&sc, Some(&req.db_name))?;
    db::register_running(&sc, conn.connection_id());
    let conn_id_num = conn.connection_id();
    let _guard = scopeguard::Guard::new(conn_id_num);

    let mut rep = FindReport { query: needle.to_string(), db_name: req.db_name.clone(), scope: scope.to_string(), ..Default::default() };

    if scope == "both" || scope == "schema" {
        let tbl_rows: Vec<Row> = conn
            .exec(
                "SELECT TABLE_NAME, TABLE_TYPE, IFNULL(ENGINE,''), IFNULL(TABLE_COMMENT,'') \
                 FROM information_schema.TABLES WHERE TABLE_SCHEMA = ? ORDER BY TABLE_NAME",
                (&req.db_name,),
            )
            .map_err(db::err)?;
        for r in tbl_rows {
            let s = row_strings(&r);
            let name = s[0].clone().unwrap_or_default();
            let ttype = s[1].clone().unwrap_or_default();
            let kind = if ttype == "BASE TABLE" { "TABLE" } else { "VIEW" };
            let comment = s[3].clone().unwrap_or_default();
            if text_matches(&name, needle, req.case_sensitive, req.exact)
                || (!req.exact && !comment.is_empty() && text_matches(&comment, needle, req.case_sensitive, false))
            {
                rep.schema_hits.push(SchemaHit {
                    kind: kind.into(),
                    table: name.clone(),
                    name,
                    detail: if comment.is_empty() { s[2].clone().unwrap_or_default() } else { comment },
                });
            }
        }

        let col_rows: Vec<Row> = conn
            .exec(
                "SELECT TABLE_NAME, COLUMN_NAME, COLUMN_TYPE, IFNULL(COLUMN_COMMENT,'') \
                 FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = ? ORDER BY TABLE_NAME, ORDINAL_POSITION",
                (&req.db_name,),
            )
            .map_err(db::err)?;
        for r in col_rows {
            if rep.schema_hits.len() >= max_total {
                rep.truncated = true;
                break;
            }
            let s = row_strings(&r);
            let tname = s[0].clone().unwrap_or_default();
            let cname = s[1].clone().unwrap_or_default();
            let ctype = s[2].clone().unwrap_or_default();
            let comment = s[3].clone().unwrap_or_default();
            if text_matches(&cname, needle, req.case_sensitive, req.exact)
                || (!req.exact && !comment.is_empty() && text_matches(&comment, needle, req.case_sensitive, false))
            {
                rep.schema_hits.push(SchemaHit {
                    kind: "COLUMN".into(),
                    table: tname,
                    name: cname,
                    detail: if comment.is_empty() { ctype } else { format!("{ctype} · {comment}") },
                });
            }
        }

        let rt_rows: Vec<Row> = conn
            .exec(
                "SELECT ROUTINE_TYPE, ROUTINE_NAME, IFNULL(DTD_IDENTIFIER,'') \
                 FROM information_schema.ROUTINES WHERE ROUTINE_SCHEMA = ? ORDER BY ROUTINE_NAME",
                (&req.db_name,),
            )
            .map_err(db::err)?;
        for r in rt_rows {
            if rep.schema_hits.len() >= max_total {
                rep.truncated = true;
                break;
            }
            let s = row_strings(&r);
            let kind = s[0].clone().unwrap_or_else(|| "PROCEDURE".into());
            let name = s[1].clone().unwrap_or_default();
            if text_matches(&name, needle, req.case_sensitive, req.exact) {
                rep.schema_hits.push(SchemaHit { kind, table: String::new(), name, detail: s[2].clone().unwrap_or_default() });
            }
        }
    }

    if scope == "both" || scope == "data" {
        let want: HashSet<&str> = req.tables.iter().map(String::as_str).collect();
        let tables: Vec<String> = db::tables(&mut conn, &req.db_name)?
            .into_iter()
            .filter(|t| t.table_type == "BASE TABLE" && (want.is_empty() || want.contains(t.name.as_str())))
            .map(|t| t.name)
            .collect();
        rep.total_tables = tables.len();
        let _ = conn.query_drop("SET SESSION TRANSACTION ISOLATION LEVEL REPEATABLE READ");
        let _ = conn.query_drop("START TRANSACTION READ ONLY");

        for (i, tname) in tables.iter().enumerate() {
            if transfer::CANCEL.load(Ordering::SeqCst) {
                rep.cancelled = true;
                break;
            }
            if rep.data_hits.len() >= max_total {
                rep.truncated = true;
                break;
            }
            progress(transfer::Progress {
                job: "find".into(),
                stage: "find".into(),
                done: (i + 1) as u64,
                total: tables.len() as u64,
                message: format!("Memindai {}/{}: {}…", i + 1, tables.len(), tname),
            });
            rep.tables_scanned += 1;

            let Ok(cols) = db::columns(&mut conn, &req.db_name, tname) else { continue };
            let searchable: Vec<&db::ColInfo> = cols.iter().filter(|c| is_searchable_col(c)).collect();
            if searchable.is_empty() {
                continue;
            }
            let preds: Vec<String> =
                searchable.iter().map(|c| build_col_predicate(&c.name, needle, req.case_sensitive, req.exact)).collect();
            let select = searchable
                .iter()
                .map(|c| format!("IF(LENGTH({0}) > 300, CONCAT(LEFT({0}, 300), '…'), {0})", q(&c.name)))
                .collect::<Vec<_>>()
                .join(", ");
            let remain = (max_total - rep.data_hits.len()).min(max_per_table);
            let sql = format!("SELECT {select} FROM {} WHERE ({}) LIMIT {remain}", fq(&req.db_name, tname), preds.join(" OR "));
            let Ok(rows) = conn.query::<Row, _>(sql) else { continue };
            for r in rows {
                let vals = row_strings(&r);
                let names: Vec<&str> = searchable.iter().map(|c| c.name.as_str()).collect();
                rep.data_hits.push(make_data_hit(tname, &names, &vals, needle, req.case_sensitive, req.exact));
            }
        }
        let _ = conn.query_drop("ROLLBACK");
    }

    rep.duration_ms = t0.elapsed().as_millis();
    Ok(rep)
}

mod scopeguard {
    pub struct Guard(u32);
    impl Guard {
        pub fn new(id: u32) -> Self {
            Self(id)
        }
    }
    impl Drop for Guard {
        fn drop(&mut self) {
            crate::db::unregister_running(self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn predicate_builder_variants() {
        assert_eq!(build_col_predicate("nama", "O'Bri", false, false), "INSTR(LOWER(CAST(`nama` AS CHAR)), LOWER('O''Bri')) > 0");
        assert_eq!(build_col_predicate("kode", "KRY", true, true), "BINARY CAST(`kode` AS CHAR) = 'KRY'");
        assert_eq!(build_col_predicate("kode", "KRY", false, true), "LOWER(CAST(`kode` AS CHAR)) = LOWER('KRY')");
        assert_eq!(build_col_predicate("ket", "Abc", true, false), "INSTR(BINARY CAST(`ket` AS CHAR), 'Abc') > 0");
    }

    #[test]
    fn postgres_predicate_builder_variants() {
        assert_eq!(build_col_predicate_pg("nama", "O'Bri", false, false), "strpos(lower(\"nama\"::text), lower('O''Bri')) > 0");
        assert_eq!(build_col_predicate_pg("kode", "KRY", true, true), "\"kode\"::text = 'KRY'");
        assert_eq!(build_col_predicate_pg("kode", "KRY", false, true), "lower(\"kode\"::text) = lower('KRY')");
        assert_eq!(build_col_predicate_pg("a\"b", "x", true, false), "strpos(\"a\"\"b\"::text, 'x') > 0");
        assert!(pg_select_expr("ket").contains("left(\"ket\"::text, 300)"));
    }

    #[test]
    fn data_hit_picks_matched_column_and_preview() {
        let vals = vec![Some("1".to_string()), Some("Budi Santoso".to_string()), None];
        let h = make_data_hit("emp", &["id", "nama", "ket"], &vals, "santo", false, false);
        assert_eq!(h.matched_cols, vec!["nama"]);
        assert_eq!((h.filter_col.as_str(), h.filter_val.as_str()), ("nama", "Budi Santoso"));
        assert_eq!(h.row_key, "1");
        assert_eq!(h.preview, "id=1 · nama=Budi Santoso");
        let none = make_data_hit("emp", &["id", "nama"], &vals, "zzz", false, false);
        assert!(none.matched_cols.is_empty());
        assert_eq!(none.filter_col, "id");
    }

    #[test]
    fn searchable_column_filter() {
        let mk = |dt: &str| db::ColInfo {
            name: "c".into(),
            col_type: dt.into(),
            data_type: dt.into(),
            nullable: true,
            key: String::new(),
            default: None,
            extra: String::new(),
            max_len: None,
            class: db::classify(dt).into(),
        };
        assert!(is_searchable_col(&mk("varchar")));
        assert!(is_searchable_col(&mk("int")));
        assert!(is_searchable_col(&mk("decimal")));
        assert!(is_searchable_col(&mk("date")));
        assert!(is_searchable_col(&mk("json")));
        assert!(!is_searchable_col(&mk("blob")));
        assert!(!is_searchable_col(&mk("varbinary")));
        assert!(!is_searchable_col(&mk("geometry")));
    }
}
