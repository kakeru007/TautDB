//! Abstraksi engine database (MariaDB, MySQL, PostgreSQL, SQLite) beserta dialek SQL & kapabilitasnya.

pub mod pg;
pub mod sqlite;

use crate::db::{self, ColInfo, ServerInfo, TableInfo};
use crate::designer::{DataPage, TableDataReq};
use crate::lifecycle;
use crate::objects::ObjectInfo;
use crate::store::ConnConfig;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value as JsonValue};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    MariaDb,
    MySql,
    Postgres,
    Sqlite,
}

impl Engine {
    pub fn from_str_loose(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "mysql" => Engine::MySql,
            "postgres" | "postgresql" => Engine::Postgres,
            "sqlite" | "sqlite3" => Engine::Sqlite,
            _ => Engine::MariaDb,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Engine::MariaDb => "mariadb",
            Engine::MySql => "mysql",
            Engine::Postgres => "postgres",
            Engine::Sqlite => "sqlite",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Engine::MariaDb => "MariaDB",
            Engine::MySql => "MySQL",
            Engine::Postgres => "PostgreSQL",
            Engine::Sqlite => "SQLite",
        }
    }

    pub fn is_mysql_family(self) -> bool {
        matches!(self, Engine::MariaDb | Engine::MySql)
    }

    pub fn default_port(self) -> u16 {
        match self {
            Engine::MariaDb | Engine::MySql => 3306,
            Engine::Postgres => 5432,
            Engine::Sqlite => 0,
        }
    }

    pub fn capabilities(self) -> EngineCapabilities {
        let mysql = self.is_mysql_family();
        EngineCapabilities {
            engine: self.as_str().into(),
            label: self.label().into(),
            namespace_label: match self {
                Engine::Postgres => "Schema",
                _ => "Database",
            }
            .into(),
            query: true,
            grid_edit: true,
            tabular: true,
            browse: true,
            views: true,
            designer: mysql || self == Engine::Postgres,
            routines: mysql || self == Engine::Postgres,
            transfer: true,
            clone_merge: mysql || self == Engine::Postgres,
            dump: mysql || self == Engine::Postgres,
            audit: mysql || self == Engine::Postgres,
            diff: mysql || self == Engine::Postgres,
            monitor: mysql || self == Engine::Postgres,
            find: mysql || self == Engine::Postgres,
        }
    }

    /// Quote identifier SQL sesuai dialek engine.
    pub fn quote_ident(self, ident: &str) -> String {
        match self {
            Engine::MariaDb | Engine::MySql => format!("`{}`", ident.replace('`', "``")),
            Engine::Postgres | Engine::Sqlite => format!("\"{}\"", ident.replace('"', "\"\"")),
        }
    }

    /// Quote string literal SQL yang aman sesuai dialek engine.
    pub fn quote_lit(self, s: &str) -> String {
        match self {
            Engine::MariaDb | Engine::MySql => format!("'{}'", s.replace('\\', "\\\\").replace('\'', "''")),
            Engine::Postgres | Engine::Sqlite => format!("'{}'", s.replace('\'', "''")),
        }
    }

    /// Kualifikasi nama tabel dengan database / schema.
    pub fn fq(self, db_or_schema: &str, table: &str) -> String {
        match self {
            Engine::MariaDb | Engine::MySql => format!("{}.{}", self.quote_ident(db_or_schema), self.quote_ident(table)),
            Engine::Postgres => {
                if db_or_schema.trim().is_empty() {
                    self.quote_ident(table)
                } else {
                    format!("{}.{}", self.quote_ident(db_or_schema), self.quote_ident(table))
                }
            }
            Engine::Sqlite => {
                if db_or_schema.trim().is_empty() || db_or_schema.eq_ignore_ascii_case("main") {
                    self.quote_ident(table)
                } else {
                    format!("{}.{}", self.quote_ident(db_or_schema), self.quote_ident(table))
                }
            }
        }
    }

    pub fn placeholder(self, idx_1_based: usize) -> String {
        match self {
            Engine::Postgres => format!("${idx_1_based}"),
            Engine::MariaDb | Engine::MySql | Engine::Sqlite => "?".into(),
        }
    }

    pub fn contains_pred(self, col_sql: &str, needle_lit: &str) -> String {
        match self {
            Engine::MariaDb | Engine::MySql => format!("INSTR(LOWER(CAST({col_sql} AS CHAR)), LOWER({needle_lit})) > 0"),
            Engine::Postgres => format!("STRPOS(LOWER(CAST({col_sql} AS TEXT)), LOWER({needle_lit})) > 0"),
            Engine::Sqlite => format!("INSTR(LOWER(CAST({col_sql} AS TEXT)), LOWER({needle_lit})) > 0"),
        }
    }

    pub fn starts_pred(self, col_sql: &str, needle_lit: &str) -> String {
        match self {
            Engine::MariaDb | Engine::MySql => {
                format!("LEFT(LOWER(CAST({col_sql} AS CHAR)), CHAR_LENGTH({needle_lit})) = LOWER({needle_lit})")
            }
            Engine::Postgres => format!("LEFT(LOWER(CAST({col_sql} AS TEXT)), LENGTH({needle_lit})) = LOWER({needle_lit})"),
            Engine::Sqlite => format!("SUBSTR(LOWER(CAST({col_sql} AS TEXT)), 1, LENGTH({needle_lit})) = LOWER({needle_lit})"),
        }
    }

    pub fn null_safe_eq(self, col_sql: &str, placeholder: &str) -> String {
        match self {
            Engine::MariaDb | Engine::MySql => format!("{col_sql} <=> {placeholder}"),
            Engine::Postgres => format!("{col_sql} IS NOT DISTINCT FROM {placeholder}"),
            Engine::Sqlite => format!("{col_sql} IS {placeholder}"),
        }
    }

    pub fn supports_limit_in_dml(self) -> bool {
        self.is_mysql_family()
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct EngineCapabilities {
    pub engine: String,
    pub label: String,
    pub namespace_label: String,
    pub query: bool,
    pub grid_edit: bool,
    pub tabular: bool,
    pub browse: bool,
    pub views: bool,
    pub designer: bool,
    pub routines: bool,
    pub transfer: bool,
    pub clone_merge: bool,
    pub dump: bool,
    pub audit: bool,
    pub diff: bool,
    pub monitor: bool,
    pub find: bool,
}

/// Pastikan koneksi berasal dari keluarga MariaDB/MySQL untuk fitur yang belum mendukung engine lain.
pub fn require_mysql_family(cfg: &ConnConfig, feature: &str) -> Result<(), String> {
    if cfg.is_mysql_family() {
        Ok(())
    } else {
        Err(format!(
            "Fitur {feature} saat ini baru mendukung MariaDB/MySQL (koneksi '{}' memakai {}).",
            cfg.name,
            cfg.engine_kind().label()
        ))
    }
}

pub fn test_connection(c: &ConnConfig) -> Result<JsonValue, String> {
    match c.engine_kind() {
        Engine::MariaDb | Engine::MySql => {
            let t0 = std::time::Instant::now();
            let mut m = db::connect(c, None)?;
            let latency = t0.elapsed().as_millis();
            let info = db::server_info(&mut m)?;
            let dbs = db::databases(&mut m)?;
            use mysql::prelude::Queryable;
            let grants: Vec<String> = m.query("SHOW GRANTS").unwrap_or_default();
            let (tls_version, tls_cipher) = db::tls_status(&mut m);
            let eng = if info.is_mariadb { Engine::MariaDb } else { Engine::MySql };
            let life = lifecycle::assess_for_engine(eng, info.major, info.minor);
            Ok(json!({
                "info": info,
                "lifecycle": life,
                "capabilities": c.engine_kind().capabilities(),
                "databases": dbs,
                "grants": grants,
                "latency_ms": latency,
                "tls_mode": c.tls_effective(),
                "tls_version": tls_version,
                "tls_cipher": tls_cipher,
            }))
        }
        Engine::Postgres => pg::test_connection(c),
        Engine::Sqlite => sqlite::test_connection(c),
    }
}

pub fn server_info(c: &ConnConfig) -> Result<ServerInfo, String> {
    match c.engine_kind() {
        Engine::MariaDb | Engine::MySql => db::server_info(&mut db::pooled(c)?),
        Engine::Postgres => pg::server_info(&mut pg::connect(c)?),
        Engine::Sqlite => sqlite::server_info(&sqlite::connect(c)?),
    }
}

pub fn databases(c: &ConnConfig) -> Result<Vec<String>, String> {
    match c.engine_kind() {
        Engine::MariaDb | Engine::MySql => db::databases(&mut db::pooled(c)?),
        Engine::Postgres => pg::databases(&mut pg::connect(c)?),
        Engine::Sqlite => sqlite::databases(&sqlite::connect(c)?),
    }
}

pub fn tables(c: &ConnConfig, db_name: &str) -> Result<Vec<TableInfo>, String> {
    match c.engine_kind() {
        Engine::MariaDb | Engine::MySql => db::tables(&mut db::pooled(c)?, db_name),
        Engine::Postgres => pg::tables(&mut pg::connect(c)?, db_name),
        Engine::Sqlite => sqlite::tables(&sqlite::connect(c)?, db_name),
    }
}

pub fn columns(c: &ConnConfig, db_name: &str, table: &str) -> Result<Vec<ColInfo>, String> {
    match c.engine_kind() {
        Engine::MariaDb | Engine::MySql => db::columns(&mut db::pooled(c)?, db_name, table),
        Engine::Postgres => pg::columns(&mut pg::connect(c)?, db_name, table),
        Engine::Sqlite => sqlite::columns(&sqlite::connect(c)?, db_name, table),
    }
}

pub fn primary_key(c: &ConnConfig, db_name: &str, table: &str) -> Result<Vec<String>, String> {
    match c.engine_kind() {
        Engine::MariaDb | Engine::MySql => db::primary_key(&mut db::pooled(c)?, db_name, table),
        Engine::Postgres => pg::primary_key(&mut pg::connect(c)?, db_name, table),
        Engine::Sqlite => sqlite::primary_key(&sqlite::connect(c)?, db_name, table),
    }
}

pub fn show_create(c: &ConnConfig, db_name: &str, table: &str) -> Result<String, String> {
    match c.engine_kind() {
        Engine::MariaDb | Engine::MySql => {
            let mut conn = db::pooled(c)?;
            use mysql::prelude::Queryable;
            let r: Option<mysql::Row> = conn.query_first(format!("SHOW CREATE TABLE {}", db::fq(db_name, table))).map_err(db::err)?;
            Ok(r.and_then(|r| db::row_strings(&r).get(1).cloned().flatten()).unwrap_or_default())
        }
        Engine::Postgres => pg::show_create(&mut pg::connect(c)?, db_name, table),
        Engine::Sqlite => sqlite::show_create(&sqlite::connect(c)?, db_name, table),
    }
}

pub fn objects_list(c: &ConnConfig, db_name: &str) -> Result<Vec<ObjectInfo>, String> {
    match c.engine_kind() {
        Engine::MariaDb | Engine::MySql => unreachable!("MariaDB/MySQL memakai jalur objects.rs langsung"),
        Engine::Postgres => crate::objects_pg::list(&mut pg::connect(c)?, db_name),
        Engine::Sqlite => sqlite::objects_list(&sqlite::connect(c)?, db_name),
    }
}

pub fn object_ddl(c: &ConnConfig, db_name: &str, kind: &str, name: &str) -> Result<String, String> {
    match c.engine_kind() {
        Engine::MariaDb | Engine::MySql => unreachable!("MariaDB/MySQL memakai jalur objects.rs langsung"),
        Engine::Postgres => crate::objects_pg::ddl(&mut pg::connect(c)?, db_name, kind, name),
        Engine::Sqlite => sqlite::object_ddl(&sqlite::connect(c)?, db_name, kind, name),
    }
}

pub fn table_data_query(c: &ConnConfig, req: &TableDataReq) -> Result<DataPage, String> {
    match c.engine_kind() {
        Engine::MariaDb | Engine::MySql => unreachable!("MariaDB/MySQL memakai jalur designer.rs langsung"),
        Engine::Postgres => pg::table_data_query(c, req),
        Engine::Sqlite => sqlite::table_data_query(c, req),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_parsing_and_dialect() {
        assert_eq!(Engine::from_str_loose(""), Engine::MariaDb);
        assert_eq!(Engine::from_str_loose("postgresql"), Engine::Postgres);
        assert_eq!(Engine::from_str_loose("sqlite3"), Engine::Sqlite);
        assert_eq!(Engine::from_str_loose("mysql"), Engine::MySql);

        assert_eq!(Engine::MariaDb.quote_ident("a`b"), "`a``b`");
        assert_eq!(Engine::Postgres.quote_ident("a\"b"), "\"a\"\"b\"");
        assert_eq!(Engine::Sqlite.quote_lit("it's \\ ok"), "'it''s \\ ok'");
        assert_eq!(Engine::MariaDb.quote_lit("it's \\ ok"), "'it''s \\\\ ok'");

        assert_eq!(Engine::Postgres.fq("public", "users"), "\"public\".\"users\"");
        assert_eq!(Engine::Sqlite.fq("main", "users"), "\"users\"");
        assert_eq!(Engine::Sqlite.fq("aux", "users"), "\"aux\".\"users\"");
        assert_eq!(Engine::Postgres.placeholder(3), "$3");
        assert_eq!(Engine::Sqlite.placeholder(3), "?");

        assert!(Engine::MariaDb.capabilities().designer);
        assert!(Engine::MySql.capabilities().transfer);
        assert!(Engine::Postgres.capabilities().designer);
        assert!(!Engine::Sqlite.capabilities().designer);
        assert!(Engine::Postgres.capabilities().query);
        assert!(Engine::Postgres.capabilities().transfer);
        assert!(Engine::Postgres.capabilities().audit && Engine::Postgres.capabilities().diff);
        assert!(Engine::Postgres.capabilities().dump && Engine::MariaDb.capabilities().dump && !Engine::Sqlite.capabilities().dump);
        assert!(!Engine::Sqlite.capabilities().audit && !Engine::Sqlite.capabilities().diff);
        assert!(Engine::Sqlite.capabilities().grid_edit);
        assert!(Engine::Sqlite.capabilities().transfer);
    }
}
