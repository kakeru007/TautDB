//! Driver PostgreSQL menggunakan `postgres` + `postgres-native-tls`.

use crate::db::{self, ColInfo, ServerInfo, TableInfo};
use crate::designer::{build_data_clauses_for, DataPage, TableDataReq};
use crate::driver::Engine;
use crate::grid::{ColMeta, EditCol, EditInfo, GridResult, GridSpec};
use crate::lifecycle;
use crate::query::{self, ResultSet, RunResult, RunSpec, StmtResult};
use crate::serverinfo::{DbStat, ServerDetail};
use crate::store::ConnConfig;
use crate::tabular::{self, ExportTableReq, ImportRunReq, TabularExportResult, TabularImportResult};
use crate::transfer::{self, Issue};
use native_tls::{Certificate, TlsConnector};
use postgres::types::ToSql;
use postgres::{Client, Config, NoTls, SimpleQueryMessage};
use postgres_native_tls::MakeTlsConnector;
use serde_json::{json, Value as JsonValue};
use std::collections::BTreeMap;
use std::fs;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

fn build_pg_config(c: &ConnConfig) -> Config {
    let mut cfg = Config::new();
    cfg.host(c.host.trim());
    cfg.port(c.effective_port());
    cfg.user(c.user.trim());
    if !c.pass.is_empty() {
        cfg.password(&c.pass);
    }
    let dbname = if c.default_db.trim().is_empty() { "postgres" } else { c.default_db.trim() };
    cfg.dbname(dbname);
    cfg.connect_timeout(Duration::from_secs(8));
    cfg
}

pub fn build_tls(c: &ConnConfig) -> Result<Option<MakeTlsConnector>, String> {
    let mode = c.tls_effective();
    if mode == "off" {
        return Ok(None);
    }
    let mut builder = TlsConnector::builder();
    let ca = c.tls_ca.trim();
    if !ca.is_empty() {
        let bytes = fs::read(ca).map_err(|e| format!("Gagal membaca file CA '{ca}': {e}"))?;
        let cert = Certificate::from_pem(&bytes)
            .or_else(|_| Certificate::from_der(&bytes))
            .map_err(|e| format!("Sertifikat CA tidak valid ({ca}): {e}"))?;
        builder.add_root_certificate(cert);
    }
    match mode {
        "verify" => {}
        "verify_ca" => {
            builder.danger_accept_invalid_hostnames(true);
        }
        "insecure" => {
            builder.danger_accept_invalid_certs(true);
            builder.danger_accept_invalid_hostnames(true);
        }
        other => return Err(format!("Mode TLS '{other}' tidak dikenal.")),
    }
    let connector = builder.build().map_err(|e| format!("Gagal menyiapkan TLS: {e}"))?;
    Ok(Some(MakeTlsConnector::new(connector)))
}

pub fn pg_error(c: &ConnConfig, msg: String) -> String {
    let hint = if msg.contains("os error 65") || msg.contains("No route to host") {
        if cfg!(target_os = "macos") {
            "\n\nKemungkinan besar diblokir izin macOS \"Local Network\". Buka System Settings → Privacy & Security → \
             Local Network, aktifkan \"TautDB\", lalu tutup & buka ulang aplikasi."
        } else {
            "\n\nPastikan alamat IP/port benar dan tidak diblokir firewall (Windows Firewall / antivirus) atau VPN."
        }
    } else if msg.contains("os error 61") || msg.contains("Connection refused") {
        "\n\nServer terjangkau tetapi port ditolak: pastikan PostgreSQL berjalan di port tersebut dan `listen_addresses` tidak hanya localhost."
    } else if msg.contains("password authentication failed") || msg.contains("authentication failed") {
        "\n\nUser/password ditolak oleh server PostgreSQL (periksa user, password, dan `pg_hba.conf`)."
    } else if msg.contains("does not exist") && msg.contains("database") {
        "\n\nDatabase yang dituju tidak ditemukan. Isi kolom \"Database default\" dengan nama database yang valid (mis. `postgres`)."
    } else if msg.contains("certificate") || msg.contains("SSL") || msg.contains("TLS") || msg.contains("trust") {
        "\n\nVerifikasi sertifikat TLS gagal. Bila server memakai sertifikat internal (self-signed), isi file CA-nya atau pilih mode \"verifikasi CA\"."
    } else if msg.contains("timed out") || msg.contains("os error 60") {
        "\n\nWaktu habis: periksa IP/port, firewall server, atau VPN."
    } else {
        ""
    };
    let ssh_note = if c.ssh_enabled {
        format!(" (via SSH {}@{}:{})", c.ssh_user.trim(), c.ssh_host.trim(), c.ssh_effective_port())
    } else {
        String::new()
    };
    format!("Gagal konek ke PostgreSQL {}:{}{ssh_note} — {msg}{hint}", c.host, c.effective_port())
}

/// Dua koneksi menuju database yang sama di server yang sama, walau profil, host, atau port-nya berbeda.
/// Waktu mulai postmaster (mikrodetik) mengenali server; port tidak dipakai karena kosong lewat socket Unix.
pub fn same_database(a: &mut Client, b: &mut Client) -> Result<bool, String> {
    let q = "SELECT current_database()::text || '|' || extract(epoch FROM pg_postmaster_start_time())::text";
    let x: String = a.query_one(q, &[]).map_err(pg_err)?.get(0);
    let y: String = b.query_one(q, &[]).map_err(pg_err)?.get(0);
    Ok(x == y)
}

pub fn connect(c: &ConnConfig) -> Result<Client, String> {
    connect_inner(c, None)
}

pub fn connect_with_notices(c: &ConnConfig, notices: std::sync::Arc<std::sync::Mutex<Vec<String>>>) -> Result<Client, String> {
    connect_inner(c, Some(notices))
}

fn connect_inner(c: &ConnConfig, notices: Option<std::sync::Arc<std::sync::Mutex<Vec<String>>>>) -> Result<Client, String> {
    let eff = crate::ssh::resolve_endpoint(c)?;
    let mut cfg = build_pg_config(&eff);
    if let Some(buf) = notices {
        cfg.notice_callback(move |n| {
            const MAX: usize = 500;
            let mut list = buf.lock().unwrap_or_else(|e| e.into_inner());
            if list.len() >= MAX {
                if list.len() == MAX {
                    list.push(format!("… (pesan server melebihi {MAX}; sisanya dipotong)"));
                }
                return;
            }
            let mut msg = format!("{}: {}", n.severity(), n.message());
            if let Some(d) = n.detail().filter(|s| !s.is_empty()) {
                msg.push_str(&format!("\n  DETAIL: {d}"));
            }
            if let Some(h) = n.hint().filter(|s| !s.is_empty()) {
                msg.push_str(&format!("\n  HINT: {h}"));
            }
            list.push(msg);
        });
    }
    let mut client = match build_tls(&eff)? {
        Some(tls) => cfg.connect(tls),
        None => cfg.connect(NoTls),
    }
    .map_err(|e| pg_error(c, e.to_string()))?;
    let _ = client.batch_execute("SET TIME ZONE 'UTC'");
    Ok(client)
}

pub fn cancel_query(c: &ConnConfig, token: &postgres::CancelToken) {
    if let Ok(tls) = build_tls(c) {
        match tls {
            Some(t) => {
                let _ = token.cancel_query(t);
            }
            None => {
                let _ = token.cancel_query(NoTls);
            }
        }
    }
}

pub(crate) fn pg_err(e: postgres::Error) -> String {
    if let Some(db) = e.as_db_error() {
        let mut s = format!("{} ({})", db.message(), db.code().code());
        if let Some(d) = db.detail().filter(|x| !x.is_empty()) {
            s.push_str(&format!(" — {d}"));
        }
        if let Some(h) = db.hint().filter(|x| !x.is_empty()) {
            s.push_str(&format!(" [Petunjuk: {h}]"));
        }
        s
    } else {
        e.to_string()
    }
}

pub fn parse_pg_version(v: &str) -> (u32, u32, u32) {
    let head = v.split_whitespace().next().unwrap_or(v);
    let nums: Vec<u32> =
        head.split(|c: char| !c.is_ascii_digit()).filter(|p| !p.is_empty()).take(3).filter_map(|p| p.parse().ok()).collect();
    (*nums.first().unwrap_or(&0), *nums.get(1).unwrap_or(&0), *nums.get(2).unwrap_or(&0))
}

pub fn tls_status(client: &mut Client) -> (String, String) {
    let row = client
        .query_opt("SELECT COALESCE(version, ''), COALESCE(cipher, '') FROM pg_stat_ssl WHERE pid = pg_backend_pid() AND ssl = true", &[]);
    match row {
        Ok(Some(r)) => (r.get::<_, String>(0), r.get::<_, String>(1)),
        _ => (String::new(), String::new()),
    }
}

pub fn server_info(client: &mut Client) -> Result<ServerInfo, String> {
    let row = client
        .query_one(
            "SELECT version(), current_setting('server_version'), current_user::text, \
             current_setting('server_encoding'), \
             COALESCE((SELECT datcollate::text FROM pg_database WHERE datname = current_database()), '')",
            &[],
        )
        .map_err(pg_err)?;
    let full_ver: String = row.get(0);
    let short_ver: String = row.get(1);
    let (major, minor, patch) = parse_pg_version(&short_ver);
    Ok(ServerInfo {
        engine: "postgres".into(),
        version: short_ver,
        comment: full_ver,
        is_mariadb: false,
        major,
        minor,
        patch,
        sql_mode: String::new(),
        current_user: row.get(2),
        charset: row.get(3),
        collation: row.get(4),
    })
}

/// Mengembalikan daftar schema user pada database yang sedang terhubung.
pub fn databases(client: &mut Client) -> Result<Vec<String>, String> {
    let rows = client
        .query(
            "SELECT schema_name::text FROM information_schema.schemata \
             WHERE schema_name NOT LIKE 'pg_%' AND schema_name <> 'information_schema' \
             ORDER BY CASE WHEN schema_name = 'public' THEN 0 ELSE 1 END, schema_name",
            &[],
        )
        .map_err(pg_err)?;
    Ok(rows.into_iter().map(|r| r.get(0)).collect())
}

pub fn test_connection(c: &ConnConfig) -> Result<JsonValue, String> {
    let t0 = Instant::now();
    let mut client = connect(c)?;
    let latency = t0.elapsed().as_millis();
    let info = server_info(&mut client)?;
    let schemas = databases(&mut client)?;
    let pg_dbs: Vec<String> = client
        .query("SELECT datname::text FROM pg_database WHERE NOT datistemplate ORDER BY datname", &[])
        .map(|rows| rows.into_iter().map(|r| r.get(0)).collect())
        .unwrap_or_default();
    let (tls_version, tls_cipher) = tls_status(&mut client);
    let life = lifecycle::assess_for_engine(Engine::Postgres, info.major, info.minor);
    Ok(json!({
        "info": info,
        "lifecycle": life,
        "capabilities": Engine::Postgres.capabilities(),
        "databases": schemas,
        "pg_databases": pg_dbs,
        "grants": Vec::<String>::new(),
        "latency_ms": latency,
        "tls_mode": c.tls_effective(),
        "tls_version": tls_version,
        "tls_cipher": tls_cipher,
    }))
}

pub fn tables(client: &mut Client, schema: &str) -> Result<Vec<TableInfo>, String> {
    let rows = client
        .query(
            "SELECT c.relname::text, \
             CASE WHEN c.relkind IN ('v', 'm') THEN 'VIEW' ELSE 'BASE TABLE' END, \
             GREATEST(c.reltuples::bigint, 0)::bigint, \
             COALESCE(pg_total_relation_size(c.oid), 0)::bigint, \
             COALESCE(obj_description(c.oid, 'pg_class'), '') \
             FROM pg_class c \
             JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND c.relkind IN ('r', 'p', 'v', 'm') \
             ORDER BY c.relname",
            &[&schema],
        )
        .map_err(pg_err)?;
    Ok(rows
        .into_iter()
        .map(|r| {
            let rows_est: i64 = r.get(2);
            let size_b: i64 = r.get(3);
            TableInfo {
                name: r.get(0),
                table_type: r.get(1),
                engine: "PostgreSQL".into(),
                rows_estimate: rows_est.max(0) as u64,
                size_bytes: size_b.max(0) as u64,
                collation: String::new(),
                row_format: r.get(4),
            }
        })
        .collect())
}

pub fn columns(client: &mut Client, schema: &str, table: &str) -> Result<Vec<ColInfo>, String> {
    let rows = client
        .query(
            "SELECT a.attname::text, \
             format_type(a.atttypid, a.atttypmod) AS col_type, \
             t.typname::text AS udt_name, \
             NOT a.attnotnull AS is_nullable, \
             EXISTS ( \
               SELECT 1 FROM pg_index i \
               WHERE i.indrelid = c.oid AND i.indisprimary AND a.attnum = ANY(i.indkey) \
             ) AS is_pk, \
             pg_get_expr(d.adbin, d.adrelid) AS col_default, \
             a.attidentity::text, \
             a.attgenerated::text, \
             ic.character_maximum_length::bigint \
             FROM pg_attribute a \
             JOIN pg_class c ON c.oid = a.attrelid \
             JOIN pg_namespace n ON n.oid = c.relnamespace \
             JOIN pg_type t ON t.oid = a.atttypid \
             LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
             LEFT JOIN information_schema.columns ic \
               ON ic.table_schema = n.nspname AND ic.table_name = c.relname AND ic.column_name = a.attname \
             WHERE n.nspname = $1 AND c.relname = $2 AND a.attnum > 0 AND NOT a.attisdropped \
             ORDER BY a.attnum",
            &[&schema, &table],
        )
        .map_err(pg_err)?;
    if rows.is_empty() {
        return Err(format!("Tabel {schema}.{table} tidak ditemukan atau tidak punya kolom."));
    }
    Ok(rows
        .into_iter()
        .map(|r| {
            let col_type: String = r.get(1);
            let udt_name: String = r.get(2);
            let nullable: bool = r.get(3);
            let is_pk: bool = r.get(4);
            let default: Option<String> = r.get(5);
            let identity: String = r.get(6);
            let generated: String = r.get(7);
            let max_len: Option<i64> = r.get(8);

            let is_seq = default.as_deref().map(|d| d.contains("nextval(")).unwrap_or(false) || !identity.trim().is_empty();
            let mut extra_parts = Vec::new();
            if is_seq {
                extra_parts.push("auto_increment");
            }
            if !generated.trim().is_empty() {
                extra_parts.push("GENERATED");
            }
            let data_type = udt_name.to_lowercase();
            ColInfo {
                name: r.get(0),
                class: db::classify(&col_type).to_string(),
                col_type,
                data_type,
                nullable,
                key: if is_pk { "PRI".into() } else { String::new() },
                default,
                extra: extra_parts.join(" "),
                max_len: max_len.and_then(|v| (v >= 0).then_some(v as u64)),
            }
        })
        .collect())
}

pub fn primary_key(client: &mut Client, schema: &str, table: &str) -> Result<Vec<String>, String> {
    let rows = client
        .query(
            "SELECT a.attname::text \
             FROM pg_index i \
             JOIN pg_class c ON c.oid = i.indrelid \
             JOIN pg_namespace n ON n.oid = c.relnamespace \
             JOIN unnest(i.indkey) WITH ORDINALITY AS k(attnum, ord) ON true \
             JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum = k.attnum \
             WHERE n.nspname = $1 AND c.relname = $2 AND i.indisprimary \
             ORDER BY k.ord",
            &[&schema, &table],
        )
        .map_err(pg_err)?;
    Ok(rows.into_iter().map(|r| r.get(0)).collect())
}

pub fn table_key(client: &mut Client, schema: &str, table: &str) -> Result<Vec<String>, String> {
    let pk = primary_key(client, schema, table)?;
    if !pk.is_empty() {
        return Ok(pk);
    }
    let cols = columns(client, schema, table)?;
    let rows = client
        .query(
            "SELECT ic.relname::text, array_agg(a.attname::text ORDER BY k.ord) \
             FROM pg_index i \
             JOIN pg_class c ON c.oid = i.indrelid \
             JOIN pg_class ic ON ic.oid = i.indexrelid \
             JOIN pg_namespace n ON n.oid = c.relnamespace \
             JOIN unnest(i.indkey) WITH ORDINALITY AS k(attnum, ord) ON true \
             JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum = k.attnum \
             WHERE n.nspname = $1 AND c.relname = $2 AND i.indisunique AND NOT i.indisprimary \
               AND array_position(i.indkey, 0::smallint) IS NULL \
             GROUP BY ic.relname ORDER BY ic.relname",
            &[&schema, &table],
        )
        .map_err(pg_err)?;
    for r in rows {
        let ucols: Vec<String> = r.get(1);
        if !ucols.is_empty() && ucols.iter().all(|uc| cols.iter().any(|c| c.name == *uc && !c.nullable)) {
            return Ok(ucols);
        }
    }
    Err(tr!(
        "Tabel {schema}.{table} tidak punya PRIMARY KEY / UNIQUE NOT NULL — baris tidak bisa diidentifikasi dengan aman.",
        "Table {schema}.{table} has no PRIMARY KEY / UNIQUE NOT NULL — rows cannot be identified safely."
    ))
}

pub fn show_create(client: &mut Client, schema: &str, table: &str) -> Result<String, String> {
    let row = client
        .query_opt(
            "SELECT c.relkind::text, pg_get_viewdef(c.oid, true) \
             FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND c.relname = $2",
            &[&schema, &table],
        )
        .map_err(pg_err)?
        .ok_or_else(|| format!("Objek {schema}.{table} tidak ditemukan."))?;
    let relkind: String = row.get(0);
    if relkind == "v" || relkind == "m" {
        let def: Option<String> = row.get(1);
        let kw = if relkind == "m" { "MATERIALIZED VIEW" } else { "VIEW" };
        return Ok(format!("CREATE {kw} {} AS\n{}", Engine::Postgres.fq(schema, table), def.unwrap_or_default()));
    }
    let cols = columns(client, schema, table)?;
    let pk = primary_key(client, schema, table)?;
    let mut lines: Vec<String> = cols
        .iter()
        .map(|c| {
            let mut s = format!("  {} {}", Engine::Postgres.quote_ident(&c.name), c.col_type);
            if !c.nullable {
                s.push_str(" NOT NULL");
            }
            if let Some(def) = &c.default {
                s.push_str(&format!(" DEFAULT {def}"));
            }
            s
        })
        .collect();
    if !pk.is_empty() {
        let pk_cols = pk.iter().map(|p| Engine::Postgres.quote_ident(p)).collect::<Vec<_>>().join(", ");
        lines.push(format!("  PRIMARY KEY ({pk_cols})"));
    }
    let mut ddl = format!("CREATE TABLE {} (\n{}\n);", Engine::Postgres.fq(schema, table), lines.join(",\n"));
    let idx_rows = client
        .query(
            "SELECT pg_get_indexdef(i.indexrelid) \
             FROM pg_index i \
             JOIN pg_class c ON c.oid = i.indrelid \
             JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND c.relname = $2 AND NOT i.indisprimary \
             ORDER BY i.indexrelid",
            &[&schema, &table],
        )
        .unwrap_or_default();
    for r in idx_rows {
        let def: String = r.get(0);
        ddl.push_str(&format!("\n{def};"));
    }
    Ok(ddl)
}

pub(crate) fn count_rows(client: &mut Client, schema: &str, table: &str) -> Result<u64, String> {
    let sql = format!("SELECT COUNT(*)::bigint FROM {}", Engine::Postgres.fq(schema, table));
    let n: i64 = client.query_one(&sql, &[]).map_err(pg_err)?.get(0);
    Ok(n.max(0) as u64)
}

/// Majukan sequence identity/serial tabel ke `max(kolom) + 1` setelah baris disalin dengan id eksplisit.
/// Tanpa ini, INSERT berikutnya tanpa id memakai nilai awal sequence dan gagal `duplicate key`.
/// Sequence tidak pernah dimundurkan (sequence yang belum dipakai mulai dari START-nya, bukan 1; increment negatif dibiarkan). Di dalam transaksi, kegagalan tidak membatalkan transaksi (SAVEPOINT).
/// Mengembalikan (kolom, nilai berikutnya) untuk tiap sequence yang diatur.
pub(crate) fn sync_identity_sequences(client: &mut Client, schema: &str, table: &str, in_tx: bool) -> Result<Vec<(String, i64)>, String> {
    let tbl = Engine::Postgres.fq(schema, table);
    let seqs = client
        .query(
            "SELECT a.attname::text, pg_get_serial_sequence($1::text, a.attname::text) \
             FROM pg_attribute a WHERE a.attrelid = $1::text::regclass AND a.attnum > 0 AND NOT a.attisdropped",
            &[&tbl],
        )
        .map_err(pg_err)?;
    let mut done = Vec::new();
    for r in &seqs {
        let (col, seq): (String, Option<String>) = (r.get(0), r.get(1));
        let Some(seq) = seq else { continue };
        let sql = format!(
            "SELECT setval($1::text::regclass, \
               CASE WHEN s.seqincrement > 0 THEN GREATEST(COALESCE((SELECT max({}) FROM {tbl}) + 1, n.nxt), n.nxt) ELSE n.nxt END, false) \
             FROM pg_sequence s, LATERAL (SELECT COALESCE(pg_sequence_last_value(s.seqrelid) + s.seqincrement, s.seqstart) AS nxt) n \
             WHERE s.seqrelid = $1::text::regclass",
            Engine::Postgres.quote_ident(&col)
        );
        if in_tx {
            client.batch_execute("SAVEPOINT ads_seq_sync").map_err(pg_err)?;
        }
        match client.query_one(&sql, &[&seq]) {
            Ok(row) => {
                if in_tx {
                    client.batch_execute("RELEASE SAVEPOINT ads_seq_sync").map_err(pg_err)?;
                }
                done.push((col, row.get::<_, i64>(0)));
            }
            Err(e) => {
                if in_tx {
                    let _ = client.batch_execute("ROLLBACK TO SAVEPOINT ads_seq_sync");
                }
                return Err(format!("kolom {col}: {}", pg_err(e)));
            }
        }
    }
    Ok(done)
}

pub(crate) fn table_kind(client: &mut Client, schema: &str, table: &str) -> Result<String, String> {
    let row = client
        .query_opt(
            "SELECT c.relkind::text FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = $1 AND c.relname = $2",
            &[&schema, &table],
        )
        .map_err(pg_err)?;
    Ok(match row.map(|r| r.get::<_, String>(0)).as_deref() {
        Some("v") | Some("m") => "VIEW".into(),
        _ => "PostgreSQL".into(),
    })
}

pub(crate) fn single_unique(client: &mut Client, schema: &str, table: &str, col: &str) -> Result<bool, String> {
    let ok: bool = client
        .query_one(
            "SELECT EXISTS ( \
               SELECT 1 FROM pg_index i \
               JOIN pg_class c ON c.oid = i.indrelid \
               JOIN pg_namespace n ON n.oid = c.relnamespace \
               WHERE n.nspname = $1 AND c.relname = $2 AND i.indisunique \
                 AND (SELECT COUNT(*) FROM unnest(i.indkey)) = 1 \
                 AND EXISTS ( \
                   SELECT 1 FROM pg_attribute a \
                   WHERE a.attrelid = c.oid AND a.attname = $3 \
                     AND a.attnum = ANY(i.indkey) AND NOT a.attisdropped \
                 ) \
             )",
            &[&schema, &table, &col],
        )
        .map_err(pg_err)?
        .get(0);
    Ok(ok)
}

pub(crate) fn distinct_values(
    cfg: &ConnConfig,
    schema: &str,
    table: &str,
    column: &str,
    limit: usize,
) -> Result<transfer::DistinctValues, String> {
    let limit = limit.clamp(1, 1000);
    let mut client = connect(cfg)?;
    if !columns(&mut client, schema, table)?.iter().any(|c| c.name == column) {
        return Err(format!("Kolom '{column}' tidak ada di {schema}.{table}."));
    }
    let col_q = Engine::Postgres.quote_ident(column);
    let tbl_fq = Engine::Postgres.fq(schema, table);
    let rows = client
        .query(
            &format!("SELECT CAST({col_q} AS TEXT) AS v, COUNT(*)::bigint AS n FROM {tbl_fq} GROUP BY 1 ORDER BY 2 DESC, 1 LIMIT $1"),
            &[&((limit + 1) as i64)],
        )
        .map_err(pg_err)?;
    let mut values: Vec<transfer::DistinctValue> = rows
        .into_iter()
        .map(|r| {
            let v: Option<String> = r.get(0);
            let n: i64 = r.get(1);
            transfer::DistinctValue { value: v, count: n.max(0) as u64 }
        })
        .collect();
    let truncated = values.len() > limit;
    values.truncate(limit);
    Ok(transfer::DistinctValues { values, truncated })
}

pub fn server_detail(c: &ConnConfig) -> Result<ServerDetail, String> {
    let mut client = connect(c)?;
    let info = server_info(&mut client)?;
    let life = lifecycle::assess_for_engine(Engine::Postgres, info.major, info.minor);

    let uptime_s: i64 = client
        .query_one("SELECT COALESCE(EXTRACT(EPOCH FROM now() - pg_postmaster_start_time())::bigint, 0)", &[])
        .map(|r| r.get(0))
        .unwrap_or(0);
    let threads_connected: i64 = client.query_one("SELECT COUNT(*)::bigint FROM pg_stat_activity", &[]).map(|r| r.get(0)).unwrap_or(0);

    let mut variables: BTreeMap<String, String> = BTreeMap::new();
    if let Ok(rows) = client.query(
        "SELECT name, setting || COALESCE(' ' || unit, '') FROM pg_settings \
         WHERE name IN ('max_connections','shared_buffers','work_mem','maintenance_work_mem',\
         'server_encoding','TimeZone','ssl','data_directory','wal_level','listen_addresses') ORDER BY name",
        &[],
    ) {
        for r in rows {
            variables.insert(r.get::<_, String>(0), r.get::<_, String>(1).trim().to_string());
        }
    }

    let mut dbs: BTreeMap<String, DbStat> = BTreeMap::new();
    for s in databases(&mut client)? {
        dbs.insert(s.clone(), DbStat { name: s, charset: info.charset.clone(), collation: info.collation.clone(), ..Default::default() });
    }
    let stats_rows = client
        .query(
            "SELECT n.nspname::text, \
             COUNT(*) FILTER (WHERE c.relkind IN ('r','p'))::bigint, \
             COUNT(*) FILTER (WHERE c.relkind IN ('v','m'))::bigint, \
             COALESCE(SUM(CASE WHEN c.relkind IN ('r','p') THEN pg_total_relation_size(c.oid) ELSE 0 END), 0)::bigint, \
             COALESCE(SUM(CASE WHEN c.relkind IN ('r','p') THEN GREATEST(c.reltuples::bigint, 0) ELSE 0 END), 0)::bigint \
             FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname NOT LIKE 'pg_%' AND n.nspname <> 'information_schema' AND c.relkind IN ('r','p','v','m') \
             GROUP BY n.nspname",
            &[],
        )
        .unwrap_or_default();
    for r in stats_rows {
        let name: String = r.get(0);
        if let Some(d) = dbs.get_mut(&name) {
            d.tables = r.get::<_, i64>(1).max(0) as u64;
            d.views = r.get::<_, i64>(2).max(0) as u64;
            d.size_bytes = r.get::<_, i64>(3).max(0) as u64;
            d.rows_estimate = r.get::<_, i64>(4).max(0) as u64;
        }
    }

    let databases: Vec<DbStat> = dbs.into_values().collect();
    let total_size: u64 = databases.iter().map(|d| d.size_bytes).sum();
    let total_tables: u64 = databases.iter().map(|d| d.tables).sum();
    let mut findings = Vec::new();
    let mut upgrade_needed = false;
    let mut upgrade_steps = Vec::new();
    if let Some(ref l) = life {
        let lvl = match l.status.as_str() {
            "kritis" => "error",
            "segera" => "warn",
            _ => "info",
        };
        findings.push(Issue::new(lvl, "versi", &info.version, l.headline.clone()));
        upgrade_needed = matches!(l.status.as_str(), "kritis" | "segera");
        upgrade_steps.push(if l.status == "terbaru" {
            format!("Server PostgreSQL {} sudah di versi yang didukung.", info.major)
        } else {
            format!("Rekomendasi upgrade mayor ke PostgreSQL {} menggunakan `pg_upgrade` atau `pg_dump`/`pg_restore`.", l.recommended)
        });
    }
    Ok(ServerDetail {
        info,
        lifecycle: life,
        upgrade_needed,
        uptime_s: uptime_s.max(0) as u64,
        threads_connected: threads_connected.max(0) as u64,
        variables,
        databases,
        engines: vec![("PostgreSQL".into(), total_tables)],
        total_size,
        total_tables,
        findings,
        upgrade_steps,
    })
}

pub(crate) fn format_pg_cell(raw: Option<&str>, max_chars: usize) -> (Option<String>, bool) {
    let Some(s) = raw else { return (None, true) };
    let count = s.chars().count();
    if count > max_chars {
        (Some(format!("{}… ({} karakter)", s.chars().take(max_chars).collect::<String>(), count)), false)
    } else {
        (Some(s.to_string()), true)
    }
}

pub fn table_edit_info(client: &mut Client, schema: &str, table: &str, col_infos: &[ColInfo]) -> Result<EditInfo, String> {
    let relkind: Option<String> = client
        .query_opt(
            "SELECT c.relkind::text FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = $1 AND c.relname = $2",
            &[&schema, &table],
        )
        .map_err(pg_err)?
        .map(|r| r.get(0));
    if !matches!(relkind.as_deref(), Some("r") | Some("p")) {
        return Err(tr!("Hanya baca: hasil bukan tabel dasar ({table}).", "Read-only: the result is not a base table ({table})."));
    }
    let key = table_key(client, schema, table).map_err(|e| tr!("Hanya baca: {e}", "Read-only: {e}"))?;
    let mut key_idx = Vec::new();
    for k in &key {
        let pos = col_infos.iter().position(|c| c.name == *k);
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
    Ok(EditInfo { schema: schema.to_string(), table: table.to_string(), key, key_idx, columns: edit_cols, engine: "PostgreSQL".into() })
}

pub fn table_data_on_client(client: &mut Client, c: &ConnConfig, req: &TableDataReq) -> Result<DataPage, String> {
    let limit = req.limit.clamp(1, 1000);
    let col_infos = columns(client, &req.db_name, &req.table)?;
    let (where_sql, order_sql) = build_data_clauses_for(Engine::Postgres, &col_infos, req)?;
    let cols: Vec<String> = col_infos.iter().map(|c| c.name.clone()).collect();
    let table_fq = Engine::Postgres.fq(&req.db_name, &req.table);

    let total_filtered = if where_sql.is_empty() {
        None
    } else {
        let cnt: i64 = client.query_one(&format!("SELECT COUNT(*)::bigint FROM {table_fq}{where_sql}"), &[]).map_err(pg_err)?.get(0);
        Some(cnt.max(0) as u64)
    };

    let select = cols.iter().map(|c| Engine::Postgres.quote_ident(c)).collect::<Vec<_>>().join(", ");
    let sql = format!("SELECT {select} FROM {table_fq}{where_sql}{order_sql} LIMIT {} OFFSET {}", limit + 1, req.offset);
    let msgs = client.simple_query(&sql).map_err(pg_err)?;
    let mut rows: Vec<Vec<Option<String>>> = Vec::new();
    let mut locked_cells: Vec<(usize, usize)> = Vec::new();
    for m in msgs {
        if let SimpleQueryMessage::Row(r) = m {
            let ri = rows.len();
            if ri < limit as usize {
                let mut row_vals = Vec::with_capacity(r.len());
                for i in 0..r.len() {
                    let (s, ok) = format_pg_cell(r.get(i), 20000);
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
    }
    let has_more = rows.len() as u64 > limit;
    rows.truncate(limit as usize);
    let (edit, edit_reason) = if c.read_only {
        (None, Some(tr!("Hanya baca: koneksi dalam mode Hanya-Baca (Read-Only).", "Read-only: the connection is in Read-Only mode.")))
    } else {
        match table_edit_info(client, &req.db_name, &req.table, &col_infos) {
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
    let mut client = connect(c)?;
    table_data_on_client(&mut client, c, req)
}

fn pg_col_meta(client: &mut Client, stmt_sql: &str) -> Vec<ColMeta> {
    let Ok(st) = client.prepare(stmt_sql) else { return Vec::new() };
    let mut out = Vec::with_capacity(st.columns().len());
    for col in st.columns() {
        let mut meta = ColMeta { name: col.name().to_string(), ..Default::default() };
        if let (Some(oid), Some(attnum)) = (col.table_oid(), col.column_id()) {
            if attnum > 0 {
                if let Ok(Some(r)) = client.query_opt(
                    "SELECT n.nspname::text, c.relname::text, a.attname::text, (t.typname = 'bytea') \
                     FROM pg_class c \
                     JOIN pg_namespace n ON n.oid = c.relnamespace \
                     JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum = $2 \
                     JOIN pg_type t ON t.oid = a.atttypid \
                     WHERE c.oid = $1",
                    &[&oid, &attnum],
                ) {
                    meta.schema = r.get(0);
                    meta.table = r.get(1);
                    meta.name = r.get(2);
                    meta.binary = r.get(3);
                }
            }
        }
        out.push(meta);
    }
    out
}

fn pg_edit_info(client: &mut Client, stmt: &str, cur_schema: &str, meta: &[ColMeta]) -> Result<EditInfo, String> {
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
        ("STRING_AGG", tr!("berisi fungsi agregat", "contains an aggregate function")),
        ("ARRAY_AGG", tr!("berisi fungsi agregat", "contains an aggregate function")),
    ] {
        if words.iter().any(|x| x == w) {
            return Err(tr!("Hanya baca: {why}.", "Read-only: {why}."));
        }
    }
    if words.iter().any(|w| w == "JOIN") {
        return Err(tr!("Hanya baca: query memakai JOIN.", "Read-only: the query uses JOIN."));
    }
    crate::grid::check_row_source(stmt, Engine::Postgres)?;
    let mut tables: Vec<(String, String)> = meta
        .iter()
        .filter(|m| !m.table.is_empty())
        .map(|m| (if m.schema.is_empty() { cur_schema.to_string() } else { m.schema.clone() }, m.table.clone()))
        .collect();
    tables.sort();
    tables.dedup();
    let (schema, table) = match tables.as_slice() {
        [] => return Err(tr!("Hanya baca: hasil tidak berasal dari tabel.", "Read-only: the result does not come from a table.")),
        [one] => one.clone(),
        _ => {
            return Err(tr!(
                "Hanya baca: hasil berasal dari lebih dari satu tabel.",
                "Read-only: the result comes from more than one table."
            ))
        }
    };
    let relkind: Option<String> = client
        .query_opt(
            "SELECT c.relkind::text FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = $1 AND c.relname = $2",
            &[&schema, &table],
        )
        .map_err(pg_err)?
        .map(|r| r.get(0));
    if !matches!(relkind.as_deref(), Some("r") | Some("p")) {
        return Err(tr!("Hanya baca: hasil bukan tabel dasar ({table}).", "Read-only: the result is not a base table ({table})."));
    }
    let key = table_key(client, &schema, &table).map_err(|e| tr!("Hanya baca: {e}", "Read-only: {e}"))?;
    let tcols = columns(client, &schema, &table)?;
    let mut key_idx = Vec::new();
    for k in &key {
        let pos = meta.iter().position(|m| m.table == table && m.name == *k);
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
            let tc = if m.table == table { tcols.iter().find(|c| c.name == m.name) } else { None };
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
                    } else if m.binary || tc.class == "bin" {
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
    Ok(EditInfo { schema, table, key, key_idx, columns: edit_cols, engine: "PostgreSQL".into() })
}

pub fn exec_query_session(
    client: &mut Client,
    cur_db: &mut String,
    in_tx: &mut bool,
    spec: &RunSpec,
    stmts: &[String],
    plan: &[(String, query::Classified)],
    max_rows: usize,
) -> Result<RunResult, String> {
    let mode = spec.mode.as_str();
    let mut out = RunResult { plan: plan.to_vec(), ..Default::default() };
    let t0 = Instant::now();
    if !spec.db.is_empty() && spec.db != *cur_db {
        client.batch_execute(&format!("SET search_path TO {}", Engine::Postgres.quote_ident(&spec.db))).map_err(pg_err)?;
        *cur_db = spec.db.clone();
    }
    match mode {
        "read" => client.batch_execute("BEGIN TRANSACTION READ ONLY").map_err(pg_err)?,
        "tx" if !*in_tx => {
            client.batch_execute("BEGIN").map_err(pg_err)?;
            *in_tx = true;
        }
        _ => {}
    }

    let stop = spec.stop_on_error.unwrap_or(true);
    let mut run_err: Option<String> = None;
    for (i, s) in stmts.iter().enumerate() {
        let mut r =
            StmtResult { index: i, sql: query::preview(s), kind: plan[i].1.kind.clone(), full_sql: s.clone(), ..Default::default() };
        let st = Instant::now();
        if mode == "tx" {
            let _ = client.batch_execute("SAVEPOINT __ads_stmt");
        }
        let is_select = plan[i].1.kind == "read" && s.trim_start().to_ascii_uppercase().starts_with("SELECT");
        let meta = if is_select { pg_col_meta(client, s) } else { Vec::new() };
        match client.simple_query(s) {
            Err(e) => {
                r.error = Some(e.to_string());
                if mode == "tx" {
                    let _ = client.batch_execute("ROLLBACK TO SAVEPOINT __ads_stmt");
                }
            }
            Ok(msgs) => {
                if mode == "tx" {
                    let _ = client.batch_execute("RELEASE SAVEPOINT __ads_stmt");
                }
                let offset = if stmts.len() == 1 { spec.offset } else { 0 };
                let mut cur_cols: Vec<String> = Vec::new();
                let mut cur_rows: Vec<Vec<Option<String>>> = Vec::new();
                let mut cur_locked: Vec<(usize, usize)> = Vec::new();
                let mut cur_total: u64 = 0;

                let flush_set = |cols: &mut Vec<String>,
                                 rows: &mut Vec<Vec<Option<String>>>,
                                 locked: &mut Vec<(usize, usize)>,
                                 total: &mut u64,
                                 r: &mut StmtResult,
                                 meta: &[ColMeta]| {
                    if cols.is_empty() {
                        return;
                    }
                    let c = std::mem::take(cols);
                    let rw = std::mem::take(rows);
                    let lk = std::mem::take(locked);
                    let tot = std::mem::take(total);
                    if r.columns.is_empty() {
                        r.columns = c;
                        r.rows = rw;
                        r.col_meta = meta.to_vec();
                        r.locked_cells = lk;
                        r.total_rows = tot;
                        r.truncated = tot as usize > offset + max_rows;
                        r.offset = offset;
                    } else if r.extra_sets.len() < 50 {
                        r.extra_sets.push(ResultSet { columns: c, rows: rw, truncated: tot as usize > offset + max_rows, total_rows: tot });
                    } else {
                        r.sets_omitted += 1;
                    }
                };

                for m in msgs {
                    match m {
                        SimpleQueryMessage::RowDescription(cols) => {
                            flush_set(&mut cur_cols, &mut cur_rows, &mut cur_locked, &mut cur_total, &mut r, &meta);
                            cur_cols = cols.iter().map(|c| c.name().to_string()).collect();
                        }
                        SimpleQueryMessage::Row(row) => {
                            if cur_cols.is_empty() {
                                cur_cols = row.columns().iter().map(|c| c.name().to_string()).collect();
                            }
                            cur_total += 1;
                            if cur_total as usize > offset && cur_rows.len() < max_rows {
                                let ri = cur_rows.len();
                                let formatted: Vec<Option<String>> = (0..row.len())
                                    .map(|ci| {
                                        let (v, whole) = format_pg_cell(row.get(ci), 20_000);
                                        if !whole || meta.get(ci).map(|x| x.binary).unwrap_or(false) {
                                            cur_locked.push((ri, ci));
                                        }
                                        v
                                    })
                                    .collect();
                                cur_rows.push(formatted);
                            }
                        }
                        SimpleQueryMessage::CommandComplete(n) => {
                            r.affected += n;
                            flush_set(&mut cur_cols, &mut cur_rows, &mut cur_locked, &mut cur_total, &mut r, &meta);
                        }
                        _ => {}
                    }
                }
                flush_set(&mut cur_cols, &mut cur_rows, &mut cur_locked, &mut cur_total, &mut r, &meta);
            }
        }
        r.ms = st.elapsed().as_millis();
        if r.error.is_none() && !r.columns.is_empty() && !r.col_meta.is_empty() {
            let schema_hint = if cur_db.is_empty() { "public" } else { cur_db.as_str() };
            match pg_edit_info(client, s, schema_hint, &r.col_meta) {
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
        if let Err(e) = client.batch_execute("ROLLBACK") {
            run_err = Some(e.to_string());
        }
    }
    out.total_ms = t0.elapsed().as_millis();
    out.in_tx = *in_tx;
    if let Some(e) = run_err {
        return Err(e);
    }
    Ok(out)
}

pub fn grid_apply(cfg: &ConnConfig, spec: &GridSpec) -> Result<GridResult, String> {
    if spec.changes.is_empty() {
        return Err("Tidak ada perubahan.".into());
    }
    if let Some(sess) = spec.session.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        return crate::query::with_open_tx(sess, &spec.conn_id, |sc| match sc {
            crate::query::SessionConn::Postgres(client) => grid_apply_on_client(client, spec, true),
            _ => Err("Sesi transaksi terbuka tidak cocok dengan koneksi PostgreSQL.".into()),
        });
    }
    let mut client = connect(cfg)?;
    grid_apply_on_client(&mut client, spec, false)
}

fn grid_apply_on_client(client: &mut Client, spec: &GridSpec, in_open_tx: bool) -> Result<GridResult, String> {
    let key = table_key(client, &spec.schema, &spec.table)?;
    if key != spec.key {
        return Err("Kunci tabel berubah sejak data dimuat. Jalankan ulang query.".into());
    }
    let cols = columns(client, &spec.schema, &spec.table)?;
    let col = |n: &str| cols.iter().find(|c| c.name == n).ok_or_else(|| format!("Kolom \"{n}\" tidak ada di tabel {}.", spec.table));
    let target = Engine::Postgres.fq(&spec.schema, &spec.table);
    let show = |v: &Option<String>| v.as_ref().map(|s| Engine::Postgres.quote_lit(s)).unwrap_or_else(|| "NULL".into());

    struct PgStmt {
        sql: String,
        params: Vec<Option<String>>,
        display: String,
    }
    let mut stmts: Vec<PgStmt> = Vec::new();
    let (mut nu, mut ni, mut nd) = (0, 0, 0);

    for ch in &spec.changes {
        let mut params: Vec<Option<String>> = Vec::new();
        let mut disp_where = Vec::new();
        let mut next_param = |val: Option<String>, ty: &str| -> String {
            params.push(val);
            let idx = params.len();
            if ty.is_empty() {
                format!("${idx}")
            } else {
                format!("CAST(${idx}::text AS {ty})")
            }
        };
        let key_where = |kv: &[Option<String>],
                         next_p: &mut dyn FnMut(Option<String>, &str) -> String,
                         disp: &mut Vec<String>|
         -> Result<String, String> {
            if kv.len() != key.len() || kv.iter().any(|v| v.is_none()) {
                return Err("Nilai kunci baris tidak lengkap.".into());
            }
            let mut parts = Vec::new();
            for (k, v) in key.iter().zip(kv) {
                let c = col(k)?;
                let ph = next_p(v.clone(), &c.col_type);
                parts.push(format!("{} = {ph}", Engine::Postgres.quote_ident(k)));
                disp.push(format!("{} = {}", Engine::Postgres.quote_ident(k), show(v)));
            }
            Ok(parts.join(" AND "))
        };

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
                    let ph = next_param(v.clone(), &c.col_type);
                    sets.push(format!("{} = {ph}", Engine::Postgres.quote_ident(n)));
                    dsets.push(format!("{} = {}", Engine::Postgres.quote_ident(n), show(v)));
                }
                let w = key_where(&ch.key, &mut next_param, &mut disp_where)?;
                let mut extra = String::new();
                for (n, v) in &ch.orig {
                    let c = col(n)?;
                    if matches!(c.data_type.as_str(), "float4" | "float8" | "real" | "double precision") {
                        continue;
                    }
                    let ph = next_param(v.clone(), &c.col_type);
                    extra.push_str(&format!(" AND {}", Engine::Postgres.null_safe_eq(&Engine::Postgres.quote_ident(n), &ph)));
                }
                stmts.push(PgStmt {
                    sql: format!("UPDATE {target} SET {} WHERE {w}{extra}", sets.join(", ")),
                    params,
                    display: format!("UPDATE {target} SET {} WHERE {}", dsets.join(", "), disp_where.join(" AND ")),
                });
                nu += 1;
            }
            "insert" => {
                let mut names = Vec::new();
                let mut phs = Vec::new();
                let mut dvals = Vec::new();
                for (n, v) in &ch.set {
                    let c = col(n)?;
                    if c.is_generated() {
                        continue;
                    }
                    names.push(Engine::Postgres.quote_ident(n));
                    phs.push(next_param(v.clone(), &c.col_type));
                    dvals.push(show(v));
                }
                stmts.push(PgStmt {
                    sql: format!("INSERT INTO {target} ({}) VALUES ({})", names.join(", "), phs.join(", ")),
                    params,
                    display: format!("INSERT INTO {target} ({}) VALUES ({})", names.join(", "), dvals.join(", ")),
                });
                ni += 1;
            }
            "delete" => {
                let w = key_where(&ch.key, &mut next_param, &mut disp_where)?;
                stmts.push(PgStmt {
                    sql: format!("DELETE FROM {target} WHERE {w}"),
                    params,
                    display: format!("DELETE FROM {target} WHERE {}", disp_where.join(" AND ")),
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
        client.batch_execute("SAVEPOINT tautdb_grid").map_err(pg_err)?;
    } else {
        client.batch_execute("BEGIN").map_err(pg_err)?;
    }
    for (i, s) in stmts.iter().enumerate() {
        let refs: Vec<&(dyn ToSql + Sync)> = s.params.iter().map(|p| p as &(dyn ToSql + Sync)).collect();
        let fail = match client.execute(&s.sql, &refs) {
            Err(e) => Some(format!("Perubahan #{} gagal: {e}\n{}", i + 1, s.display)),
            Ok(aff) if aff != 1 => {
                Some(format!("Perubahan #{}: baris tidak ditemukan atau SUDAH DIUBAH orang lain sejak data dimuat.\n{}", i + 1, s.display))
            }
            Ok(_) => None,
        };
        if let Some(msg) = fail {
            if in_open_tx {
                let _ = client.batch_execute("ROLLBACK TO SAVEPOINT tautdb_grid; RELEASE SAVEPOINT tautdb_grid");
                return Err(format!("{msg}\n\nBatch perubahan ini dibatalkan (SAVEPOINT ROLLBACK); transaksi Anda tetap terbuka."));
            }
            let _ = client.batch_execute("ROLLBACK");
            return Err(format!("{msg}\n\nSemua perubahan dibatalkan (ROLLBACK) — data tetap seperti semula. Jalankan ulang query untuk memuat data terbaru."));
        }
        res.applied += 1;
    }
    if in_open_tx {
        client.batch_execute("RELEASE SAVEPOINT tautdb_grid").map_err(pg_err)?;
    } else {
        client.batch_execute("COMMIT").map_err(pg_err)?;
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
    let mut client = connect(cfg)?;
    let col_infos = columns(&mut client, &req.db_name, &req.table)?;
    let (filter_where, order_sql) = build_data_clauses_for(
        Engine::Postgres,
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
    let select = cols.iter().map(|c| Engine::Postgres.quote_ident(c)).collect::<Vec<_>>().join(", ");
    let table_fq = Engine::Postgres.fq(&req.db_name, &req.table);

    client.batch_execute("BEGIN TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY").map_err(pg_err)?;
    let total_i64: i64 = client.query_one(&format!("SELECT COUNT(*)::bigint FROM {table_fq}{where_sql}"), &[]).map_err(pg_err)?.get(0);
    let total = total_i64.max(0) as u64;
    progress(transfer::Progress {
        job: "export_tabular".into(),
        stage: "data".into(),
        done: 0,
        total,
        message: format!("Membaca {} baris dari {}…", total, req.table),
    });

    let mut rows: Vec<Vec<Option<String>>> = Vec::with_capacity((total as usize).min(100_000));
    let mut cancelled = false;
    let msgs = client.simple_query(&format!("SELECT {select} FROM {table_fq}{where_sql}{order_sql}")).map_err(pg_err)?;
    for m in msgs {
        if transfer::CANCEL.load(Ordering::SeqCst) {
            cancelled = true;
            break;
        }
        if let SimpleQueryMessage::Row(r) = m {
            rows.push((0..r.len()).map(|i| r.get(i).map(str::to_string)).collect());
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
    let _ = client.batch_execute("ROLLBACK");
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

    let mut client = connect(cfg)?;
    let tgt_cols = columns(&mut client, &req.db_name, &req.table)?;
    for m in &req.mappings {
        if !tgt_cols.iter().any(|c| c.name == m.target_col) {
            return Err(format!("Kolom tujuan '{}' tidak ditemukan di {}.{}", m.target_col, req.db_name, req.table));
        }
    }
    let pk = primary_key(&mut client, &req.db_name, &req.table)?;
    if write_mode == "UPSERT" && (pk.is_empty() || pk.iter().any(|k| !req.mappings.iter().any(|m| m.target_col == *k))) {
        return Err("Mode UPSERT di PostgreSQL memerlukan seluruh kolom PRIMARY KEY ikut dipetakan.".into());
    }

    if req.atomic {
        client.batch_execute("BEGIN").map_err(pg_err)?;
    }

    let cols: Vec<String> = req.mappings.iter().map(|m| m.target_col.clone()).collect();
    let col_types: Vec<String> =
        cols.iter().map(|name| tgt_cols.iter().find(|c| c.name == *name).map(|c| c.col_type.clone()).unwrap_or_default()).collect();
    let col_list = cols.iter().map(|c| Engine::Postgres.quote_ident(c)).collect::<Vec<_>>().join(", ");
    let target_fq = Engine::Postgres.fq(&req.db_name, &req.table);

    let build_sql = |n: usize| -> String {
        let mut idx = 0usize;
        let mut rows_sql = Vec::with_capacity(n);
        for _ in 0..n {
            let vals: Vec<String> = col_types
                .iter()
                .map(|ty| {
                    idx += 1;
                    if ty.is_empty() {
                        format!("${idx}")
                    } else {
                        format!("CAST(${idx}::text AS {ty})")
                    }
                })
                .collect();
            rows_sql.push(format!("({})", vals.join(", ")));
        }
        let mut s = format!("INSERT INTO {target_fq} ({col_list}) VALUES {}", rows_sql.join(", "));
        if write_mode == "INSERT_IGNORE" {
            s.push_str(" ON CONFLICT DO NOTHING");
        } else if write_mode == "UPSERT" {
            let pk_list = pk.iter().map(|k| Engine::Postgres.quote_ident(k)).collect::<Vec<_>>().join(", ");
            let upd = cols
                .iter()
                .filter(|c| !pk.contains(c))
                .map(|c| {
                    let qn = Engine::Postgres.quote_ident(c);
                    format!("{qn} = EXCLUDED.{qn}")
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

    let per_batch = req.batch_size.clamp(1, 5000).min((30000 / cols.len()).max(1));
    let total = data_rows.len();
    let mut rows_written = 0u64;
    let mut rows_skipped = 0u64;

    for (bi, chunk) in data_rows.chunks(per_batch).enumerate() {
        if transfer::CANCEL.load(Ordering::SeqCst) {
            let mut rolled = false;
            if req.atomic {
                let _ = client.batch_execute("ROLLBACK");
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

        let mut params: Vec<Option<String>> = Vec::with_capacity(chunk.len() * cols.len());
        for row in chunk {
            for m in &req.mappings {
                let raw = row.get(m.file_col).map(String::as_str).unwrap_or("");
                let s = if m.trim { raw.trim() } else { raw };
                if m.empty_as_null && s.is_empty() {
                    params.push(None);
                } else {
                    params.push(Some(s.to_string()));
                }
            }
        }
        let sql = build_sql(chunk.len());
        let refs: Vec<&(dyn ToSql + Sync)> = params.iter().map(|p| p as &(dyn ToSql + Sync)).collect();
        match client.execute(&sql, &refs) {
            Err(e) => {
                let mut rolled = false;
                if req.atomic {
                    let _ = client.batch_execute("ROLLBACK");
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
        client.batch_execute("COMMIT").map_err(pg_err)?;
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

    #[test]
    fn parses_pg_versions() {
        assert_eq!(parse_pg_version("16.4"), (16, 4, 0));
        assert_eq!(parse_pg_version("17.2.1"), (17, 2, 1));
        assert_eq!(parse_pg_version("17.2 (Ubuntu 17.2-1.pgdg24.04+1)"), (17, 2, 0));
    }

    #[test]
    fn pg_config_uses_default_db_and_port() {
        let c = ConnConfig { host: "127.0.0.1".into(), user: "postgres".into(), engine: "postgres".into(), ..Default::default() };
        assert_eq!(c.effective_port(), 5432);
        let pg_cfg = build_pg_config(&c);
        assert_eq!(pg_cfg.get_dbname(), Some("postgres"));
    }

    #[test]
    fn it_pg_full_flow() {
        let Ok(addr) = std::env::var("ADS_PG") else { return };
        let (host, port) = addr.split_once(':').expect("ADS_PG harus host:port");
        let pass = std::env::var("ADS_PW").unwrap_or_else(|_| "testpw".into());
        let db_name = std::env::var("ADS_PG_DB").unwrap_or_else(|_| "appdb".into());
        let cfg = ConnConfig {
            id: "pg_it".into(),
            name: "PG Integration".into(),
            engine: "postgres".into(),
            host: host.into(),
            port: port.parse().unwrap(),
            user: "postgres".into(),
            pass,
            default_db: db_name,
            ..Default::default()
        };
        {
            let mut reg = crate::store::TEST_CONNS.lock().unwrap_or_else(|e| e.into_inner());
            reg.retain(|c| c.id != cfg.id);
            reg.push(cfg.clone());
        }

        let mut client = connect(&cfg).expect("konek PostgreSQL");
        client
            .batch_execute(
                "DROP SCHEMA IF EXISTS sales CASCADE;
                 DROP VIEW IF EXISTS public.v_items;
                 DROP TABLE IF EXISTS public.items;
                 DROP TABLE IF EXISTS public.empty_tbl;
                 CREATE SCHEMA sales;
                 CREATE TABLE public.items (
                     id SERIAL PRIMARY KEY,
                     name VARCHAR(50) NOT NULL,
                     qty INTEGER,
                     price NUMERIC(12,2),
                     active BOOLEAN DEFAULT true,
                     created_date DATE,
                     updated_at TIMESTAMPTZ DEFAULT now(),
                     meta JSONB,
                     raw BYTEA,
                     total_val NUMERIC(12,2) GENERATED ALWAYS AS (qty * price) STORED
                 );
                 INSERT INTO public.items (name, qty, price, active, created_date, meta, raw) VALUES
                     ('Alpha', 2, 10.50, true, '2026-01-01', '{\"k\":1}'::jsonb, E'\\\\xDEADBEEF'),
                     ('Beta', 5, 20.00, false, NULL, NULL, NULL),
                     ('Gamma', 1, 99.95, true, '2026-06-15', '{\"tag\":\"ok\"}'::jsonb, NULL);
                 CREATE TABLE public.empty_tbl (id INT PRIMARY KEY, label TEXT);
                 CREATE VIEW public.v_items AS SELECT id, name, total_val FROM public.items;
                 CREATE TABLE sales.orders (id SERIAL PRIMARY KEY, item_name TEXT NOT NULL);
                 INSERT INTO sales.orders (item_name) VALUES ('Order #1');",
            )
            .expect("seed PostgreSQL");

        // 1. Metadata, test_connection, server_detail
        let tc = crate::driver::test_connection(&cfg).expect("test_connection");
        assert_eq!(tc["info"]["engine"], "postgres");
        assert!(tc["lifecycle"].is_object());
        let schemas = crate::driver::databases(&cfg).unwrap();
        assert!(schemas.contains(&"public".to_string()));
        assert!(schemas.contains(&"sales".to_string()));

        let tbls = crate::driver::tables(&cfg, "public").unwrap();
        assert!(tbls.iter().any(|t| t.name == "items" && t.table_type == "BASE TABLE"));
        assert!(tbls.iter().any(|t| t.name == "v_items" && t.table_type == "VIEW"));

        let cols = crate::driver::columns(&cfg, "public", "items").unwrap();
        let id_col = cols.iter().find(|c| c.name == "id").unwrap();
        assert_eq!(id_col.key, "PRI");
        assert!(id_col.is_auto_increment());
        let raw_col = cols.iter().find(|c| c.name == "raw").unwrap();
        assert_eq!(raw_col.class, "bin");
        let meta_col = cols.iter().find(|c| c.name == "meta").unwrap();
        assert_eq!(meta_col.class, "json");
        let gen_col = cols.iter().find(|c| c.name == "total_val").unwrap();
        assert!(gen_col.is_generated());

        let ddl = crate::driver::show_create(&cfg, "public", "items").unwrap();
        assert!(ddl.contains("CREATE TABLE \"public\".\"items\""));
        let objs = crate::objects::list(&cfg.id, "public").unwrap();
        assert!(objs.iter().any(|o| o.name == "v_items" && o.kind == "VIEW"));
        let v_ddl = crate::objects::ddl(&cfg.id, "public", "VIEW", "v_items").unwrap();
        assert!(v_ddl.contains("CREATE OR REPLACE VIEW \"public\".\"v_items\""), "{v_ddl}");

        let detail = server_detail(&cfg).unwrap();
        assert!(detail.lifecycle.is_some());
        assert!(detail.total_tables >= 3);

        // 2. Data Grid (sort, filter, pagination)
        let page = crate::designer::table_data_query(&TableDataReq {
            conn_id: cfg.id.clone(),
            db_name: "public".into(),
            table: "items".into(),
            limit: 2,
            sort_col: "qty".into(),
            sort_dir: "DESC".into(),
            filter_col: "created_date".into(),
            filter_op: "not_null".into(),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(page.total_filtered, Some(2));
        assert_eq!(page.rows.len(), 2);
        assert_eq!(page.rows[0][1].as_deref(), Some("Alpha"));

        // 3. Query Editor: read mode, 0-row SELECT headers, dollar-quoting, tx SAVEPOINT + rollback/commit
        let qr = query::run(&RunSpec {
            session: "pg_it_r".into(),
            conn_id: cfg.id.clone(),
            db: "public".into(),
            sql: "SELECT id, name, qty, price, active, created_date, meta, raw, total_val FROM public.items ORDER BY id;\n\
                  SELECT * FROM public.empty_tbl;\n\
                  SELECT $$a;b$$ AS txt;"
                .into(),
            mode: "read".into(),
            max_rows: 100,
            offset: 0,
            confirmed: false,
            stop_on_error: None,
        })
        .unwrap();
        assert_eq!(qr.results.len(), 3);
        assert_eq!(qr.results[0].rows.len(), 3);
        let edit = qr.results[0].edit.as_ref().expect("EditInfo PostgreSQL");
        assert_eq!(edit.engine, "PostgreSQL");
        assert!(!edit.columns[7].editable, "raw BYTEA harus non-editable");
        assert!(!edit.columns[8].editable, "total_val GENERATED harus non-editable");
        assert_eq!(qr.results[1].columns, vec!["id", "label"], "0-row SELECT harus tetap punya header kolom");
        assert_eq!(qr.results[2].rows[0][0].as_deref(), Some("a;b"));

        let blocked = query::run(&RunSpec {
            session: "pg_it_r".into(),
            conn_id: cfg.id.clone(),
            db: "public".into(),
            sql: "DELETE FROM public.items WHERE id = 1".into(),
            mode: "read".into(),
            max_rows: 100,
            offset: 0,
            confirmed: false,
            stop_on_error: None,
        })
        .unwrap();
        assert!(blocked.blocked.is_some());

        // Tx mode: insert + error (SAVEPOINT recovers) + rollback discards insert
        let tx_res = query::run(&RunSpec {
            session: "pg_it_tx".into(),
            conn_id: cfg.id.clone(),
            db: "public".into(),
            sql: "INSERT INTO public.items (name, qty, price) VALUES ('TempTx', 1, 1.00);\n\
                  SELECT * FROM public.nonexistent_table_xyz;\n\
                  SELECT COUNT(*) FROM public.items;"
                .into(),
            mode: "tx".into(),
            max_rows: 100,
            offset: 0,
            confirmed: true,
            stop_on_error: Some(false),
        })
        .unwrap();
        assert!(tx_res.in_tx);
        assert!(tx_res.results[1].error.is_some());
        assert_eq!(tx_res.results[2].rows[0][0].as_deref(), Some("4"));
        query::finish("pg_it_tx", false).unwrap();
        let cnt_after_rb: i64 = client.query_one("SELECT COUNT(*)::bigint FROM public.items", &[]).unwrap().get(0);
        assert_eq!(cnt_after_rb, 3);

        // 4. grid::apply (preview + update/insert/delete + optimistic lock rollback)
        let preview = crate::grid::apply(&GridSpec {
            conn_id: cfg.id.clone(),
            schema: "public".into(),
            table: "items".into(),
            key: vec!["id".into()],
            changes: vec![crate::grid::Change {
                op: "update".into(),
                key: vec![Some("1".into())],
                set: vec![("name".into(), Some("Alpha 2".into()))],
                orig: vec![("name".into(), Some("Alpha".into()))],
            }],
            confirmed: false,
            ..Default::default()
        })
        .unwrap();
        assert!(preview.needs_confirm);

        let applied = crate::grid::apply(&GridSpec {
            conn_id: cfg.id.clone(),
            schema: "public".into(),
            table: "items".into(),
            key: vec!["id".into()],
            changes: vec![
                crate::grid::Change {
                    op: "update".into(),
                    key: vec![Some("1".into())],
                    set: vec![
                        ("name".into(), Some("Alpha Baru".into())),
                        ("qty".into(), Some("4".into())),
                        ("price".into(), Some("12.50".into())),
                        ("active".into(), Some("false".into())),
                        ("created_date".into(), None),
                    ],
                    orig: vec![("name".into(), Some("Alpha".into()))],
                },
                crate::grid::Change {
                    op: "insert".into(),
                    key: vec![],
                    set: vec![
                        ("name".into(), Some("Delta".into())),
                        ("qty".into(), Some("3".into())),
                        ("price".into(), Some("5.00".into())),
                    ],
                    orig: vec![],
                },
                crate::grid::Change { op: "delete".into(), key: vec![Some("2".into())], set: vec![], orig: vec![] },
            ],
            confirmed: true,
            ..Default::default()
        })
        .unwrap();
        assert_eq!(applied.applied, 3);

        let stale = crate::grid::apply(&GridSpec {
            conn_id: cfg.id.clone(),
            schema: "public".into(),
            table: "items".into(),
            key: vec!["id".into()],
            changes: vec![crate::grid::Change {
                op: "update".into(),
                key: vec![Some("1".into())],
                set: vec![("name".into(), Some("X".into()))],
                orig: vec![("name".into(), Some("Alpha".into()))],
            }],
            confirmed: true,
            ..Default::default()
        });
        assert!(stale.is_err());

        // 5. tabular export & import (CSV & XLSX + UPSERT + atomic rollback)
        let dir = std::env::temp_dir().join("ads_pg_test");
        let _ = fs::create_dir_all(&dir);
        let csv_p = dir.join("pg_items.csv");
        let xlsx_p = dir.join("pg_items.xlsx");
        let exp_c = export_table(
            &cfg,
            &ExportTableReq {
                conn_id: cfg.id.clone(),
                db_name: "public".into(),
                table: "empty_tbl".into(),
                path: csv_p.to_string_lossy().into_owned(),
                format: "csv".into(),
                overwrite: true,
                ..Default::default()
            },
            &|_| {},
        )
        .unwrap();
        assert_eq!(exp_c.rows, 0);

        let exp_x = export_table(
            &cfg,
            &ExportTableReq {
                conn_id: cfg.id.clone(),
                db_name: "public".into(),
                table: "items".into(),
                path: xlsx_p.to_string_lossy().into_owned(),
                format: "xlsx".into(),
                overwrite: true,
                ..Default::default()
            },
            &|_| {},
        )
        .unwrap();
        assert_eq!(exp_x.rows, 3);

        // Write a small CSV and UPSERT into empty_tbl
        fs::write(&csv_p, "id,label\n1,Satu\n2,Dua\n").unwrap();
        let imp_ok = import_run(
            &cfg,
            &ImportRunReq {
                conn_id: cfg.id.clone(),
                db_name: "public".into(),
                table: "empty_tbl".into(),
                path: csv_p.to_string_lossy().into_owned(),
                format: "csv".into(),
                sheet: String::new(),
                delimiter: ",".into(),
                has_header: true,
                write_mode: "UPSERT".into(),
                atomic: true,
                batch_size: 100,
                mappings: vec![
                    tabular::ImportColMap { file_col: 0, target_col: "id".into(), empty_as_null: true, trim: true },
                    tabular::ImportColMap { file_col: 1, target_col: "label".into(), empty_as_null: true, trim: true },
                ],
            },
            &|_| {},
        )
        .unwrap();
        assert!(imp_ok.ok);
        assert_eq!(imp_ok.rows_written, 2);

        // Invalid integer in second batch row triggers full atomic rollback
        fs::write(&csv_p, "id,label\n3,Tiga\nnot_int,Empat\n").unwrap();
        let imp_bad = import_run(
            &cfg,
            &ImportRunReq {
                conn_id: cfg.id.clone(),
                db_name: "public".into(),
                table: "empty_tbl".into(),
                path: csv_p.to_string_lossy().into_owned(),
                format: "csv".into(),
                sheet: String::new(),
                delimiter: ",".into(),
                has_header: true,
                write_mode: "INSERT".into(),
                atomic: true,
                batch_size: 100,
                mappings: vec![
                    tabular::ImportColMap { file_col: 0, target_col: "id".into(), empty_as_null: true, trim: true },
                    tabular::ImportColMap { file_col: 1, target_col: "label".into(), empty_as_null: true, trim: true },
                ],
            },
            &|_| {},
        )
        .unwrap();
        assert!(!imp_bad.ok);
        assert!(imp_bad.rolled_back);
        let cnt_empty: i64 = client.query_one("SELECT COUNT(*)::bigint FROM public.empty_tbl", &[]).unwrap().get(0);
        assert_eq!(cnt_empty, 2);

        // 6. Modul yang kini mendukung PostgreSQL harus bekerja (dulu di sini berupa guardrail "belum didukung").
        assert!(crate::designer::load(&cfg.id, "public", "items").is_ok());
        let audit = crate::audit::run(&cfg.id, &["public".into()], None).unwrap();
        assert!(audit.databases.iter().any(|d| d.name == "public" && d.tables >= 1), "audit PostgreSQL harus meringkas schema public");
        assert!(crate::monitor::snapshot(&cfg.id).is_ok());
        let found = crate::find::search(
            &crate::find::FindReq { conn_id: cfg.id.clone(), db_name: "public".into(), query: "Alpha".into(), ..Default::default() },
            &|_| {},
        );
        assert!(found.is_ok(), "{:?}", found.err());

        let _ = fs::remove_file(&csv_p);
        let _ = fs::remove_file(&xlsx_p);
    }
}
