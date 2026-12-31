//! Driver SQLite menggunakan `rusqlite` (bundled).

use crate::db::{self, ColInfo, ServerInfo, TableInfo};
use crate::designer::{build_data_clauses_for, DataPage, TableDataReq};
use crate::driver::Engine;
use crate::grid::{ColMeta, EditCol, EditInfo, GridResult, GridSpec};
use crate::objects::ObjectInfo;
use crate::query::{self, RunResult, RunSpec, StmtResult};
use crate::serverinfo::{DbStat, ServerDetail};
use crate::store::ConnConfig;
use crate::tabular::{self, ExportTableReq, ImportRunReq, TabularExportResult, TabularImportResult};
use crate::transfer::{self, Issue};
use rusqlite::types::{Value as SqliteValue, ValueRef};
use rusqlite::{params_from_iter, Connection, OpenFlags};
use serde_json::{json, Value as JsonValue};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::Instant;

pub(crate) fn sq_err(e: rusqlite::Error) -> String {
    e.to_string()
}

pub fn connect(c: &ConnConfig) -> Result<Connection, String> {
    let path = c.host.trim();
    if path.is_empty() {
        return Err("Path file SQLite belum diisi.".into());
    }
    if !Path::new(path).is_file() {
        return Err(format!("File SQLite tidak ditemukan: {path}"));
    }
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)
        .map_err(|e| format!("Gagal membuka file SQLite '{path}': {e}"))?;
    let _ = conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 5000;");
    Ok(conn)
}

pub fn parse_sqlite_version(v: &str) -> (u32, u32, u32) {
    let nums: Vec<u32> = v.split(|c: char| !c.is_ascii_digit()).filter(|p| !p.is_empty()).take(3).filter_map(|p| p.parse().ok()).collect();
    (*nums.first().unwrap_or(&0), *nums.get(1).unwrap_or(&0), *nums.get(2).unwrap_or(&0))
}

pub fn server_info(conn: &Connection) -> Result<ServerInfo, String> {
    let ver: String = conn.query_row("SELECT sqlite_version()", [], |r| r.get(0)).map_err(sq_err)?;
    let (major, minor, patch) = parse_sqlite_version(&ver);
    let path = conn.path().unwrap_or_default().to_string();
    Ok(ServerInfo {
        engine: "sqlite".into(),
        version: ver,
        comment: path,
        is_mariadb: false,
        major,
        minor,
        patch,
        sql_mode: String::new(),
        current_user: "local".into(),
        charset: "UTF-8".into(),
        collation: "BINARY".into(),
    })
}

pub fn databases(conn: &Connection) -> Result<Vec<String>, String> {
    let mut stmt = conn.prepare("PRAGMA database_list").map_err(sq_err)?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(1)).map_err(sq_err)?.collect::<Result<Vec<_>, _>>().map_err(sq_err)?;
    Ok(rows.into_iter().filter(|n| n != "temp").collect())
}

pub fn test_connection(c: &ConnConfig) -> Result<JsonValue, String> {
    let t0 = Instant::now();
    let conn = connect(c)?;
    let latency = t0.elapsed().as_millis();
    let info = server_info(&conn)?;
    let dbs = databases(&conn)?;
    Ok(json!({
        "info": info,
        "lifecycle": JsonValue::Null,
        "capabilities": Engine::Sqlite.capabilities(),
        "databases": dbs,
        "grants": Vec::<String>::new(),
        "latency_ms": latency,
        "tls_mode": "off",
        "tls_version": "",
        "tls_cipher": "",
    }))
}

fn db_prefix(db_name: &str) -> String {
    let d = db_name.trim();
    if d.is_empty() {
        Engine::Sqlite.quote_ident("main")
    } else {
        Engine::Sqlite.quote_ident(d)
    }
}

pub fn tables(conn: &Connection, db_name: &str) -> Result<Vec<TableInfo>, String> {
    let schema = db_prefix(db_name);
    let sql = format!(
        "SELECT name, CASE WHEN type = 'view' THEN 'VIEW' ELSE 'BASE TABLE' END \
         FROM {schema}.sqlite_master WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%' ORDER BY name"
    );
    let mut stmt = conn.prepare(&sql).map_err(sq_err)?;
    let list = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map_err(sq_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(sq_err)?;

    let mut out = Vec::with_capacity(list.len());
    for (name, table_type) in list {
        let rows_estimate = if table_type == "BASE TABLE" {
            let cnt_sql = format!("SELECT COUNT(*) FROM {}", Engine::Sqlite.fq(db_name, &name));
            conn.query_row(&cnt_sql, [], |r| r.get::<_, i64>(0)).map(|n| n.max(0) as u64).unwrap_or(0)
        } else {
            0
        };
        out.push(TableInfo {
            name,
            table_type,
            engine: "SQLite".into(),
            rows_estimate,
            size_bytes: 0,
            collation: String::new(),
            row_format: String::new(),
        });
    }
    Ok(out)
}

pub fn columns(conn: &Connection, db_name: &str, table: &str) -> Result<Vec<ColInfo>, String> {
    let schema = db_prefix(db_name);
    let qtable = Engine::Sqlite.quote_ident(table);
    let create_sql: Option<String> =
        conn.query_row(&format!("SELECT sql FROM {schema}.sqlite_master WHERE name = ?1"), [table], |r| r.get(0)).ok().flatten();
    let has_autoinc = create_sql.as_deref().map(|s| s.to_ascii_uppercase().contains("AUTOINCREMENT")).unwrap_or(false);

    let sql = format!("PRAGMA {schema}.table_xinfo({qtable})");
    let mut stmt = conn.prepare(&sql).map_err(sq_err)?;
    struct RawCol {
        name: String,
        col_type: String,
        notnull: bool,
        dflt: Option<String>,
        pk: i64,
        hidden: i64,
    }
    let raw = stmt
        .query_map([], |r| {
            Ok(RawCol {
                name: r.get(1)?,
                col_type: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                notnull: r.get::<_, i64>(3)? != 0,
                dflt: r.get(4)?,
                pk: r.get(5)?,
                hidden: r.get(6)?,
            })
        })
        .map_err(sq_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(sq_err)?;

    let visible: Vec<RawCol> = raw.into_iter().filter(|c| c.hidden != 1).collect();
    if visible.is_empty() {
        return Err(format!("Tabel {db_name}.{table} tidak ditemukan atau tidak punya kolom."));
    }
    let pk_count = visible.iter().filter(|c| c.pk > 0).count();
    Ok(visible
        .into_iter()
        .map(|c| {
            let is_int_pk = pk_count == 1 && c.pk > 0 && c.col_type.trim().eq_ignore_ascii_case("INTEGER");
            let mut extra = Vec::new();
            if is_int_pk || (c.pk > 0 && has_autoinc) {
                extra.push("auto_increment");
            }
            if c.hidden == 2 || c.hidden == 3 {
                extra.push("GENERATED");
            }
            let data_type = c.col_type.split('(').next().unwrap_or(&c.col_type).trim().to_lowercase();
            let class = db::classify(&c.col_type).to_string();
            // INTEGER PRIMARY KEY di SQLite tidak wajib diisi (otomatis di-assign rowid), bahkan jika tidak ada AUTOINCREMENT.
            let nullable = !c.notnull && c.pk == 0;
            ColInfo {
                name: c.name,
                col_type: if c.col_type.is_empty() { "BLOB".into() } else { c.col_type },
                data_type,
                nullable,
                key: if c.pk > 0 { "PRI".into() } else { String::new() },
                default: c.dflt,
                extra: extra.join(" "),
                max_len: None,
                class,
            }
        })
        .collect())
}

pub fn primary_key(conn: &Connection, db_name: &str, table: &str) -> Result<Vec<String>, String> {
    let schema = db_prefix(db_name);
    let qtable = Engine::Sqlite.quote_ident(table);
    let mut stmt = conn.prepare(&format!("PRAGMA {schema}.table_info({qtable})")).map_err(sq_err)?;
    let mut pks = stmt
        .query_map([], |r| Ok((r.get::<_, String>(1)?, r.get::<_, i64>(5)?)))
        .map_err(sq_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(sq_err)?
        .into_iter()
        .filter(|(_, pk)| *pk > 0)
        .collect::<Vec<_>>();
    pks.sort_by_key(|(_, pk)| *pk);
    Ok(pks.into_iter().map(|(n, _)| n).collect())
}

pub fn table_key(conn: &Connection, db_name: &str, table: &str) -> Result<Vec<String>, String> {
    let pk = primary_key(conn, db_name, table)?;
    if !pk.is_empty() {
        return Ok(pk);
    }
    let cols = columns(conn, db_name, table)?;
    let schema = db_prefix(db_name);
    let qtable = Engine::Sqlite.quote_ident(table);
    let mut stmt = conn.prepare(&format!("PRAGMA {schema}.index_list({qtable})")).map_err(sq_err)?;
    let idx_names: Vec<String> = stmt
        .query_map([], |r| Ok((r.get::<_, String>(1)?, r.get::<_, i64>(2)?)))
        .map_err(sq_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(sq_err)?
        .into_iter()
        .filter(|(_, uniq)| *uniq != 0)
        .map(|(n, _)| n)
        .collect();
    for idx in idx_names {
        let mut is = conn.prepare(&format!("PRAGMA {schema}.index_info({})", Engine::Sqlite.quote_ident(&idx))).map_err(sq_err)?;
        let ucols: Vec<Option<String>> =
            is.query_map([], |r| r.get::<_, Option<String>>(2)).map_err(sq_err)?.collect::<Result<Vec<_>, _>>().map_err(sq_err)?;
        let ucols: Vec<String> = ucols.into_iter().flatten().collect();
        if !ucols.is_empty() && ucols.iter().all(|uc| cols.iter().any(|c| c.name == *uc && !c.nullable)) {
            return Ok(ucols);
        }
    }
    Err(tr!(
        "Tabel {table} tidak punya PRIMARY KEY / UNIQUE NOT NULL — baris tidak bisa diidentifikasi dengan aman.",
        "Table {table} has no PRIMARY KEY / UNIQUE NOT NULL — rows cannot be identified safely."
    ))
}

pub fn show_create(conn: &Connection, db_name: &str, table: &str) -> Result<String, String> {
    let schema = db_prefix(db_name);
    let sql: Option<String> =
        conn.query_row(&format!("SELECT sql FROM {schema}.sqlite_master WHERE name = ?1"), [table], |r| r.get(0)).map_err(sq_err)?;
    let mut out = sql.unwrap_or_default();
    let mut idx_stmt = conn
        .prepare(&format!(
            "SELECT sql FROM {schema}.sqlite_master WHERE type = 'index' AND tbl_name = ?1 AND sql IS NOT NULL ORDER BY name"
        ))
        .map_err(sq_err)?;
    let idxs = idx_stmt.query_map([table], |r| r.get::<_, String>(0)).map_err(sq_err)?.collect::<Result<Vec<_>, _>>().map_err(sq_err)?;
    if !out.is_empty() {
        out.push(';');
    }
    for ix in idxs {
        out.push_str(&format!("\n{ix};"));
    }
    Ok(out)
}

pub fn objects_list(conn: &Connection, db_name: &str) -> Result<Vec<ObjectInfo>, String> {
    let schema = db_prefix(db_name);
    let mut stmt = conn.prepare(&format!("SELECT name FROM {schema}.sqlite_master WHERE type = 'view' ORDER BY name")).map_err(sq_err)?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(0)).map_err(sq_err)?.collect::<Result<Vec<_>, _>>().map_err(sq_err)?;
    Ok(rows
        .into_iter()
        .map(|name| ObjectInfo {
            name,
            kind: "VIEW".into(),
            detail: "SQLite View".into(),
            definer: String::new(),
            modified: String::new(),
            comment: String::new(),
        })
        .collect())
}

pub fn object_ddl(conn: &Connection, db_name: &str, kind: &str, name: &str) -> Result<String, String> {
    if !kind.eq_ignore_ascii_case("VIEW") {
        return Err("Hanya VIEW yang didukung pada koneksi SQLite.".into());
    }
    let schema = db_prefix(db_name);
    let sql: Option<String> = conn
        .query_row(&format!("SELECT sql FROM {schema}.sqlite_master WHERE type = 'view' AND name = ?1"), [name], |r| r.get(0))
        .map_err(sq_err)?;
    sql.ok_or_else(|| format!("View '{name}' tidak ditemukan."))
}

pub(crate) fn count_rows(conn: &Connection, db_name: &str, table: &str) -> Result<u64, String> {
    let sql = format!("SELECT COUNT(*) FROM {}", Engine::Sqlite.fq(db_name, table));
    let n: i64 = conn.query_row(&sql, [], |r| r.get(0)).map_err(sq_err)?;
    Ok(n.max(0) as u64)
}

pub(crate) fn table_kind(conn: &Connection, db_name: &str, table: &str) -> Result<String, String> {
    let schema = db_prefix(db_name);
    let t: Option<String> = conn.query_row(&format!("SELECT type FROM {schema}.sqlite_master WHERE name = ?1"), [table], |r| r.get(0)).ok();
    Ok(if t.as_deref() == Some("view") { "VIEW" } else { "SQLite" }.into())
}

pub(crate) fn single_unique(conn: &Connection, db_name: &str, table: &str, col: &str) -> Result<bool, String> {
    if primary_key(conn, db_name, table)? == [col.to_string()] {
        return Ok(true);
    }
    let schema = db_prefix(db_name);
    let qtable = Engine::Sqlite.quote_ident(table);
    let mut stmt = conn.prepare(&format!("PRAGMA {schema}.index_list({qtable})")).map_err(sq_err)?;
    let idx_names: Vec<String> = stmt
        .query_map([], |r| Ok((r.get::<_, String>(1)?, r.get::<_, i64>(2)?)))
        .map_err(sq_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(sq_err)?
        .into_iter()
        .filter(|(_, uniq)| *uniq != 0)
        .map(|(n, _)| n)
        .collect();
    for idx in idx_names {
        let mut is = conn.prepare(&format!("PRAGMA {schema}.index_info({})", Engine::Sqlite.quote_ident(&idx))).map_err(sq_err)?;
        let ucols: Vec<Option<String>> =
            is.query_map([], |r| r.get::<_, Option<String>>(2)).map_err(sq_err)?.collect::<Result<Vec<_>, _>>().map_err(sq_err)?;
        let ucols: Vec<String> = ucols.into_iter().flatten().collect();
        if ucols.len() == 1 && ucols[0] == col {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) fn distinct_values(
    cfg: &ConnConfig,
    db_name: &str,
    table: &str,
    column: &str,
    limit: usize,
) -> Result<transfer::DistinctValues, String> {
    let limit = limit.clamp(1, 1000);
    let conn = connect(cfg)?;
    if !columns(&conn, db_name, table)?.iter().any(|c| c.name == column) {
        return Err(format!("Kolom '{column}' tidak ada di {db_name}.{table}."));
    }
    let col_q = Engine::Sqlite.quote_ident(column);
    let tbl_fq = Engine::Sqlite.fq(db_name, table);
    let mut stmt = conn
        .prepare(&format!(
            "SELECT MIN(CAST({col_q} AS TEXT)) AS v, COUNT(*) AS n FROM {tbl_fq} GROUP BY CAST({col_q} AS TEXT) COLLATE BINARY ORDER BY n DESC, v LIMIT ?1"
        ))
        .map_err(sq_err)?;
    let mut values: Vec<transfer::DistinctValue> = stmt
        .query_map([(limit + 1) as i64], |r| Ok(transfer::DistinctValue { value: r.get(0)?, count: r.get::<_, i64>(1)?.max(0) as u64 }))
        .map_err(sq_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(sq_err)?;
    let truncated = values.len() > limit;
    values.truncate(limit);
    Ok(transfer::DistinctValues { values, truncated })
}

pub fn server_detail(c: &ConnConfig) -> Result<ServerDetail, String> {
    let conn = connect(c)?;
    let info = server_info(&conn)?;
    let file_size = fs::metadata(c.host.trim()).map(|m| m.len()).unwrap_or(0);
    let mut variables: BTreeMap<String, String> = BTreeMap::new();
    for pragma in ["journal_mode", "page_size", "foreign_keys", "encoding", "synchronous", "auto_vacuum"] {
        if let Ok(val) = conn.query_row(&format!("PRAGMA {pragma}"), [], |r| match r.get_ref(0)? {
            ValueRef::Null => Ok(String::new()),
            ValueRef::Integer(i) => Ok(i.to_string()),
            ValueRef::Real(f) => Ok(f.to_string()),
            ValueRef::Text(b) => Ok(String::from_utf8_lossy(b).into_owned()),
            ValueRef::Blob(_) => Ok("<blob>".into()),
        }) {
            variables.insert(pragma.into(), val);
        }
    }
    variables.insert("file_path".into(), c.host.trim().to_string());

    let mut dbs = Vec::new();
    let mut total_tables = 0u64;
    for d in databases(&conn)? {
        let tbls = tables(&conn, &d)?;
        let n_tbl = tbls.iter().filter(|t| t.table_type == "BASE TABLE").count() as u64;
        let n_view = tbls.iter().filter(|t| t.table_type == "VIEW").count() as u64;
        let rows_est: u64 = tbls.iter().map(|t| t.rows_estimate).sum();
        total_tables += n_tbl;
        dbs.push(DbStat {
            name: d.clone(),
            charset: "UTF-8".into(),
            collation: "BINARY".into(),
            tables: n_tbl,
            views: n_view,
            rows_estimate: rows_est,
            size_bytes: if d == "main" { file_size } else { 0 },
            ..Default::default()
        });
    }
    let findings = vec![Issue::new("info", "versi", &info.version, format!("SQLite {} (file lokal: {})", info.version, c.host.trim()))];
    Ok(ServerDetail {
        info,
        lifecycle: None,
        upgrade_needed: false,
        uptime_s: 0,
        threads_connected: 1,
        variables,
        databases: dbs,
        engines: vec![("SQLite".into(), total_tables)],
        total_size: file_size,
        total_tables,
        findings,
        upgrade_steps: vec![],
    })
}

fn val_to_cell(v: ValueRef<'_>, max_chars: usize) -> (Option<String>, bool) {
    match v {
        ValueRef::Null => (None, true),
        ValueRef::Integer(i) => (Some(i.to_string()), true),
        ValueRef::Real(f) => (Some(f.to_string()), true),
        ValueRef::Text(b) => {
            let s = String::from_utf8_lossy(b);
            let count = s.chars().count();
            if count > max_chars {
                (Some(format!("{}… ({} karakter)", s.chars().take(max_chars).collect::<String>(), count)), false)
            } else {
                (Some(s.into_owned()), true)
            }
        }
        ValueRef::Blob(b) => {
            let hex: String = b.iter().take(64).map(|x| format!("{x:02X}")).collect();
            (Some(format!("0x{hex}{}", if b.len() > 64 { format!("… ({} byte)", b.len()) } else { String::new() })), false)
        }
    }
}

pub fn table_edit_info(conn: &Connection, schema: &str, table: &str, col_infos: &[ColInfo]) -> Result<EditInfo, String> {
    let schema_sql = db_prefix(schema);
    let obj_type: Option<String> =
        conn.query_row(&format!("SELECT type FROM {schema_sql}.sqlite_master WHERE name = ?1"), [table], |r| r.get(0)).ok();
    match obj_type.as_deref() {
        Some("table") => {}
        Some("view") => {
            return Err(tr!(
                "Hanya baca: hasil dari VIEW {table} — edit di tabel asalnya.",
                "Read-only: result of VIEW {table} — edit its base table instead."
            ))
        }
        _ => return Err(tr!("Hanya baca: tabel asal tidak ditemukan.", "Read-only: source table not found.")),
    }
    let key = table_key(conn, schema, table).map_err(|e| tr!("Hanya baca: {e}", "Read-only: {e}"))?;
    let mut key_idx = Vec::new();
    for k in &key {
        let pos = col_infos.iter().position(|c| c.name.eq_ignore_ascii_case(k));
        match pos {
            Some(p) => key_idx.push(p),
            None => {
                return Err(tr!(
                    "Hanya baca: kolom kunci \"{k}\" tidak ditemukan di kolom tabel.",
                    "Read-only: key column \"{k}\" not found among the table's columns."
                ))
            }
        }
    }
    let edit_cols = col_infos
        .iter()
        .map(|tc| {
            let reason = if tc.is_generated() {
                Some(tr!("generated column (dihitung server)", "generated column (computed by the server)"))
            } else if tc.class == "bin" {
                Some(tr!("data biner", "binary data"))
            } else {
                None
            };
            EditCol {
                name: Some(tc.name.clone()),
                editable: reason.is_none(),
                reason,
                nullable: tc.nullable,
                data_type: tc.col_type.clone(),
                auto_increment: tc.is_auto_increment(),
                has_default: tc.default.is_some() || tc.nullable || tc.is_auto_increment(),
            }
        })
        .collect();
    Ok(EditInfo {
        schema: if schema.trim().is_empty() { "main".into() } else { schema.to_string() },
        table: table.to_string(),
        key,
        key_idx,
        columns: edit_cols,
        engine: "SQLite".into(),
    })
}

pub fn table_data_on_conn(conn: &Connection, c: &ConnConfig, req: &TableDataReq) -> Result<DataPage, String> {
    let limit = req.limit.clamp(1, 1000);
    let col_infos = columns(conn, &req.db_name, &req.table)?;
    let (where_sql, order_sql) = build_data_clauses_for(Engine::Sqlite, &col_infos, req)?;
    let cols: Vec<String> = col_infos.iter().map(|c| c.name.clone()).collect();
    let table_fq = Engine::Sqlite.fq(&req.db_name, &req.table);

    let total_filtered = if where_sql.is_empty() {
        None
    } else {
        let cnt: i64 = conn.query_row(&format!("SELECT COUNT(*) FROM {table_fq}{where_sql}"), [], |r| r.get(0)).map_err(sq_err)?;
        Some(cnt.max(0) as u64)
    };

    let select = cols.iter().map(|c| Engine::Sqlite.quote_ident(c)).collect::<Vec<_>>().join(", ");
    let sql = format!("SELECT {select} FROM {table_fq}{where_sql}{order_sql} LIMIT {} OFFSET {}", limit + 1, req.offset);
    let mut stmt = conn.prepare(&sql).map_err(sq_err)?;
    let col_count = stmt.column_count();
    let mut rows_iter = stmt.query([]).map_err(sq_err)?;
    let mut rows: Vec<Vec<Option<String>>> = Vec::new();
    let mut locked_cells: Vec<(usize, usize)> = Vec::new();
    while let Some(r) = rows_iter.next().map_err(sq_err)? {
        let ri = rows.len();
        if ri < limit as usize {
            let mut row_vals = Vec::with_capacity(col_count);
            for i in 0..col_count {
                let (s, ok) = val_to_cell(r.get_ref(i).map_err(sq_err)?, 20000);
                if !ok {
                    locked_cells.push((ri, i));
                }
                row_vals.push(s);
            }
            rows.push(row_vals);
        } else {
            rows.push(Vec::new());
        }
    }
    let has_more = rows.len() as u64 > limit;
    rows.truncate(limit as usize);
    let (edit, edit_reason) = if c.read_only {
        (None, Some(tr!("Hanya baca: koneksi dalam mode Hanya-Baca (Read-Only).", "Read-only: the connection is in Read-Only mode.")))
    } else {
        match table_edit_info(conn, &req.db_name, &req.table, &col_infos) {
            Ok(info) => (Some(info), None),
            Err(why) => (None, Some(why)),
        }
    };
    let sort_dir = if req.sort_col.trim().is_empty() {
        String::new()
    } else if req.sort_dir.eq_ignore_ascii_case("DESC") {
        "DESC".into()
    } else {
        "ASC".into()
    };
    Ok(DataPage {
        columns: cols,
        rows,
        offset: req.offset,
        limit,
        has_more,
        total_filtered,
        sort_col: req.sort_col.trim().to_string(),
        sort_dir,
        edit,
        edit_reason,
        locked_cells,
    })
}

pub fn table_data_query(c: &ConnConfig, req: &TableDataReq) -> Result<DataPage, String> {
    let conn = connect(c)?;
    table_data_on_conn(&conn, c, req)
}

/// Kolom asal (database, tabel, nama asli) setiap kolom hasil menurut SQLite. Kosong untuk ekspresi.
/// Nama kolom hasil tidak boleh dipakai: `SELECT parent_id AS id` bukan kolom `id`.
fn column_origins(conn: &Connection, sql: &str) -> Result<Vec<ColMeta>, String> {
    use rusqlite::ffi;
    use std::ffi::{c_char, c_int, CStr};
    let len = c_int::try_from(sql.len()).map_err(|_| "SQL terlalu panjang.".to_string())?;
    let text = |p: *const c_char| {
        if p.is_null() {
            String::new()
        } else {
            // SAFETY: SQLite mengembalikan string C ber-NUL yang berlaku selama statement belum di-finalize.
            unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
        }
    };
    // SAFETY: `conn` tetap hidup selama fungsi ini, panjang SQL dikirim eksplisit, dan statement selalu di-finalize.
    unsafe {
        let mut st: *mut ffi::sqlite3_stmt = std::ptr::null_mut();
        let rc = ffi::sqlite3_prepare_v2(conn.handle(), sql.as_ptr().cast(), len, &mut st, std::ptr::null_mut());
        if rc != ffi::SQLITE_OK || st.is_null() {
            ffi::sqlite3_finalize(st);
            return Err(tr!("Hanya baca: asal kolom tidak bisa dibaca.", "Read-only: column origins could not be read."));
        }
        let out = (0..ffi::sqlite3_column_count(st))
            .map(|i| ColMeta {
                schema: text(ffi::sqlite3_column_database_name(st, i)),
                table: text(ffi::sqlite3_column_table_name(st, i)),
                name: text(ffi::sqlite3_column_origin_name(st, i)),
                ..Default::default()
            })
            .collect();
        ffi::sqlite3_finalize(st);
        Ok(out)
    }
}

fn sqlite_edit_info(conn: &Connection, stmt: &str) -> Result<EditInfo, String> {
    let c = query::classify(stmt);
    let words: Vec<String> = stmt.split(|ch: char| !ch.is_alphanumeric() && ch != '_').map(|w| w.to_uppercase()).collect();
    if c.kind != "read" || words.iter().find(|w| !w.is_empty()).map(String::as_str) != Some("SELECT") {
        return Err(tr!("Hanya hasil SELECT yang bisa diedit.", "Only SELECT results can be edited."));
    }
    for (w, why) in [
        ("GROUP", tr!("hasil GROUP BY", "GROUP BY result")),
        ("DISTINCT", tr!("hasil DISTINCT", "DISTINCT result")),
        ("UNION", tr!("hasil UNION", "UNION result")),
        ("HAVING", tr!("hasil HAVING", "HAVING result")),
        ("COUNT", tr!("berisi fungsi agregat", "contains an aggregate function")),
        ("SUM", tr!("berisi fungsi agregat", "contains an aggregate function")),
        ("AVG", tr!("berisi fungsi agregat", "contains an aggregate function")),
        ("GROUP_CONCAT", tr!("berisi fungsi agregat", "contains an aggregate function")),
    ] {
        if words.iter().any(|x| x == w) {
            return Err(tr!("Hanya baca: {why}.", "Read-only: {why}."));
        }
    }
    if words.iter().any(|w| w == "JOIN") {
        return Err(tr!("Hanya baca: query memakai JOIN.", "Read-only: the query uses JOIN."));
    }
    crate::grid::check_row_source(stmt, Engine::Sqlite)?;
    let more = || tr!("Hanya baca: hasil berasal dari lebih dari satu tabel.", "Read-only: the result comes from more than one table.");
    let refs = query::referenced_tables(stmt);
    let ref_name = match refs.as_slice() {
        [(_, t)] => t.clone(),
        [] => return Err(tr!("Hanya baca: hasil tidak berasal dari tabel.", "Read-only: the result does not come from a table.")),
        _ => return Err(more()),
    };
    let meta = column_origins(conn, stmt)?;
    let mut origins: Vec<(String, String)> =
        meta.iter().filter(|m| !m.table.is_empty()).map(|m| (m.schema.clone(), m.table.clone())).collect();
    origins.sort();
    origins.dedup();
    let (schema, origin) = match origins.as_slice() {
        [] => return Err(tr!("Hanya baca: hasil tidak berasal dari tabel.", "Read-only: the result does not come from a table.")),
        [one] => one.clone(),
        _ => return Err(more()),
    };
    // Untuk VIEW, metadata menunjuk tabel dasarnya; jenis objek diperiksa dari nama yang ditulis di query.
    let table = if ref_name.eq_ignore_ascii_case(&origin) { origin } else { ref_name };
    let schema_sql = db_prefix(&schema);
    let obj_type: Option<String> =
        conn.query_row(&format!("SELECT type FROM {schema_sql}.sqlite_master WHERE name = ?1 COLLATE NOCASE"), [&table], |r| r.get(0)).ok();
    match obj_type.as_deref() {
        Some("table") => {}
        Some("view") => {
            return Err(tr!(
                "Hanya baca: hasil dari VIEW {table} — edit di tabel asalnya.",
                "Read-only: result of VIEW {table} — edit its base table instead."
            ))
        }
        _ => return Err(tr!("Hanya baca: tabel asal tidak ditemukan.", "Read-only: source table not found.")),
    }

    let key = table_key(conn, &schema, &table).map_err(|e| tr!("Hanya baca: {e}", "Read-only: {e}"))?;
    let tcols = columns(conn, &schema, &table)?;
    let mut key_idx = Vec::new();
    for k in &key {
        let pos = meta.iter().position(|m| m.name.eq_ignore_ascii_case(k));
        match pos {
            Some(p) => key_idx.push(p),
            None => {
                return Err(tr!(
                    "Hanya baca: kolom kunci \"{k}\" tidak ada di hasil — tambahkan ke SELECT untuk mengedit.",
                    "Read-only: key column \"{k}\" is not in the result — add it to SELECT to edit."
                ))
            }
        }
    }
    let edit_cols = meta
        .iter()
        .map(|m| {
            let tc = tcols.iter().find(|c| !m.name.is_empty() && c.name.eq_ignore_ascii_case(&m.name));
            match tc {
                None => EditCol {
                    name: None,
                    editable: false,
                    reason: Some(tr!("kolom hasil hitungan / ekspresi", "computed column / expression")),
                    nullable: true,
                    data_type: String::new(),
                    auto_increment: false,
                    has_default: true,
                },
                Some(tc) => {
                    let reason = if tc.is_generated() {
                        Some(tr!("generated column (dihitung server)", "generated column (computed by the server)"))
                    } else if tc.class == "bin" {
                        Some(tr!("data biner", "binary data"))
                    } else {
                        None
                    };
                    EditCol {
                        name: Some(tc.name.clone()),
                        editable: reason.is_none(),
                        reason,
                        nullable: tc.nullable,
                        data_type: tc.col_type.clone(),
                        auto_increment: tc.is_auto_increment(),
                        has_default: tc.default.is_some() || tc.nullable || tc.is_auto_increment(),
                    }
                }
            }
        })
        .collect();
    Ok(EditInfo { schema, table, key, key_idx, columns: edit_cols, engine: "SQLite".into() })
}

pub fn exec_query_session(
    conn: &Connection,
    cur_db: &mut String,
    in_tx: &mut bool,
    spec: &RunSpec,
    stmts: &[String],
    plan: &[(String, query::Classified)],
    max_rows: usize,
) -> Result<RunResult, String> {
    if cur_db.is_empty() {
        *cur_db = if spec.db.is_empty() { "main".into() } else { spec.db.clone() };
    }
    let mode = spec.mode.as_str();
    let mut out = RunResult { plan: plan.to_vec(), ..Default::default() };
    let t0 = Instant::now();
    match mode {
        "read" => {
            conn.pragma_update(None, "query_only", true).map_err(sq_err)?;
        }
        "tx" if !*in_tx => {
            conn.execute_batch("BEGIN").map_err(sq_err)?;
            *in_tx = true;
        }
        _ => {}
    }

    let stop = spec.stop_on_error.unwrap_or(true);
    let offset = if stmts.len() == 1 { spec.offset } else { 0 };
    for (i, s) in stmts.iter().enumerate() {
        let mut r =
            StmtResult { index: i, sql: query::preview(s), kind: plan[i].1.kind.clone(), full_sql: s.clone(), ..Default::default() };
        let st = Instant::now();
        let exec_res = (|| -> Result<(), String> {
            let mut stmt = conn.prepare(s).map_err(sq_err)?;
            let col_count = stmt.column_count();
            if col_count > 0 {
                let cols: Vec<String> = stmt.column_names().into_iter().map(str::to_string).collect();
                let mut rows_iter = stmt.query([]).map_err(sq_err)?;
                let mut rows = Vec::new();
                let mut locked = Vec::new();
                let mut total = 0u64;
                while let Some(row) = rows_iter.next().map_err(sq_err)? {
                    total += 1;
                    if total as usize > offset && rows.len() < max_rows {
                        let ri = rows.len();
                        let mut row_vals = Vec::with_capacity(col_count);
                        for ci in 0..col_count {
                            let (v, whole) = val_to_cell(row.get_ref(ci).map_err(sq_err)?, 20_000);
                            if !whole {
                                locked.push((ri, ci));
                            }
                            row_vals.push(v);
                        }
                        rows.push(row_vals);
                    }
                }
                r.columns = cols;
                r.rows = rows;
                r.locked_cells = locked;
                r.total_rows = total;
                r.truncated = total as usize > offset + max_rows;
                r.offset = offset;
            } else {
                let aff = stmt.execute([]).map_err(sq_err)? as u64;
                r.affected = aff;
                let last_id = conn.last_insert_rowid();
                if last_id > 0 && plan[i].1.kind == "write" {
                    r.last_insert_id = Some(last_id as u64);
                }
            }
            Ok(())
        })();
        if let Err(e) = exec_res {
            r.error = Some(e);
        }
        r.ms = st.elapsed().as_millis();
        if r.error.is_none() && !r.columns.is_empty() {
            match sqlite_edit_info(conn, s) {
                Ok(info) => r.edit = Some(info),
                Err(reason) => r.edit_reason = Some(reason),
            }
        }
        let failed = r.error.is_some();
        out.results.push(r);
        if failed && stop {
            out.not_run = stmts.len() - i - 1;
            break;
        }
    }
    if mode == "read" {
        let _ = conn.pragma_update(None, "query_only", false);
    }
    out.total_ms = t0.elapsed().as_millis();
    out.in_tx = *in_tx;
    Ok(out)
}

fn to_sqlite_param(v: &Option<String>) -> SqliteValue {
    match v {
        None => SqliteValue::Null,
        Some(s) => SqliteValue::Text(s.clone()),
    }
}

pub fn grid_apply(cfg: &ConnConfig, spec: &GridSpec) -> Result<GridResult, String> {
    if spec.changes.is_empty() {
        return Err("Tidak ada perubahan.".into());
    }
    if let Some(sess) = spec.session.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        return crate::query::with_open_tx(sess, &spec.conn_id, |sc| match sc {
            crate::query::SessionConn::Sqlite(conn) => grid_apply_on_conn(conn, spec, true),
            _ => Err("Sesi transaksi terbuka tidak cocok dengan koneksi SQLite.".into()),
        });
    }
    let conn = connect(cfg)?;
    grid_apply_on_conn(&conn, spec, false)
}

fn grid_apply_on_conn(conn: &Connection, spec: &GridSpec, in_open_tx: bool) -> Result<GridResult, String> {
    let key = table_key(conn, &spec.schema, &spec.table)?;
    if key != spec.key {
        return Err("Kunci tabel berubah sejak data dimuat. Jalankan ulang query.".into());
    }
    let cols = columns(conn, &spec.schema, &spec.table)?;
    let col = |n: &str| cols.iter().find(|c| c.name == n).ok_or_else(|| format!("Kolom \"{n}\" tidak ada di tabel {}.", spec.table));
    let target = Engine::Sqlite.fq(&spec.schema, &spec.table);
    let show = |v: &Option<String>| v.as_ref().map(|s| Engine::Sqlite.quote_lit(s)).unwrap_or_else(|| "NULL".into());

    struct SqStmt {
        sql: String,
        params: Vec<SqliteValue>,
        display: String,
        is_insert: bool,
    }
    let mut stmts: Vec<SqStmt> = Vec::new();
    let (mut nu, mut ni, mut nd) = (0, 0, 0);

    let key_where = |kv: &[Option<String>], params: &mut Vec<SqliteValue>, disp: &mut Vec<String>| -> Result<String, String> {
        if kv.len() != key.len() || kv.iter().any(|v| v.is_none()) {
            return Err("Nilai kunci baris tidak lengkap.".into());
        }
        let mut parts = Vec::new();
        for (k, v) in key.iter().zip(kv) {
            parts.push(format!("{} = ?", Engine::Sqlite.quote_ident(k)));
            params.push(to_sqlite_param(v));
            disp.push(format!("{} = {}", Engine::Sqlite.quote_ident(k), show(v)));
        }
        Ok(parts.join(" AND "))
    };

    for ch in &spec.changes {
        let mut params = Vec::new();
        let mut disp_where = Vec::new();
        match ch.op.as_str() {
            "update" => {
                if ch.set.is_empty() {
                    continue;
                }
                let mut sets = Vec::new();
                let mut dsets = Vec::new();
                for (n, v) in &ch.set {
                    let c = col(n)?;
                    if c.is_generated() {
                        return Err(format!("Kolom \"{n}\" adalah generated column."));
                    }
                    sets.push(format!("{} = ?", Engine::Sqlite.quote_ident(n)));
                    dsets.push(format!("{} = {}", Engine::Sqlite.quote_ident(n), show(v)));
                    params.push(to_sqlite_param(v));
                }
                let w = key_where(&ch.key, &mut params, &mut disp_where)?;
                let mut extra = String::new();
                for (n, v) in &ch.orig {
                    let c = col(n)?;
                    if matches!(c.data_type.as_str(), "float" | "double" | "real" | "double precision") {
                        continue;
                    }
                    extra.push_str(&format!(" AND {}", Engine::Sqlite.null_safe_eq(&Engine::Sqlite.quote_ident(n), "?")));
                    params.push(to_sqlite_param(v));
                }
                stmts.push(SqStmt {
                    sql: format!("UPDATE {target} SET {} WHERE {w}{extra}", sets.join(", ")),
                    params,
                    display: format!("UPDATE {target} SET {} WHERE {}", dsets.join(", "), disp_where.join(" AND ")),
                    is_insert: false,
                });
                nu += 1;
            }
            "insert" => {
                let mut names = Vec::new();
                let mut dvals = Vec::new();
                for (n, v) in &ch.set {
                    let c = col(n)?;
                    if c.is_generated() {
                        continue;
                    }
                    names.push(Engine::Sqlite.quote_ident(n));
                    dvals.push(show(v));
                    params.push(to_sqlite_param(v));
                }
                let marks = vec!["?"; names.len()].join(", ");
                stmts.push(SqStmt {
                    sql: format!("INSERT INTO {target} ({}) VALUES ({marks})", names.join(", ")),
                    params,
                    display: format!("INSERT INTO {target} ({}) VALUES ({})", names.join(", "), dvals.join(", ")),
                    is_insert: true,
                });
                ni += 1;
            }
            "delete" => {
                let w = key_where(&ch.key, &mut params, &mut disp_where)?;
                stmts.push(SqStmt {
                    sql: format!("DELETE FROM {target} WHERE {w}"),
                    params,
                    display: format!("DELETE FROM {target} WHERE {}", disp_where.join(" AND ")),
                    is_insert: false,
                });
                nd += 1;
            }
            other => return Err(format!("Operasi '{other}' tidak dikenal.")),
        }
    }

    let mut res = GridResult { statements: stmts.iter().map(|s| s.display.clone()).collect(), ..Default::default() };
    res.warnings.push(format!("{nu} baris diubah, {ni} baris ditambah, {nd} baris dihapus di {}.{}.", spec.schema, spec.table));
    if in_open_tx {
        res.warnings.push(
            "Diterapkan dalam transaksi terbuka — perubahan baru permanen setelah Commit dan bisa dibatalkan dengan Rollback.".into(),
        );
    }
    if nd > 0 {
        res.warnings.push(format!("{nd} baris akan DIHAPUS permanen."));
    }
    if !spec.confirmed {
        res.needs_confirm = true;
        return Ok(res);
    }

    if in_open_tx {
        conn.execute_batch("SAVEPOINT tautdb_grid").map_err(sq_err)?;
    } else {
        conn.execute_batch("BEGIN IMMEDIATE").map_err(sq_err)?;
    }
    for (i, s) in stmts.iter().enumerate() {
        let fail = match conn.execute(&s.sql, params_from_iter(s.params.iter())) {
            Err(e) => Some(format!("Perubahan #{} gagal: {e}\n{}", i + 1, s.display)),
            Ok(aff) if aff != 1 => {
                Some(format!("Perubahan #{}: baris tidak ditemukan atau SUDAH DIUBAH orang lain sejak data dimuat.\n{}", i + 1, s.display))
            }
            Ok(_) => None,
        };
        if let Some(msg) = fail {
            if in_open_tx {
                let _ = conn.execute_batch("ROLLBACK TO SAVEPOINT tautdb_grid; RELEASE SAVEPOINT tautdb_grid");
                return Err(format!("{msg}\n\nBatch perubahan ini dibatalkan (SAVEPOINT ROLLBACK); transaksi Anda tetap terbuka."));
            }
            let _ = conn.execute_batch("ROLLBACK");
            return Err(format!("{msg}\n\nSemua perubahan dibatalkan (ROLLBACK) — data tetap seperti semula. Jalankan ulang query untuk memuat data terbaru."));
        }
        if s.is_insert {
            res.inserted_ids.push(conn.last_insert_rowid().max(0) as u64);
        }
        res.applied += 1;
    }
    if in_open_tx {
        conn.execute_batch("RELEASE SAVEPOINT tautdb_grid").map_err(sq_err)?;
    } else {
        conn.execute_batch("COMMIT").map_err(sq_err)?;
    }
    Ok(res)
}

pub fn export_table(cfg: &ConnConfig, req: &ExportTableReq, progress: &dyn Fn(transfer::Progress)) -> Result<TabularExportResult, String> {
    let fmt = req.format.trim().to_lowercase();
    if !matches!(fmt.as_str(), "csv" | "xlsx") {
        return Err(format!("Format '{fmt}' tidak dikenal (gunakan csv atau xlsx)."));
    }
    if req.where_clause.contains(';') {
        return Err("Filter WHERE tidak boleh mengandung ';'.".into());
    }
    tabular::ensure_writable_path(req.path.trim(), req.overwrite)?;

    let t0 = Instant::now();
    let conn = connect(cfg)?;
    let col_infos = columns(&conn, &req.db_name, &req.table)?;
    let (filter_where, order_sql) = build_data_clauses_for(
        Engine::Sqlite,
        &col_infos,
        &TableDataReq {
            conn_id: req.conn_id.clone(),
            db_name: req.db_name.clone(),
            table: req.table.clone(),
            sort_col: req.sort_col.clone(),
            sort_dir: req.sort_dir.clone(),
            filter_col: req.filter_col.clone(),
            filter_op: req.filter_op.clone(),
            filter_val: req.filter_val.clone(),
            ..Default::default()
        },
    )?;

    let mut conds = Vec::new();
    if !filter_where.is_empty() {
        conds.push(format!("({})", filter_where.trim_start_matches(" WHERE ")));
    }
    if !req.where_clause.trim().is_empty() {
        conds.push(format!("({})", req.where_clause.trim()));
    }
    let where_sql = if conds.is_empty() { String::new() } else { format!(" WHERE {}", conds.join(" AND ")) };
    let cols: Vec<String> = col_infos.iter().map(|c| c.name.clone()).collect();
    let select = cols.iter().map(|c| Engine::Sqlite.quote_ident(c)).collect::<Vec<_>>().join(", ");
    let table_fq = Engine::Sqlite.fq(&req.db_name, &req.table);

    conn.execute_batch("BEGIN DEFERRED").map_err(sq_err)?;
    let total: u64 =
        conn.query_row(&format!("SELECT COUNT(*) FROM {table_fq}{where_sql}"), [], |r| r.get::<_, i64>(0)).map_err(sq_err)?.max(0) as u64;
    progress(transfer::Progress {
        job: "export_tabular".into(),
        stage: "data".into(),
        done: 0,
        total,
        message: format!("Membaca {} baris dari {}…", total, req.table),
    });

    let mut rows: Vec<Vec<Option<String>>> = Vec::with_capacity((total as usize).min(100_000));
    let mut cancelled = false;
    {
        let mut stmt = conn.prepare(&format!("SELECT {select} FROM {table_fq}{where_sql}{order_sql}")).map_err(sq_err)?;
        let col_count = stmt.column_count();
        let mut iter = stmt.query([]).map_err(sq_err)?;
        while let Some(r) = iter.next().map_err(sq_err)? {
            if transfer::CANCEL.load(Ordering::SeqCst) {
                cancelled = true;
                break;
            }
            let mut rv = Vec::with_capacity(col_count);
            for i in 0..col_count {
                rv.push(val_to_cell(r.get_ref(i).map_err(sq_err)?, usize::MAX).0);
            }
            rows.push(rv);
            if rows.len().is_multiple_of(2000) {
                progress(transfer::Progress {
                    job: "export_tabular".into(),
                    stage: "data".into(),
                    done: rows.len() as u64,
                    total,
                    message: format!("Membaca {}/{} baris…", rows.len(), total),
                });
            }
        }
    }
    let _ = conn.execute_batch("ROLLBACK");
    if cancelled {
        return Err("Export dibatalkan oleh pengguna.".into());
    }

    let path = req.path.trim();
    progress(transfer::Progress {
        job: "export_tabular".into(),
        stage: "tulis".into(),
        done: total,
        total,
        message: format!("Menulis file {}…", fmt.to_uppercase()),
    });
    if fmt == "xlsx" {
        tabular::write_xlsx_file(path, &req.table, &cols, &rows)?;
    } else {
        tabular::write_csv_file(path, &cols, &rows, tabular::parse_delim_char(&req.delimiter), req.bom)?;
    }
    let bytes = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    Ok(TabularExportResult {
        path: path.to_string(),
        format: fmt,
        rows: rows.len(),
        columns: cols.len(),
        bytes,
        duration_ms: t0.elapsed().as_millis(),
    })
}

pub fn import_run(cfg: &ConnConfig, req: &ImportRunReq, progress: &dyn Fn(transfer::Progress)) -> Result<TabularImportResult, String> {
    let write_mode = if req.write_mode.trim().is_empty() { "INSERT" } else { req.write_mode.trim() };
    if !matches!(write_mode, "INSERT" | "INSERT_IGNORE" | "UPSERT") {
        return Err(format!("Mode tulis '{write_mode}' tidak dikenal."));
    }
    if req.mappings.is_empty() {
        return Err("Petakan minimal satu kolom sebelum import.".into());
    }

    let t0 = Instant::now();
    let src = tabular::read_tabular_data(req.path.trim(), &req.format, &req.sheet, &req.delimiter)?;
    let data_rows: &[Vec<String>] = if req.has_header && !src.rows.is_empty() { &src.rows[1..] } else { &src.rows[..] };

    let conn = connect(cfg)?;
    let tgt_cols = columns(&conn, &req.db_name, &req.table)?;
    for m in &req.mappings {
        if !tgt_cols.iter().any(|c| c.name == m.target_col) {
            return Err(format!("Kolom tujuan '{}' tidak ditemukan di {}.{}", m.target_col, req.db_name, req.table));
        }
    }
    let pk = primary_key(&conn, &req.db_name, &req.table)?;
    if write_mode == "UPSERT" && (pk.is_empty() || pk.iter().any(|k| !req.mappings.iter().any(|m| m.target_col == *k))) {
        return Err("Mode UPSERT di SQLite memerlukan seluruh kolom PRIMARY KEY ikut dipetakan.".into());
    }

    if req.atomic {
        conn.execute_batch("BEGIN IMMEDIATE").map_err(sq_err)?;
    }

    let cols: Vec<String> = req.mappings.iter().map(|m| m.target_col.clone()).collect();
    let col_list = cols.iter().map(|c| Engine::Sqlite.quote_ident(c)).collect::<Vec<_>>().join(", ");
    let verb = if write_mode == "INSERT_IGNORE" { "INSERT OR IGNORE INTO" } else { "INSERT INTO" };
    let target_fq = Engine::Sqlite.fq(&req.db_name, &req.table);

    let build_sql = |n: usize| -> String {
        let one = format!("({})", vec!["?"; cols.len()].join(","));
        let values = vec![one; n].join(",");
        let mut s = format!("{verb} {target_fq} ({col_list}) VALUES {values}");
        if write_mode == "UPSERT" {
            let pk_list = pk.iter().map(|k| Engine::Sqlite.quote_ident(k)).collect::<Vec<_>>().join(", ");
            let upd = cols
                .iter()
                .filter(|c| !pk.contains(c))
                .map(|c| {
                    let qn = Engine::Sqlite.quote_ident(c);
                    format!("{qn} = excluded.{qn}")
                })
                .collect::<Vec<_>>();
            if upd.is_empty() {
                s.push_str(&format!(" ON CONFLICT ({pk_list}) DO NOTHING"));
            } else {
                s.push_str(&format!(" ON CONFLICT ({pk_list}) DO UPDATE SET {}", upd.join(", ")));
            }
        }
        s
    };

    // SQLite default SQLITE_MAX_VARIABLE_NUMBER = 32766
    let per_batch = req.batch_size.clamp(1, 5000).min((30000 / cols.len()).max(1));
    let total = data_rows.len();
    let mut rows_written = 0u64;
    let mut rows_skipped = 0u64;

    for (bi, chunk) in data_rows.chunks(per_batch).enumerate() {
        if transfer::CANCEL.load(Ordering::SeqCst) {
            let mut rolled = false;
            if req.atomic {
                let _ = conn.execute_batch("ROLLBACK");
                rolled = true;
            }
            return Ok(TabularImportResult {
                ok: false,
                rows_read: bi * per_batch,
                rows_written,
                rows_skipped,
                duration_ms: t0.elapsed().as_millis(),
                rolled_back: rolled,
                error: Some("Import dibatalkan oleh pengguna.".into()),
            });
        }

        let mut params: Vec<SqliteValue> = Vec::with_capacity(chunk.len() * cols.len());
        for row in chunk {
            for m in &req.mappings {
                let raw = row.get(m.file_col).map(String::as_str).unwrap_or("");
                let s = if m.trim { raw.trim() } else { raw };
                if m.empty_as_null && s.is_empty() {
                    params.push(SqliteValue::Null);
                } else {
                    params.push(SqliteValue::Text(s.to_string()));
                }
            }
        }

        let sql = build_sql(chunk.len());
        match conn.execute(&sql, params_from_iter(params.iter())) {
            Err(e) => {
                let mut rolled = false;
                if req.atomic {
                    let _ = conn.execute_batch("ROLLBACK");
                    rolled = true;
                }
                let from_row = bi * per_batch + 1;
                let to_row = bi * per_batch + chunk.len();
                return Ok(TabularImportResult {
                    ok: false,
                    rows_read: to_row,
                    rows_written: if rolled { 0 } else { rows_written },
                    rows_skipped,
                    duration_ms: t0.elapsed().as_millis(),
                    rolled_back: rolled,
                    error: Some(format!("Gagal menulis baris {from_row}–{to_row}: {e}")),
                });
            }
            Ok(aff) => {
                let aff = aff as u64;
                rows_written += aff;
                if write_mode == "INSERT_IGNORE" {
                    rows_skipped += chunk.len() as u64 - aff.min(chunk.len() as u64);
                }
            }
        }
        let done = (bi * per_batch + chunk.len()) as u64;
        progress(transfer::Progress {
            job: "import_tabular".into(),
            stage: "transfer".into(),
            done,
            total: total as u64,
            message: format!("Menulis {done}/{total} baris…"),
        });
    }

    if req.atomic {
        conn.execute_batch("COMMIT").map_err(sq_err)?;
    }

    Ok(TabularImportResult {
        ok: true,
        rows_read: total,
        rows_written,
        rows_skipped,
        duration_ms: t0.elapsed().as_millis(),
        rolled_back: false,
        error: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::Change;
    use crate::store::TEST_CONNS;
    use crate::tabular::ImportColMap;

    fn setup_sqlite_db(name: &str) -> (ConnConfig, std::path::PathBuf) {
        let dir = std::env::temp_dir().join("ads_sqlite_test");
        let _ = fs::create_dir_all(&dir);
        let path = dir.join(format!("{name}_{}.sqlite", std::process::id()));
        let _ = fs::remove_file(&path);

        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE users (
                id INTEGER PRIMARY KEY,
                name TEXT NOT NULL,
                age INTEGER,
                bio TEXT,
                avatar BLOB
            );
            INSERT INTO users (id, name, age, bio) VALUES
                (1, 'Budi', 30, 'Jakarta'),
                (2, 'Siti', 25, NULL),
                (3, 'Andi', 40, 'Bandung');
            CREATE VIEW v_users AS SELECT id, name FROM users;",
        )
        .unwrap();
        drop(conn);

        let cfg = ConnConfig {
            id: format!("sq_{name}"),
            name: "Test SQLite".into(),
            engine: "sqlite".into(),
            host: path.to_string_lossy().into_owned(),
            ..Default::default()
        };
        let mut reg = TEST_CONNS.lock().unwrap_or_else(|e| e.into_inner());
        reg.retain(|c| c.id != cfg.id);
        reg.push(cfg.clone());
        (cfg, path)
    }

    #[test]
    fn sqlite_missing_file_is_error_and_does_not_create_file() {
        let path = std::env::temp_dir().join("ads_missing_nonexistent_12345.sqlite");
        let _ = fs::remove_file(&path);
        let cfg = ConnConfig { engine: "sqlite".into(), host: path.to_string_lossy().into_owned(), ..Default::default() };
        assert!(connect(&cfg).is_err());
        assert!(!path.exists());
    }

    #[test]
    fn sqlite_browse_query_grid_tabular_and_guardrails() {
        let (cfg, path) = setup_sqlite_db("full");

        // 1. Metadata & test_connection
        let tc = test_connection(&cfg).unwrap();
        assert_eq!(tc["info"]["engine"], "sqlite");
        assert!(tc["lifecycle"].is_null());
        assert_eq!(tc["databases"], json!(["main"]));

        let tbls = tables(&connect(&cfg).unwrap(), "main").unwrap();
        assert_eq!(tbls.len(), 2);
        assert_eq!(tbls[0].name, "users");
        assert_eq!(tbls[0].rows_estimate, 3);
        assert_eq!(tbls[1].name, "v_users");
        assert_eq!(tbls[1].table_type, "VIEW");

        let cols = columns(&connect(&cfg).unwrap(), "main", "users").unwrap();
        assert_eq!(cols[0].key, "PRI");
        assert!(cols[0].is_auto_increment());
        assert_eq!(cols[4].class, "bin");

        let detail = server_detail(&cfg).unwrap();
        assert!(detail.lifecycle.is_none());
        assert_eq!(detail.total_tables, 1);

        // 2. table_data_query: sort + filter + pagination
        let page = table_data_query(
            &cfg,
            &TableDataReq {
                conn_id: cfg.id.clone(),
                db_name: "main".into(),
                table: "users".into(),
                limit: 2,
                sort_col: "age".into(),
                sort_dir: "DESC".into(),
                filter_op: "not_null".into(),
                filter_col: "bio".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(page.total_filtered, Some(2));
        assert_eq!(page.rows.len(), 2);
        assert_eq!(page.rows[0][1].as_deref(), Some("Andi"));
        assert!(!page.has_more);

        // 3. query::run (read blocks write; tx rollback/commit; EditInfo)
        let q_res = query::run(&RunSpec {
            session: "sq_t1".into(),
            conn_id: cfg.id.clone(),
            db: "main".into(),
            sql: "SELECT id, name, age, bio FROM users ORDER BY id".into(),
            mode: "read".into(),
            max_rows: 100,
            offset: 0,
            confirmed: false,
            stop_on_error: None,
        })
        .unwrap();
        assert_eq!(q_res.results[0].rows.len(), 3);
        assert!(q_res.results[0].edit.is_some());

        let blocked = query::run(&RunSpec {
            session: "sq_t1".into(),
            conn_id: cfg.id.clone(),
            db: "main".into(),
            sql: "DELETE FROM users WHERE id = 1".into(),
            mode: "read".into(),
            max_rows: 100,
            offset: 0,
            confirmed: false,
            stop_on_error: None,
        })
        .unwrap();
        assert!(blocked.blocked.is_some());

        let tx_ins = query::run(&RunSpec {
            session: "sq_tx".into(),
            conn_id: cfg.id.clone(),
            db: "main".into(),
            sql: "INSERT INTO users (id, name, age) VALUES (99, 'Temp', 10)".into(),
            mode: "tx".into(),
            max_rows: 100,
            offset: 0,
            confirmed: true,
            stop_on_error: None,
        })
        .unwrap();
        assert!(tx_ins.in_tx);
        query::finish("sq_tx", false).unwrap();
        assert_eq!(tables(&connect(&cfg).unwrap(), "main").unwrap()[0].rows_estimate, 3);

        // 4. grid::apply (preview, apply, optimistic lock conflict)
        let preview = crate::grid::apply(&GridSpec {
            conn_id: cfg.id.clone(),
            schema: "main".into(),
            table: "users".into(),
            key: vec!["id".into()],
            changes: vec![Change {
                op: "update".into(),
                key: vec![Some("1".into())],
                set: vec![("name".into(), Some("Budi Baru".into()))],
                orig: vec![("name".into(), Some("Budi".into()))],
            }],
            confirmed: false,
            ..Default::default()
        })
        .unwrap();
        assert!(preview.needs_confirm);

        let applied = crate::grid::apply(&GridSpec {
            conn_id: cfg.id.clone(),
            schema: "main".into(),
            table: "users".into(),
            key: vec!["id".into()],
            changes: vec![
                Change {
                    op: "update".into(),
                    key: vec![Some("1".into())],
                    set: vec![("name".into(), Some("Budi Baru".into()))],
                    orig: vec![("name".into(), Some("Budi".into()))],
                },
                Change {
                    op: "insert".into(),
                    key: vec![],
                    set: vec![("name".into(), Some("Dewi".into())), ("age".into(), Some("22".into()))],
                    orig: vec![],
                },
                Change { op: "delete".into(), key: vec![Some("3".into())], set: vec![], orig: vec![] },
            ],
            confirmed: true,
            ..Default::default()
        })
        .unwrap();
        assert_eq!(applied.applied, 3);
        assert_eq!(applied.inserted_ids.len(), 1);

        // Stale orig value must rollback
        let stale = crate::grid::apply(&GridSpec {
            conn_id: cfg.id.clone(),
            schema: "main".into(),
            table: "users".into(),
            key: vec!["id".into()],
            changes: vec![Change {
                op: "update".into(),
                key: vec![Some("1".into())],
                set: vec![("name".into(), Some("X".into()))],
                orig: vec![("name".into(), Some("Budi".into()))],
            }],
            confirmed: true,
            ..Default::default()
        });
        assert!(stale.is_err());

        // 5. tabular export & import
        let csv_path = path.with_extension("csv");
        let xlsx_path = path.with_extension("xlsx");
        let exp_csv = export_table(
            &cfg,
            &ExportTableReq {
                conn_id: cfg.id.clone(),
                db_name: "main".into(),
                table: "users".into(),
                path: csv_path.to_string_lossy().into_owned(),
                format: "csv".into(),
                overwrite: true,
                ..Default::default()
            },
            &|_| {},
        )
        .unwrap();
        assert_eq!(exp_csv.rows, 3);

        let exp_xlsx = export_table(
            &cfg,
            &ExportTableReq {
                conn_id: cfg.id.clone(),
                db_name: "main".into(),
                table: "users".into(),
                path: xlsx_path.to_string_lossy().into_owned(),
                format: "xlsx".into(),
                overwrite: true,
                ..Default::default()
            },
            &|_| {},
        )
        .unwrap();
        assert_eq!(exp_xlsx.rows, 3);

        let imp_res = import_run(
            &cfg,
            &ImportRunReq {
                conn_id: cfg.id.clone(),
                db_name: "main".into(),
                table: "users".into(),
                path: csv_path.to_string_lossy().into_owned(),
                format: "csv".into(),
                sheet: String::new(),
                delimiter: ",".into(),
                has_header: true,
                write_mode: "UPSERT".into(),
                atomic: true,
                batch_size: 100,
                mappings: vec![
                    ImportColMap { file_col: 0, target_col: "id".into(), empty_as_null: true, trim: true },
                    ImportColMap { file_col: 1, target_col: "name".into(), empty_as_null: true, trim: true },
                    ImportColMap { file_col: 2, target_col: "age".into(), empty_as_null: true, trim: true },
                ],
            },
            &|_| {},
        )
        .unwrap();
        assert!(imp_res.ok);
        assert_eq!(imp_res.rows_written, 3);

        // 6. Guardrail check for MariaDB-only feature
        assert!(crate::designer::load(&cfg.id, "main", "users").is_err());

        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(&csv_path);
        let _ = fs::remove_file(&xlsx_path);
    }

    #[test]
    fn sqlite_transactional_table_data_rollback_and_commit() {
        let (mut cfg, path) = setup_sqlite_db("tx_data_grid");

        // 1. table_data_query returns edit metadata + respects read_only
        let page0 = crate::designer::table_data_query(&TableDataReq {
            conn_id: cfg.id.clone(),
            db_name: "main".into(),
            table: "users".into(),
            limit: 20,
            sort_col: "id".into(),
            sort_dir: "ASC".into(),
            ..Default::default()
        })
        .unwrap();
        let edit = page0.edit.expect("writable SQLite table must return edit metadata");
        assert_eq!(edit.key, vec!["id".to_string()]);
        assert_eq!(edit.columns[4].name.as_deref(), Some("avatar"));
        assert!(!edit.columns[4].editable);

        let update_test_conn = |c: &ConnConfig| {
            let mut reg = crate::store::TEST_CONNS.lock().unwrap_or_else(|e| e.into_inner());
            reg.retain(|x| x.id != c.id);
            reg.push(c.clone());
        };
        cfg.read_only = true;
        update_test_conn(&cfg);
        let ro_page = crate::designer::table_data_query(&TableDataReq {
            conn_id: cfg.id.clone(),
            db_name: "main".into(),
            table: "users".into(),
            limit: 20,
            ..Default::default()
        })
        .unwrap();
        assert!(ro_page.edit.is_none());
        assert!(ro_page.edit_reason.unwrap_or_default().contains("Hanya-Baca"));

        cfg.read_only = false;
        update_test_conn(&cfg);

        // 2. Open transaction -> grid::apply (update+insert+delete) -> see uncommitted in table_data_query -> ROLLBACK
        let sess = "ds_it_tx";
        crate::query::begin_tx(sess, &cfg.id, "main").unwrap();
        let tx_res = crate::grid::apply(&GridSpec {
            conn_id: cfg.id.clone(),
            schema: "main".into(),
            table: "users".into(),
            key: vec!["id".into()],
            changes: vec![
                Change {
                    op: "update".into(),
                    key: vec![Some("1".into())],
                    set: vec![("name".into(), Some("Budi Sementara".into()))],
                    orig: vec![("name".into(), Some("Budi".into()))],
                },
                Change {
                    op: "insert".into(),
                    key: vec![],
                    set: vec![("name".into(), Some("Sementara".into())), ("age".into(), Some("40".into()))],
                    orig: vec![],
                },
                Change { op: "delete".into(), key: vec![Some("2".into())], set: vec![], orig: vec![] },
            ],
            confirmed: true,
            session: Some(sess.into()),
        })
        .unwrap();
        assert_eq!(tx_res.applied, 3);

        let uncommitted = crate::designer::table_data_query(&TableDataReq {
            conn_id: cfg.id.clone(),
            db_name: "main".into(),
            table: "users".into(),
            limit: 20,
            sort_col: "id".into(),
            sort_dir: "ASC".into(),
            tx_session: Some(sess.into()),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(uncommitted.rows.len(), 3);
        assert_eq!(uncommitted.rows[0][1].as_deref(), Some("Budi Sementara"));
        assert!(uncommitted.rows.iter().all(|r| r[0].as_deref() != Some("2")));

        crate::query::finish(sess, false).unwrap(); // ROLLBACK

        let after_rb = crate::designer::table_data_query(&TableDataReq {
            conn_id: cfg.id.clone(),
            db_name: "main".into(),
            table: "users".into(),
            limit: 20,
            sort_col: "id".into(),
            sort_dir: "ASC".into(),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(after_rb.rows.len(), 3);
        assert_eq!(after_rb.rows[0][1].as_deref(), Some("Budi"));
        assert_eq!(after_rb.rows[1][1].as_deref(), Some("Siti"));

        // 3. Open transaction -> grid::apply -> COMMIT -> persisted
        crate::query::begin_tx(sess, &cfg.id, "main").unwrap();
        crate::grid::apply(&GridSpec {
            conn_id: cfg.id.clone(),
            schema: "main".into(),
            table: "users".into(),
            key: vec!["id".into()],
            changes: vec![Change {
                op: "update".into(),
                key: vec![Some("1".into())],
                set: vec![("name".into(), Some("Budi Permanen".into()))],
                orig: vec![("name".into(), Some("Budi".into()))],
            }],
            confirmed: true,
            session: Some(sess.into()),
        })
        .unwrap();
        crate::query::finish(sess, true).unwrap(); // COMMIT
        crate::query::close(sess);

        let after_commit = crate::designer::table_data_query(&TableDataReq {
            conn_id: cfg.id.clone(),
            db_name: "main".into(),
            table: "users".into(),
            limit: 20,
            sort_col: "id".into(),
            sort_dir: "ASC".into(),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(after_commit.rows[0][1].as_deref(), Some("Budi Permanen"));

        crate::store::TEST_CONNS.lock().unwrap_or_else(|e| e.into_inner()).retain(|x| x.id != cfg.id);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn edit_info_alasan_read_only_ikut_bahasa() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE t (id INTEGER PRIMARY KEY, a TEXT)").unwrap();
        let sql = "SELECT a, COUNT(*) AS n FROM t GROUP BY a";
        let id = crate::i18n::with_lang("id", || sqlite_edit_info(&conn, sql).err());
        let en = crate::i18n::with_lang("en", || sqlite_edit_info(&conn, sql).err());
        assert_eq!(id.as_deref(), Some("Hanya baca: hasil GROUP BY."));
        assert_eq!(en.as_deref(), Some("Read-only: GROUP BY result."));
    }

    /// Kunci dan kolom dicocokkan dari kolom ASAL, bukan dari nama/alias di hasil.
    #[test]
    fn edit_info_memakai_kolom_asal() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE t (id INTEGER PRIMARY KEY, parent_id INT, nama TEXT);
             CREATE VIEW v AS SELECT parent_id AS id, nama FROM t;
             ATTACH ':memory:' AS lain;
             CREATE TABLE lain.u (id INTEGER PRIMARY KEY, nama TEXT);",
        )
        .unwrap();
        for sql in [
            "SELECT parent_id AS id, nama FROM t",
            "SELECT MAX(id) AS id, nama FROM t",
            "SELECT a.id, b.nama FROM t a, t b WHERE b.parent_id = a.id",
            "SELECT x.id, x.nama FROM (SELECT a.id, b.nama FROM t a, t b) x",
            "SELECT id, (SELECT b.nama FROM t b WHERE b.parent_id = t.id) AS nama FROM t",
            "SELECT id, nama FROM v",
            "SELECT id, nama FROM V",
        ] {
            assert!(sqlite_edit_info(&conn, sql).is_err(), "harus hanya-baca: {sql}");
        }
        let e = sqlite_edit_info(&conn, "SELECT nama AS label, id AS kode, upper(nama) AS nama FROM T").unwrap();
        assert_eq!((e.table.as_str(), e.key_idx.clone()), ("t", vec![1]));
        assert_eq!(e.columns[0].name.as_deref(), Some("nama"));
        assert!(e.columns[0].editable && !e.columns[2].editable, "kolom hitungan harus terkunci walau aliasnya sama");
        let e = sqlite_edit_info(&conn, "SELECT id, nama FROM u").unwrap();
        assert_eq!(e.schema, "lain", "database asal dari SQLite, bukan database aktif di UI");
    }
}
