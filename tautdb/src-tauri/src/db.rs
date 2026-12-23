//! Koneksi MariaDB/MySQL & pembacaan metadata (information_schema).

use crate::store::ConnConfig;
use mysql::prelude::*;
use mysql::{Conn, OptsBuilder, Pool, PoolConstraints, PoolOpts, PooledConn, Row, SslOpts, Value};
use serde::Serialize;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// Quote identifier dengan backtick (backtick di dalam nama digandakan).
pub fn q(ident: &str) -> String {
    format!("`{}`", ident.replace('`', "``"))
}

/// String literal SQL yang aman.
pub fn lit(s: &str) -> String {
    format!("'{}'", s.replace('\\', "\\\\").replace('\'', "''"))
}

pub fn fq(db: &str, table: &str) -> String {
    format!("{}.{}", q(db), q(table))
}

/// Perintah awal setiap sesi:
/// - utf8mb4 & UTC agar teks dan nilai TIMESTAMP tidak berubah antar server;
/// - buang NO_BACKSLASH_ESCAPES dari sql_mode sesi supaya literal yang dibuat `lit()` selalu ditafsirkan sama.
const INIT: [&str; 3] = [
    "SET NAMES utf8mb4",
    "SET time_zone = '+00:00'",
    "SET SESSION sql_mode = TRIM(BOTH ',' FROM REPLACE(CONCAT(',', @@SESSION.sql_mode, ','), ',NO_BACKSLASH_ESCAPES,', ','))",
];

fn builder(c: &ConnConfig, db: Option<&str>) -> OptsBuilder {
    let mut b = OptsBuilder::new()
        .ip_or_hostname(Some(c.host.clone()))
        .tcp_port(c.port)
        .user(Some(c.user.clone()))
        .pass(Some(c.pass.clone()))
        .tcp_connect_timeout(Some(Duration::from_secs(8)))
        .tcp_keepalive_time_ms(Some(30_000u32))
        .prefer_socket(false)
        .init(INIT.to_vec());
    if let Some(d) = db.filter(|d| !d.is_empty()) {
        b = b.db_name(Some(d.to_string()));
    }
    let ca = c.tls_ca.trim();
    let with_ca = |o: SslOpts| if ca.is_empty() { o } else { o.with_root_cert_path(Some(std::path::PathBuf::from(ca))) };
    match c.tls_effective() {
        "verify" => b = b.ssl_opts(Some(with_ca(SslOpts::default()))),
        "verify_ca" => b = b.ssl_opts(Some(with_ca(SslOpts::default()).with_danger_skip_domain_validation(true))),
        "insecure" => b = b.ssl_opts(Some(SslOpts::default().with_danger_accept_invalid_certs(true))),
        _ => {}
    }
    b
}

/// Status enkripsi sesi: (versi TLS, cipher) — kosong bila tidak terenkripsi.
pub fn tls_status(conn: &mut impl Queryable) -> (String, String) {
    let rows: Vec<(String, String)> =
        conn.query("SHOW SESSION STATUS WHERE Variable_name IN ('Ssl_version','Ssl_cipher')").unwrap_or_default();
    let get = |k: &str| rows.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()).unwrap_or_default();
    (get("Ssl_version"), get("Ssl_cipher"))
}

pub fn conn_error(c: &ConnConfig, msg: String) -> String {
    let hint = if msg.contains("os error 65") || msg.contains("No route to host") {
        if cfg!(target_os = "macos") {
            "\n\nKemungkinan besar diblokir izin macOS \"Local Network\". Buka System Settings → Privacy & Security → \
             Local Network, aktifkan \"TautDB\", lalu tutup & buka ulang aplikasi."
        } else {
            "\n\nPastikan alamat IP/port benar dan tidak diblokir firewall (Windows Firewall / antivirus) atau VPN."
        }
    } else if msg.contains("os error 61") || msg.contains("Connection refused") {
        "\n\nServer terjangkau tetapi port ditolak: pastikan MariaDB berjalan di port tersebut dan bind-address tidak hanya 127.0.0.1."
    } else if msg.contains("Access denied") {
        "\n\nUser/password ditolak, atau user tidak diizinkan login dari host ini (cek `user`@`host` di server)."
    } else if msg.contains("certificate")
        || msg.contains("Certificate")
        || msg.contains("SSL")
        || msg.contains("TLS")
        || msg.contains("trust")
    {
        "\n\nVerifikasi sertifikat TLS gagal. Bila server memakai sertifikat internal (self-signed), isi file CA-nya. \
         Bila sertifikat tidak memuat nama host/IP yang Anda pakai, gunakan mode \"verifikasi CA\". Mode \"tanpa verifikasi\" \
         tetap mengenkripsi tetapi rentan penyadapan (man-in-the-middle)."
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
    format!("Gagal konek ke {}:{}{ssh_note} — {msg}{hint}", c.host, c.effective_port())
}

/// Koneksi dengan CLIENT_FOUND_ROWS: affected_rows = baris yang COCOK (bukan hanya yang berubah),
/// sehingga UPDATE dengan nilai sama tetap terhitung 1 — dipakai edit grid untuk memastikan baris ditemukan.
pub fn connect_found_rows(c: &ConnConfig) -> Result<Conn, String> {
    let eff = crate::ssh::resolve_endpoint(c)?;
    Conn::new(builder(&eff, None).additional_capabilities(mysql::consts::CapabilityFlags::CLIENT_FOUND_ROWS))
        .map_err(|e| conn_error(c, e.to_string()))
}

/// Koneksi khusus (dipakai transfer/clone yang butuh sesi & transaksi sendiri).
pub fn connect(c: &ConnConfig, db: Option<&str>) -> Result<Conn, String> {
    let eff = crate::ssh::resolve_endpoint(c)?;
    Conn::new(builder(&eff, db)).map_err(|e| conn_error(c, e.to_string()))
}

/// Naikkan timeout sesi panjang (best-effort; diabaikan bila server atau hak akses tidak mengizinkan).
pub fn tune_long_session(conn: &mut Conn) {
    for sql in ["SET SESSION wait_timeout = 1800", "SET SESSION net_read_timeout = 600", "SET SESSION net_write_timeout = 600"] {
        let _ = conn.query_drop(sql);
    }
}

/// Dua koneksi menuju server yang sama, walau profil, host, atau port-nya berbeda (alias DNS, tunnel SSH, NAT Docker).
///
/// Named lock berlaku se-server: kunci bernama acak diambil di `a`, lalu dicari pemegangnya dari `b`. Tidak menulis data.
/// Server yang menolak GET_LOCK (mis. cluster Galera) dibandingkan lewat identitasnya.
fn same_server(a: &mut Conn, b: &mut Conn) -> Result<bool, String> {
    let name = lit(&crate::store::new_id("tautdb_same"));
    if let Ok(Some(Some(1))) = a.query_first::<Option<i64>, _>(format!("SELECT GET_LOCK({name}, 0)")) {
        let holder = b.query_first::<Option<u64>, _>(format!("SELECT IS_USED_LOCK({name})"));
        let _ = a.query_drop(format!("DO RELEASE_LOCK({name})"));
        if let Ok(h) = holder {
            return Ok(h.flatten().is_some());
        }
    }
    let id = "SELECT CONCAT_WS('|', @@hostname, @@port, @@server_id, @@datadir, @@version)";
    let x: Option<String> = a.query_first(id).map_err(err)?;
    let y: Option<String> = b.query_first(id).map_err(err)?;
    Ok(x == y)
}

/// `a_db` di koneksi `a` dan `b_db` di koneksi `b` adalah database yang sama secara fisik.
/// Dipakai sebelum menulis ke tujuan agar DROP/INSERT tidak pernah mengenai database sumber.
pub fn same_database(a: &mut Conn, a_db: &str, b: &mut Conn, b_db: &str) -> Result<bool, String> {
    if a_db.to_lowercase() != b_db.to_lowercase() || !same_server(a, b)? {
        return Ok(false);
    }
    if a_db == b_db {
        return Ok(true);
    }
    ignores_name_case(b)
}

/// Nama database/tabel yang hanya beda huruf besar/kecil dianggap sama oleh server (bawaan Windows & macOS).
fn ignores_name_case(c: &mut Conn) -> Result<bool, String> {
    let mode: Option<u8> = c.query_first("SELECT @@lower_case_table_names").map_err(err)?;
    Ok(mode != Some(0))
}

/// Salah satu `a_tables` di `a_db` adalah tabel `b_db.b_table` secara fisik, walau lewat profil koneksi lain.
pub fn same_table(a: &mut Conn, a_db: &str, a_tables: &[&str], b: &mut Conn, b_db: &str, b_table: &str) -> Result<bool, String> {
    let similar = a_tables.iter().any(|t| t.to_lowercase() == b_table.to_lowercase());
    if !similar || !same_database(a, a_db, b, b_db)? {
        return Ok(false);
    }
    Ok(a_tables.contains(&b_table) || ignores_name_case(b)?)
}

/// Pastikan koneksi masih hidup; sambungkan ulang otomatis bila sempat terputus saat tabel besar diproses.
pub fn ensure_alive(conn: &mut Conn, c: &ConnConfig, db: Option<&str>) -> Result<(), String> {
    if conn.ping().is_ok() {
        return Ok(());
    }
    *conn = connect(c, db)?;
    tune_long_session(conn);
    Ok(())
}

// --------------------------------------------------------------------------
// Pool koneksi per profil: aksi UI (daftar DB/tabel/kolom, designer) memakai ulang
// koneksi yang sudah login sehingga jauh lebih cepat daripada konek ulang tiap klik.
// --------------------------------------------------------------------------

fn pools() -> &'static Mutex<HashMap<String, (String, Pool)>> {
    static P: OnceLock<Mutex<HashMap<String, (String, Pool)>>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn invalidate_pool(id: &str) {
    pools().lock().unwrap_or_else(|e| e.into_inner()).remove(id);
    crate::ssh::close_tunnel(id);
}

pub fn pooled(c: &ConnConfig) -> Result<PooledConn, String> {
    let eff = crate::ssh::resolve_endpoint(c)?;
    let fp = format!("{}|{}|{}|{}|{}|{}|{}", eff.host, eff.port, c.user, c.pass, c.tls_effective(), c.tls_ca, c.ssh_enabled);
    let key = if c.id.is_empty() { fp.clone() } else { c.id.clone() };
    let pool = {
        let mut map = pools().lock().unwrap_or_else(|e| e.into_inner());
        match map.get(&key) {
            Some((f, p)) if *f == fp => p.clone(),
            _ => {
                let opts = builder(&eff, None)
                    .pool_opts(PoolOpts::default().with_constraints(PoolConstraints::new(0, 4).unwrap()).with_reset_connection(false));
                let p = Pool::new(opts).map_err(|e| conn_error(c, e.to_string()))?;
                map.insert(key, (fp, p.clone()));
                p
            }
        }
    };
    pool.get_conn().map_err(|e| conn_error(c, e.to_string()))
}

// --------------------------------------------------------------------------
// Query yang sedang berjalan — agar tombol "Batalkan" bisa menghentikan query panjang (KILL QUERY).
// --------------------------------------------------------------------------

fn running() -> &'static Mutex<Vec<(ConnConfig, u32)>> {
    static R: OnceLock<Mutex<Vec<(ConnConfig, u32)>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(Vec::new()))
}

pub fn register_running(c: &ConnConfig, id: u32) {
    running().lock().unwrap_or_else(|e| e.into_inner()).push((c.clone(), id));
}

pub fn unregister_running(id: u32) {
    running().lock().unwrap_or_else(|e| e.into_inner()).retain(|(_, x)| *x != id);
}

pub fn clear_running() {
    running().lock().unwrap_or_else(|e| e.into_inner()).clear();
}

/// Hentikan semua query yang terdaftar (koneksi tetap hidup sehingga ROLLBACK masih bisa dijalankan).
pub fn kill_running() {
    let list = running().lock().unwrap_or_else(|e| e.into_inner()).clone();
    for (c, id) in list {
        if let Ok(mut k) = connect(&c, None) {
            let _ = k.query_drop(format!("KILL QUERY {id}"));
        }
    }
}

pub fn err(e: mysql::Error) -> String {
    e.to_string()
}

/// Ubah Value hasil query menjadi string (None untuk NULL).
pub fn vs(v: &Value) -> Option<String> {
    match v {
        Value::NULL => None,
        Value::Bytes(b) => Some(String::from_utf8_lossy(b).into_owned()),
        Value::Int(i) => Some(i.to_string()),
        Value::UInt(u) => Some(u.to_string()),
        Value::Float(f) => Some(f.to_string()),
        Value::Double(d) => Some(d.to_string()),
        // `as_sql` menulis jam 3 digit ("008:30:00"); server menulis minimal 2 digit.
        Value::Time(neg, d, h, i, s, us) => {
            let sign = if *neg { "-" } else { "" };
            let frac = if *us == 0 { String::new() } else { format!(".{us:06}") };
            Some(format!("{sign}{:02}:{i:02}:{s:02}{frac}", d * 24 + u32::from(*h)))
        }
        other => Some(other.as_sql(true).trim_matches('\'').to_string()),
    }
}

pub fn vu(v: &Value) -> u64 {
    vs(v).and_then(|s| s.split('.').next().and_then(|x| x.parse().ok())).unwrap_or(0)
}

pub fn row_strings(row: &Row) -> Vec<Option<String>> {
    (0..row.len()).map(|i| row.as_ref(i).and_then(vs)).collect()
}

// --------------------------------------------------------------------------
// Versi server
// --------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct ServerInfo {
    #[serde(default)]
    pub engine: String,
    pub version: String,
    pub comment: String,
    pub is_mariadb: bool,
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
    pub sql_mode: String,
    pub current_user: String,
    pub charset: String,
    pub collation: String,
}

/// "5.5.5-10.1.38-MariaDB" -> (10, 1, 38, true)
pub fn parse_version(v: &str) -> (u32, u32, u32, bool) {
    let is_maria = v.to_lowercase().contains("mariadb");
    let s = v.strip_prefix("5.5.5-").unwrap_or(v);
    let nums: Vec<u32> = s.split(|c: char| !c.is_ascii_digit()).filter(|p| !p.is_empty()).take(3).filter_map(|p| p.parse().ok()).collect();
    (*nums.first().unwrap_or(&0), *nums.get(1).unwrap_or(&0), *nums.get(2).unwrap_or(&0), is_maria)
}

pub fn server_info(conn: &mut impl Queryable) -> Result<ServerInfo, String> {
    let row: Row = conn
        .query_first(
            "SELECT VERSION(), @@version_comment, @@sql_mode, CURRENT_USER(), \
             @@character_set_server, @@collation_server",
        )
        .map_err(err)?
        .ok_or("Server tidak mengembalikan versi")?;
    let r = row_strings(&row);
    let version = r[0].clone().unwrap_or_default();
    let comment = r[1].clone().unwrap_or_default();
    let (major, minor, patch, m) = parse_version(&version);
    let is_mariadb = m || comment.to_lowercase().contains("mariadb");
    Ok(ServerInfo {
        engine: if is_mariadb { "mariadb" } else { "mysql" }.into(),
        is_mariadb,
        version,
        comment,
        major,
        minor,
        patch,
        sql_mode: r[2].clone().unwrap_or_default(),
        current_user: r[3].clone().unwrap_or_default(),
        charset: r[4].clone().unwrap_or_default(),
        collation: r[5].clone().unwrap_or_default(),
    })
}

// --------------------------------------------------------------------------
// Metadata
// --------------------------------------------------------------------------

pub const SYSTEM_DBS: &[&str] = &["information_schema", "performance_schema", "mysql", "sys"];

pub fn databases(conn: &mut impl Queryable) -> Result<Vec<String>, String> {
    let all: Vec<String> = conn.query("SHOW DATABASES").map_err(err)?;
    Ok(all.into_iter().filter(|d| !SYSTEM_DBS.contains(&d.to_lowercase().as_str())).collect())
}

#[derive(Debug, Clone, Serialize)]
pub struct TableInfo {
    pub name: String,
    pub table_type: String,
    pub engine: String,
    pub rows_estimate: u64,
    pub size_bytes: u64,
    pub collation: String,
    pub row_format: String,
}

pub fn tables(conn: &mut impl Queryable, db: &str) -> Result<Vec<TableInfo>, String> {
    let rows: Vec<Row> = conn
        .exec(
            "SELECT TABLE_NAME, TABLE_TYPE, IFNULL(ENGINE,''), IFNULL(TABLE_ROWS,0), \
             IFNULL(DATA_LENGTH,0)+IFNULL(INDEX_LENGTH,0), IFNULL(TABLE_COLLATION,''), IFNULL(ROW_FORMAT,'') \
             FROM information_schema.TABLES WHERE TABLE_SCHEMA = ? ORDER BY TABLE_NAME",
            (db,),
        )
        .map_err(err)?;
    Ok(rows
        .iter()
        .map(|r| {
            let s = row_strings(r);
            TableInfo {
                name: s[0].clone().unwrap_or_default(),
                table_type: s[1].clone().unwrap_or_default(),
                engine: s[2].clone().unwrap_or_default(),
                rows_estimate: s[3].as_deref().and_then(|x| x.parse().ok()).unwrap_or(0),
                size_bytes: s[4].as_deref().and_then(|x| x.parse().ok()).unwrap_or(0),
                collation: s[5].clone().unwrap_or_default(),
                row_format: s[6].clone().unwrap_or_default(),
            }
        })
        .collect())
}

#[derive(Debug, Clone, Serialize)]
pub struct ColInfo {
    pub name: String,
    pub col_type: String,
    pub data_type: String,
    pub nullable: bool,
    pub key: String,
    pub default: Option<String>,
    pub extra: String,
    pub max_len: Option<u64>,
    /// "num" | "str" | "date" | "bin" | "json" | "other"
    pub class: String,
}

impl ColInfo {
    pub fn is_generated(&self) -> bool {
        let e = self.extra.to_uppercase();
        e.contains("GENERATED") || e.contains("VIRTUAL") || e.contains("PERSISTENT") || e.contains("STORED")
    }
    pub fn is_auto_increment(&self) -> bool {
        self.extra.to_lowercase().contains("auto_increment")
    }
    /// Kolom wajib diisi: NOT NULL, tanpa default, bukan auto increment / generated.
    pub fn is_required(&self) -> bool {
        !self.nullable && self.default.is_none() && !self.is_auto_increment() && !self.is_generated()
    }
}

pub fn classify(data_type: &str) -> &'static str {
    let base = data_type.split('(').next().unwrap_or(data_type).trim().to_lowercase();
    match base.as_str() {
        "tinyint" | "smallint" | "mediumint" | "int" | "integer" | "bigint" | "decimal" | "numeric" | "float" | "double" | "real"
        | "bit" | "year" | "int2" | "int4" | "int8" | "serial" | "smallserial" | "bigserial" | "float4" | "float8" | "double precision"
        | "money" | "bool" | "boolean" | "oid" | "unsigned big int" => "num",
        "char" | "varchar" | "tinytext" | "text" | "mediumtext" | "longtext" | "enum" | "set" | "character varying" | "character"
        | "bpchar" | "citext" | "name" | "uuid" | "inet" | "cidr" | "macaddr" | "xml" | "clob" | "nvarchar" | "nchar"
        | "varying character" | "native character" => "str",
        "date"
        | "datetime"
        | "timestamp"
        | "time"
        | "timetz"
        | "timestamptz"
        | "timestamp without time zone"
        | "timestamp with time zone"
        | "time without time zone"
        | "time with time zone"
        | "interval" => "date",
        "binary" | "varbinary" | "tinyblob" | "blob" | "mediumblob" | "longblob" | "bytea" => "bin",
        "json" | "jsonb" => "json",
        _ if base.contains("int") => "num",
        _ if base.contains("char") || base.contains("text") || base.contains("clob") => "str",
        _ if base.contains("blob") || base.contains("bytea") => "bin",
        _ if base.contains("floa") || base.contains("doub") || base.contains("real") || base.contains("dec") || base.contains("num") => {
            "num"
        }
        _ => "other",
    }
}

pub fn columns(conn: &mut impl Queryable, db: &str, table: &str) -> Result<Vec<ColInfo>, String> {
    let rows: Vec<Row> = conn
        .exec(
            "SELECT COLUMN_NAME, COLUMN_TYPE, DATA_TYPE, IS_NULLABLE, COLUMN_KEY, COLUMN_DEFAULT, EXTRA, \
             CHARACTER_MAXIMUM_LENGTH FROM information_schema.COLUMNS \
             WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? ORDER BY ORDINAL_POSITION",
            (db, table),
        )
        .map_err(err)?;
    if rows.is_empty() {
        return Err(format!("Tabel {db}.{table} tidak ditemukan atau tidak punya kolom."));
    }
    Ok(rows
        .iter()
        .map(|r| {
            let s = row_strings(r);
            let data_type = s[2].clone().unwrap_or_default().to_lowercase();
            // MariaDB 10.2.7+ menyimpan COLUMN_DEFAULT literal "NULL" untuk default NULL.
            let default = s[5].clone().filter(|d| d != "NULL");
            ColInfo {
                name: s[0].clone().unwrap_or_default(),
                col_type: s[1].clone().unwrap_or_default(),
                class: classify(&data_type).to_string(),
                data_type,
                nullable: s[3].as_deref() == Some("YES"),
                key: s[4].clone().unwrap_or_default(),
                default,
                extra: s[6].clone().unwrap_or_default(),
                max_len: s[7].as_deref().and_then(|x| x.parse().ok()),
            }
        })
        .collect())
}

pub fn primary_key(conn: &mut impl Queryable, db: &str, table: &str) -> Result<Vec<String>, String> {
    conn.exec(
        "SELECT COLUMN_NAME FROM information_schema.KEY_COLUMN_USAGE \
         WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? AND CONSTRAINT_NAME = 'PRIMARY' ORDER BY ORDINAL_POSITION",
        (db, table),
    )
    .map_err(err)
}

pub fn table_engine(conn: &mut impl Queryable, db: &str, table: &str) -> Result<String, String> {
    let e: Option<Option<String>> = conn
        .exec_first("SELECT ENGINE FROM information_schema.TABLES WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ?", (db, table))
        .map_err(err)?;
    Ok(e.flatten().unwrap_or_default())
}

pub fn count_rows(conn: &mut impl Queryable, db: &str, table: &str) -> Result<u64, String> {
    let r: Option<Row> = conn.query_first(format!("SELECT COUNT(*) FROM {}", fq(db, table))).map_err(err)?;
    Ok(r.and_then(|r| r.as_ref(0).map(vu)).unwrap_or(0))
}

/// Pastikan sesi tulis memakai strict mode: data yang terpotong / tidak valid
/// akan ERROR (bukan diam-diam diubah) sehingga tidak ada data rusak tersimpan.
pub fn enforce_strict(conn: &mut impl Queryable) -> Result<(), String> {
    let mode: Option<String> = conn.query_first("SELECT @@SESSION.sql_mode").map_err(err)?;
    let mode = mode.unwrap_or_default();
    if !mode.contains("STRICT_ALL_TABLES") {
        let new_mode = if mode.is_empty() { "STRICT_ALL_TABLES".to_string() } else { format!("{mode},STRICT_ALL_TABLES") };
        conn.exec_drop("SET SESSION sql_mode = ?", (new_mode,)).map_err(err)?;
    }
    conn.query_drop("SET SESSION foreign_key_checks = 1").map_err(err)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_text_matches_server_format() {
        let t = |neg, d, h, us| vs(&Value::Time(neg, d, h, 30, 5, us)).unwrap();
        assert_eq!(t(false, 0, 8, 0), "08:30:05");
        assert_eq!(t(true, 0, 1, 120_000), "-01:30:05.120000");
        assert_eq!(t(false, 34, 22, 0), "838:30:05");
    }

    #[test]
    fn version_parsing() {
        assert_eq!(parse_version("5.5.5-10.1.38-MariaDB"), (10, 1, 38, true));
        assert_eq!(parse_version("11.4.3-MariaDB-ubu2404"), (11, 4, 3, true));
        assert_eq!(parse_version("8.0.36"), (8, 0, 36, false));
    }

    #[test]
    fn quoting() {
        assert_eq!(q("a`b"), "`a``b`");
        assert_eq!(lit("it's \\ ok"), "'it''s \\\\ ok'");
    }
}
