//! Editor SQL: pemecah statement (mendukung DELIMITER), klasifikasi risiko, eksekusi per sesi
//! dengan tiga mode (baca saja / transaksi manual / auto-commit), serta query tersimpan & riwayat.
//!
//! Keamanan:
//! - Mode "read": hanya SELECT/SHOW/DESCRIBE/EXPLAIN/WITH/USE yang diizinkan, dijalankan di dalam
//!   `START TRANSACTION READ ONLY` lalu di-ROLLBACK — fungsi tersimpan yang mencoba menulis pun gagal.
//! - Mode "tx": perubahan ditahan dalam transaksi sampai pengguna menekan Commit/Rollback.
//!   DDL (CREATE/ALTER/DROP…) diperingatkan karena MariaDB otomatis meng-commit transaksi.
//! - Statement berisiko (UPDATE/DELETE tanpa WHERE, DROP, TRUNCATE, dll.) tidak dijalankan sebelum dikonfirmasi.

use crate::db;
use crate::store::{self, ConnConfig};
use mysql::prelude::*;
use mysql::{Conn, Value};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

// --------------------------------------------------------------------------
// Pemecah statement
// --------------------------------------------------------------------------

/// Pecah teks SQL menjadi statement. Menghormati string, identifier ber-backtick, komentar,
/// dan perintah `DELIMITER xx` (untuk badan procedure/function/trigger).
pub fn split_sql(sql: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut delim = ";".to_string();
    let chars: Vec<char> = sql.chars().collect();
    let n = chars.len();
    let mut i = 0;
    let mut line_start = true;

    let flush = |cur: &mut String, out: &mut Vec<String>| {
        let s = cur.trim();
        if !s.is_empty() && !is_only_comments(s) {
            out.push(s.to_string());
        }
        cur.clear();
    };

    while i < n {
        // Perintah DELIMITER di awal baris (bukan bagian SQL server).
        if line_start {
            let mut j = i;
            while j < n && (chars[j] == ' ' || chars[j] == '\t') {
                j += 1;
            }
            let rest: String = chars[j..n.min(j + 10)].iter().collect();
            if rest.to_uppercase().starts_with("DELIMITER ") || rest.to_uppercase().starts_with("DELIMITER\t") {
                let mut k = j + 9;
                while k < n && (chars[k] == ' ' || chars[k] == '\t') {
                    k += 1;
                }
                let mut d = String::new();
                while k < n && !chars[k].is_whitespace() {
                    d.push(chars[k]);
                    k += 1;
                }
                if !d.is_empty() {
                    flush(&mut cur, &mut out);
                    delim = d;
                    while k < n && chars[k] != '\n' {
                        k += 1;
                    }
                    i = k;
                    continue;
                }
            }
        }
        let c = chars[i];
        line_start = c == '\n';
        match c {
            '\'' | '"' | '`' => {
                cur.push(c);
                i += 1;
                while i < n {
                    let d = chars[i];
                    cur.push(d);
                    i += 1;
                    if d == '\\' && c != '`' && i < n {
                        cur.push(chars[i]);
                        i += 1;
                        continue;
                    }
                    if d == c {
                        if i < n && chars[i] == c {
                            cur.push(chars[i]);
                            i += 1;
                            continue;
                        }
                        break;
                    }
                }
                continue;
            }
            '-' if i + 1 < n && chars[i + 1] == '-' && (i + 2 >= n || chars[i + 2].is_whitespace()) => {
                while i < n && chars[i] != '\n' {
                    cur.push(chars[i]);
                    i += 1;
                }
                continue;
            }
            '#' => {
                while i < n && chars[i] != '\n' {
                    cur.push(chars[i]);
                    i += 1;
                }
                continue;
            }
            '/' if i + 1 < n && chars[i + 1] == '*' => {
                cur.push_str("/*");
                i += 2;
                while i + 1 < n && !(chars[i] == '*' && chars[i + 1] == '/') {
                    cur.push(chars[i]);
                    i += 1;
                }
                if i + 1 < n {
                    cur.push_str("*/");
                    i += 2;
                }
                continue;
            }
            '$' if delim == ";" => {
                if let Some(tag_len) = dollar_tag_len(&chars[i..]) {
                    let tag: Vec<char> = chars[i..i + tag_len].to_vec();
                    for &tc in &tag {
                        cur.push(tc);
                    }
                    i += tag_len;
                    while i < n {
                        if i + tag.len() <= n && chars[i..i + tag.len()] == tag[..] {
                            for &tc in &tag {
                                cur.push(tc);
                            }
                            i += tag.len();
                            break;
                        }
                        cur.push(chars[i]);
                        i += 1;
                    }
                    continue;
                }
            }
            _ => {}
        }
        let dl: Vec<char> = delim.chars().collect();
        if i + dl.len() <= n && chars[i..i + dl.len()] == dl[..] {
            flush(&mut cur, &mut out);
            i += dl.len();
            continue;
        }
        cur.push(c);
        i += 1;
    }
    flush(&mut cur, &mut out);
    out
}

fn dollar_tag_len(slice: &[char]) -> Option<usize> {
    if slice.first() != Some(&'$') {
        return None;
    }
    let mut j = 1;
    if j < slice.len() && slice[j] == '$' {
        return Some(2);
    }
    if j >= slice.len() || !(slice[j].is_ascii_alphabetic() || slice[j] == '_') {
        return None;
    }
    j += 1;
    while j < slice.len() {
        let ch = slice[j];
        if ch == '$' {
            return Some(j + 1);
        }
        if !(ch.is_ascii_alphanumeric() || ch == '_') {
            return None;
        }
        j += 1;
    }
    None
}

fn is_only_comments(s: &str) -> bool {
    strip_leading_comments(s).trim().is_empty()
}

/// Buang komentar & spasi di awal teks.
pub fn strip_leading_comments(s: &str) -> &str {
    let mut t = s.trim_start();
    loop {
        if t.starts_with("--") || t.starts_with('#') {
            t = t.find('\n').map(|i| t[i + 1..].trim_start()).unwrap_or("");
        } else if t.starts_with("/*") && !t.starts_with("/*!") {
            t = t.find("*/").map(|i| t[i + 2..].trim_start()).unwrap_or("");
        } else {
            return t;
        }
    }
}

/// Kata-kata (huruf besar) di luar string/komentar — untuk klasifikasi.
fn words(stmt: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut w = String::new();
    let chars: Vec<char> = stmt.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\'' || c == '"' || c == '`' {
            if !w.is_empty() {
                out.push(std::mem::take(&mut w).to_uppercase());
            }
            i += 1;
            while i < chars.len() && chars[i] != c {
                if chars[i] == '\\' {
                    i += 1;
                }
                i += 1;
            }
            i += 1;
            continue;
        }
        if c == '-' && chars.get(i + 1) == Some(&'-') || c == '#' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '/' && chars.get(i + 1) == Some(&'*') && chars.get(i + 2) != Some(&'!') {
            i += 2;
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            i += 2;
            continue;
        }
        if c.is_alphanumeric() || c == '_' {
            w.push(c);
        } else if !w.is_empty() {
            out.push(std::mem::take(&mut w).to_uppercase());
        }
        i += 1;
    }
    if !w.is_empty() {
        out.push(w.to_uppercase());
    }
    out
}

/// Tabel yang dirujuk setelah FROM/INTO/UPDATE/JOIN/TABLE (heuristik, cukup untuk cek engine).
pub fn referenced_tables(stmt: &str) -> Vec<(Option<String>, String)> {
    let body = strip_leading_comments(stmt);
    let mut toks: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut in_bt: Option<char> = None;
    let mut in_str: Option<char> = None;
    for c in body.chars() {
        if let Some(q) = in_str {
            if c == q {
                in_str = None;
            }
            continue;
        }
        if let Some(q) = in_bt {
            cur.push(c);
            if c == q {
                in_bt = None;
            }
            continue;
        }
        match c {
            '`' | '"' => {
                cur.push(c);
                in_bt = Some(c);
            }
            '\'' => {
                if !cur.is_empty() {
                    toks.push(std::mem::take(&mut cur));
                }
                in_str = Some(c);
            }
            c if c.is_whitespace() || "(),;=".contains(c) => {
                if !cur.is_empty() {
                    toks.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        toks.push(cur);
    }
    const KEYS: [&str; 5] = ["FROM", "INTO", "UPDATE", "JOIN", "TABLE"];
    const SKIP: [&str; 6] = ["SELECT", "LOW_PRIORITY", "IGNORE", "QUICK", "IF", "DUAL"];
    let mut out = Vec::new();
    for w in toks.windows(2) {
        if KEYS.contains(&w[0].to_uppercase().as_str()) && !SKIP.contains(&w[1].to_uppercase().as_str()) {
            let raw = &w[1];
            let unquote = |p: &str| {
                if p.starts_with('`') && p.ends_with('`') && p.len() >= 2 {
                    p[1..p.len() - 1].replace("``", "`")
                } else if p.starts_with('"') && p.ends_with('"') && p.len() >= 2 {
                    p[1..p.len() - 1].replace("\"\"", "\"")
                } else {
                    p.to_string()
                }
            };
            let parts: Vec<String> = raw.split('.').map(unquote).filter(|p| !p.is_empty()).collect();
            match parts.as_slice() {
                [t] => out.push((None, t.clone())),
                [d, t] => out.push((Some(d.clone()), t.clone())),
                _ => {}
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Classified {
    /// "read" | "write" | "ddl" | "tx" | "use" | "other"
    pub kind: String,
    pub risk: Option<String>,
}

pub fn classify(stmt: &str) -> Classified {
    let ws = words(strip_leading_comments(stmt).trim_start_matches('('));
    let first = ws.first().map(String::as_str).unwrap_or("");
    let has = |w: &str| ws.iter().any(|x| x == w);
    let c = |kind: &str, risk: Option<String>| Classified { kind: kind.into(), risk };
    match first {
        "SELECT" | "WITH" | "VALUES" | "TABLE" => {
            if has("OUTFILE") || has("DUMPFILE") {
                c("write", Some("SELECT … INTO OUTFILE/DUMPFILE menulis file di server.".into()))
            } else if first == "WITH" && ["INSERT", "UPDATE", "DELETE", "REPLACE", "MERGE"].iter().any(|k| has(k)) {
                c("write", Some("Query WITH (CTE) mengandung operasi ubah/hapus data.".into()))
            } else if has("FOR") && has("UPDATE") || has("LOCK") && has("SHARE") {
                c("write", None)
            } else {
                c("read", None)
            }
        }
        "EXPLAIN" => {
            // EXPLAIN ANALYZE benar-benar mengeksekusi statement-nya: berbahaya hanya bila isinya DML.
            if (has("ANALYZE") || has("ANALYSE")) && ["INSERT", "UPDATE", "DELETE", "REPLACE", "MERGE"].iter().any(|k| has(k)) {
                c("write", Some("EXPLAIN ANALYZE mengeksekusi query ubah/hapus data secara nyata di server.".into()))
            } else {
                c("read", None)
            }
        }
        "ANALYZE" if has("SELECT") && !["INSERT", "UPDATE", "DELETE", "REPLACE", "MERGE"].iter().any(|k| has(k)) => c("read", None),
        "SHOW" | "DESCRIBE" | "DESC" | "HELP" => c("read", None),
        "PRAGMA" => {
            if stmt.contains('=') {
                c("write", None)
            } else {
                c("read", None)
            }
        }
        "USE" => c("use", None),
        "UPDATE" | "DELETE" => {
            let risk = if has("WHERE") { None } else { Some(format!("{first} tanpa WHERE — mengubah/menghapus SEMUA baris tabel.")) };
            c("write", risk)
        }
        "INSERT" | "REPLACE" | "LOAD" | "CALL" | "DO" | "SET" | "LOCK" | "UNLOCK" | "HANDLER" | "PREPARE" | "EXECUTE" | "DEALLOCATE" => {
            c("write", None)
        }
        "DROP" => c("ddl", Some("DROP — objek dan seluruh isinya dihapus permanen.".into())),
        "TRUNCATE" => c("ddl", Some("TRUNCATE — seluruh isi tabel dihapus permanen (tidak bisa di-ROLLBACK).".into())),
        "ALTER" | "CREATE" | "RENAME" | "GRANT" | "REVOKE" | "FLUSH" | "OPTIMIZE" | "REPAIR" | "ANALYZE" | "CHECK" | "INSTALL"
        | "UNINSTALL" | "KILL" | "RESET" | "PURGE" | "CHANGE" | "SHUTDOWN" => {
            let risk = if first == "ALTER" && has("DROP") {
                Some("ALTER … DROP — kolom/index/partisi dihapus permanen.".to_string())
            } else if first == "SHUTDOWN" || first == "KILL" {
                Some(format!("{first} memengaruhi server/koneksi lain."))
            } else {
                None
            };
            c("ddl", risk)
        }
        "START" | "BEGIN" | "COMMIT" | "ROLLBACK" | "SAVEPOINT" | "RELEASE" | "XA" => c("tx", None),
        _ => c("other", None),
    }
}

// --------------------------------------------------------------------------
// Sesi
// --------------------------------------------------------------------------

pub(crate) enum SessionConn {
    MySql(Conn),
    Postgres(Box<postgres::Client>),
    Sqlite(rusqlite::Connection),
}

#[derive(Clone)]
enum RunningCancel {
    MySql(ConnConfig, u32),
    Postgres(postgres::CancelToken, ConnConfig),
    Sqlite(std::sync::Arc<rusqlite::InterruptHandle>),
}

struct Session {
    conn: SessionConn,
    cfg_fp: String,
    db: String,
    in_tx: bool,
}

fn sessions() -> &'static Mutex<HashMap<String, Session>> {
    static S: OnceLock<Mutex<HashMap<String, Session>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashMap::new()))
}
fn busy() -> &'static Mutex<HashSet<String>> {
    static B: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    B.get_or_init(|| Mutex::new(HashSet::new()))
}
fn running() -> &'static Mutex<HashMap<String, RunningCancel>> {
    static R: OnceLock<Mutex<HashMap<String, RunningCancel>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) struct BusyGuard(String);
impl Drop for BusyGuard {
    fn drop(&mut self) {
        busy().lock().unwrap_or_else(|e| e.into_inner()).remove(&self.0);
        running().lock().unwrap_or_else(|e| e.into_inner()).remove(&self.0);
    }
}

/// Klaim sesi secara eksklusif (satu pekerjaan per sesi). Dilepas saat guard di-drop.
pub(crate) fn claim(session: &str) -> Result<BusyGuard, String> {
    if !busy().lock().unwrap_or_else(|e| e.into_inner()).insert(session.to_string()) {
        return Err("Pekerjaan sebelumnya di sesi ini masih berjalan.".into());
    }
    Ok(BusyGuard(session.to_string()))
}

/// Daftarkan koneksi yang sedang bekerja agar `cancel(session)` bisa mengirim KILL QUERY.
pub(crate) fn track(session: &str, cfg: &ConnConfig, conn_id: u32) {
    running().lock().unwrap_or_else(|e| e.into_inner()).insert(session.to_string(), RunningCancel::MySql(cfg.clone(), conn_id));
}

/// Seperti `track`, untuk koneksi PostgreSQL (dibatalkan lewat cancel token).
pub(crate) fn track_pg(session: &str, cfg: &ConnConfig, token: postgres::CancelToken) {
    running().lock().unwrap_or_else(|e| e.into_inner()).insert(session.to_string(), RunningCancel::Postgres(token, cfg.clone()));
}

fn fingerprint(c: &ConnConfig) -> String {
    format!(
        "{}|{}|{}|{}|{}|{}|{}|{}|{}",
        c.id,
        c.engine_kind().as_str(),
        c.host,
        c.port,
        c.user,
        c.pass,
        c.default_db,
        c.tls_effective(),
        c.tls_ca
    )
}

#[derive(Debug, Clone, Deserialize)]
pub struct RunSpec {
    pub session: String,
    pub conn_id: String,
    #[serde(default)]
    pub db: String,
    pub sql: String,
    /// "read" | "tx" | "auto"
    pub mode: String,
    #[serde(default)]
    pub max_rows: usize,
    /// Lewati sekian baris pertama hasil (untuk halaman berikutnya); hanya dipakai untuk satu statement baca.
    #[serde(default)]
    pub offset: usize,
    #[serde(default)]
    pub confirmed: bool,
    #[serde(default)]
    pub stop_on_error: Option<bool>,
}

/// Result set tambahan (mis. procedure yang menjalankan beberapa SELECT). Selalu hanya baca.
#[derive(Debug, Clone, Serialize, Default)]
pub struct ResultSet {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Option<String>>>,
    pub truncated: bool,
    pub total_rows: u64,
}

/// Batas result set tambahan yang disimpan per statement (sisanya hanya dihitung).
const MAX_EXTRA_SETS: usize = 50;

#[derive(Debug, Clone, Serialize, Default)]
pub struct StmtResult {
    pub index: usize,
    pub sql: String,
    pub kind: String,
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Option<String>>>,
    pub truncated: bool,
    pub total_rows: u64,
    /// Jumlah baris yang dilewati di awal (halaman hasil).
    pub offset: usize,
    pub affected: u64,
    pub last_insert_id: Option<u64>,
    pub warnings: u16,
    pub ms: u128,
    pub error: Option<String>,
    pub info: String,
    /// Statement lengkap (untuk muat ulang hasil setelah edit grid).
    pub full_sql: String,
    /// Sel yang tampil tidak utuh (terpotong / ditampilkan heksa) — tidak boleh diedit: (baris, kolom).
    pub locked_cells: Vec<(usize, usize)>,
    /// Informasi edit langsung di grid (None = hanya baca, lihat `edit_reason`).
    pub edit: Option<crate::grid::EditInfo>,
    pub edit_reason: Option<String>,
    /// Hasil JOIN: tabel yang bisa dipilih untuk diedit (`edit` = pilihan awal). Kosong untuk query satu tabel.
    pub edit_sources: Vec<crate::grid::EditSource>,
    /// Hasil JOIN: hanya UPDATE yang diizinkan.
    pub edit_join: bool,
    /// Result set ke-2 dst. (CALL procedure); result set pertama ada di `columns`/`rows`.
    pub extra_sets: Vec<ResultSet>,
    /// Result set tambahan yang tidak disimpan karena melebihi `MAX_EXTRA_SETS`.
    pub sets_omitted: usize,
    #[serde(skip)]
    pub col_meta: Vec<crate::grid::ColMeta>,
}

impl StmtResult {
    pub fn set_edit(&mut self, set: Result<crate::grid::EditSet, String>) {
        match set {
            Err(e) => self.edit_reason = Some(e),
            Ok(set) => {
                self.edit_reason = set.read_only_reason();
                self.edit = set.sources.iter().find_map(|s| s.info.clone());
                self.edit_join = set.join;
                if set.join {
                    self.edit_sources = set.sources;
                }
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct RunResult {
    pub results: Vec<StmtResult>,
    pub in_tx: bool,
    pub needs_confirm: bool,
    pub plan: Vec<(String, Classified)>,
    pub blocked: Option<String>,
    pub not_run: usize,
    pub total_ms: u128,
}

/// (nilai tampilan, utuh?) — false bila dipotong atau ditampilkan sebagai heksa.
fn cell(v: &Value) -> (Option<String>, bool) {
    match v {
        Value::NULL => (None, true),
        Value::Bytes(b) => match std::str::from_utf8(b) {
            Ok(s) if s.chars().count() > 20000 => {
                (Some(format!("{}… ({} karakter)", s.chars().take(20000).collect::<String>(), s.chars().count())), false)
            }
            Ok(s) => (Some(s.to_string()), true),
            Err(_) => {
                let hex: String = b.iter().take(64).map(|x| format!("{x:02X}")).collect();
                (Some(format!("0x{hex}{}", if b.len() > 64 { format!("… ({} byte)", b.len()) } else { String::new() })), false)
            }
        },
        other => (db::vs(other), true),
    }
}

pub(crate) fn preview(s: &str) -> String {
    let one = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() > 300 {
        format!("{}…", one.chars().take(300).collect::<String>())
    } else {
        one
    }
}

pub(crate) fn exec_one(conn: &mut Conn, sql: &str, offset: usize, max_rows: usize, r: &mut StmtResult) -> Result<(), String> {
    let mut result = conn.query_iter(sql).map_err(db::err)?;
    while let Some(set) = result.iter() {
        let cols: Vec<String> = set.columns().as_ref().iter().map(|c| c.name_str().into_owned()).collect();
        let meta: Vec<crate::grid::ColMeta> = set
            .columns()
            .as_ref()
            .iter()
            .map(|c| crate::grid::ColMeta {
                schema: c.schema_str().into_owned(),
                table: c.org_table_str().into_owned(),
                alias: c.table_str().into_owned(),
                name: c.org_name_str().into_owned(),
                binary: c.character_set() == 63
                    && !matches!(
                        c.column_type(),
                        mysql::consts::ColumnType::MYSQL_TYPE_LONG
                            | mysql::consts::ColumnType::MYSQL_TYPE_LONGLONG
                            | mysql::consts::ColumnType::MYSQL_TYPE_SHORT
                            | mysql::consts::ColumnType::MYSQL_TYPE_TINY
                            | mysql::consts::ColumnType::MYSQL_TYPE_INT24
                            | mysql::consts::ColumnType::MYSQL_TYPE_NEWDECIMAL
                            | mysql::consts::ColumnType::MYSQL_TYPE_DECIMAL
                            | mysql::consts::ColumnType::MYSQL_TYPE_FLOAT
                            | mysql::consts::ColumnType::MYSQL_TYPE_DOUBLE
                            | mysql::consts::ColumnType::MYSQL_TYPE_DATE
                            | mysql::consts::ColumnType::MYSQL_TYPE_DATETIME
                            | mysql::consts::ColumnType::MYSQL_TYPE_TIMESTAMP
                            | mysql::consts::ColumnType::MYSQL_TYPE_TIME
                            | mysql::consts::ColumnType::MYSQL_TYPE_YEAR
                            | mysql::consts::ColumnType::MYSQL_TYPE_NEWDATE
                    ),
            })
            .collect();
        let mut locked = Vec::new();
        let affected = set.affected_rows();
        let last_id = set.last_insert_id();
        let warnings = set.warnings();
        let info = set.info_str().into_owned();
        let mut rows = Vec::new();
        let mut total = 0u64;
        for row in set {
            let row = row.map_err(db::err)?;
            total += 1;
            if total as usize > offset && rows.len() < max_rows {
                let ri = rows.len();
                rows.push(
                    (0..row.len())
                        .map(|i| {
                            let (v, whole) = row.as_ref(i).map(cell).unwrap_or((None, true));
                            if !whole {
                                locked.push((ri, i));
                            }
                            v
                        })
                        .collect(),
                );
            }
        }
        // Statement CALL bisa menghasilkan beberapa result set: yang pertama berkolom menjadi hasil utama
        // (bisa diedit bila memenuhi syarat), sisanya disimpan sebagai result set tambahan (hanya baca).
        if !cols.is_empty() {
            if r.columns.is_empty() {
                r.columns = cols;
                r.rows = rows;
                r.col_meta = meta;
                r.locked_cells = locked;
                r.total_rows = total;
                r.truncated = total as usize > offset + max_rows;
                r.offset = offset;
            } else if r.extra_sets.len() < MAX_EXTRA_SETS {
                r.extra_sets.push(ResultSet { columns: cols, rows, truncated: total as usize > offset + max_rows, total_rows: total });
            } else {
                r.sets_omitted += 1;
            }
        }
        r.affected += affected;
        if last_id.is_some() && last_id != Some(0) {
            r.last_insert_id = last_id;
        }
        r.warnings += warnings;
        if !info.is_empty() {
            r.info = info;
        }
    }
    Ok(())
}

pub fn run(spec: &RunSpec) -> Result<RunResult, String> {
    if !matches!(spec.mode.as_str(), "read" | "tx" | "auto") {
        return Err(format!("Mode '{}' tidak dikenal.", spec.mode));
    }
    let stmts = split_sql(&spec.sql);
    if stmts.is_empty() {
        return Err("Tidak ada query untuk dijalankan.".into());
    }
    let max_rows = if spec.max_rows == 0 { 1000 } else { spec.max_rows.min(50_000) };
    let plan: Vec<(String, Classified)> = stmts.iter().map(|s| (preview(s), classify(s))).collect();
    let mut out = RunResult { plan: plan.clone(), ..Default::default() };

    // ---- Aturan per mode & koneksi Read-Only (sebelum menyentuh server)
    let ro_conn = store::get(&spec.conn_id).ok().filter(|c| c.read_only);
    if let Some(cfg) = &ro_conn {
        if let Some((s, c)) = plan.iter().find(|(_, c)| !matches!(c.kind.as_str(), "read" | "use")) {
            return Err(format!("Koneksi '{}' dalam mode Hanya-Baca (Read-Only): perintah {} diblokir.\n{s}", cfg.name, c.kind));
        }
    }
    // Paksa mode DB-level "read" bila profil Read-Only (mencegah fungsi tulis / bypass mode auto & tx).
    let mut eff_spec = spec.clone();
    if ro_conn.is_some() {
        eff_spec.mode = "read".into();
    }
    let mode = eff_spec.mode.as_str();
    if mode == "read" {
        if let Some((s, c)) = plan.iter().find(|(_, c)| !matches!(c.kind.as_str(), "read" | "use")) {
            out.blocked = Some(format!(
                "Mode \"Baca saja\" hanya mengizinkan SELECT/SHOW/DESCRIBE/EXPLAIN. Statement ini bertipe {}:\n{s}\n\nGanti mode ke \"Transaksi\" untuk mengubah data.",
                c.kind
            ));
            return Ok(out);
        }
    }
    if mode == "tx" {
        if let Some((s, _)) = plan.iter().find(|(_, c)| c.kind == "tx") {
            out.blocked =
                Some(format!("Di mode \"Transaksi\", gunakan tombol Commit/Rollback — jangan menulis BEGIN/COMMIT/ROLLBACK sendiri:\n{s}"));
            return Ok(out);
        }
    }
    // Tabel non-transaksional (MyISAM/Aria/…): perubahan langsung permanen walau di mode Transaksi.
    let mut plan = plan;
    if mode != "read" && plan.iter().any(|(_, c)| c.kind == "write") {
        if let Ok(cfg) = store::get(&spec.conn_id) {
            if cfg.is_mysql_family() {
                if let Ok(mut pc) = db::pooled(&cfg) {
                    for (i, s) in stmts.iter().enumerate() {
                        if plan[i].1.kind != "write" {
                            continue;
                        }
                        for (d, t) in referenced_tables(s) {
                            let schema = d.unwrap_or_else(|| spec.db.clone());
                            if schema.is_empty() {
                                continue;
                            }
                            let eng: Option<Option<String>> = pc
                                .exec_first(
                                    "SELECT ENGINE FROM information_schema.TABLES WHERE TABLE_SCHEMA=? AND TABLE_NAME=?",
                                    (&schema, &t),
                                )
                                .unwrap_or(None);
                            if let Some(Some(e)) = eng {
                                if !e.eq_ignore_ascii_case("InnoDB") {
                                    let msg = format!(
                                        "Tabel {schema}.{t} ber-engine {e} (non-transaksional): perubahan LANGSUNG PERMANEN{}",
                                        if mode == "tx" { " — tombol Rollback TIDAK bisa membatalkannya." } else { "." }
                                    );
                                    let c = &mut plan[i].1;
                                    c.risk = Some(match &c.risk {
                                        Some(r) => format!("{r} {msg}"),
                                        None => msg,
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }
        out.plan = plan.clone();
    }
    let needs = mode != "read" && plan.iter().any(|(_, c)| matches!(c.kind.as_str(), "write" | "ddl" | "other") || c.risk.is_some());
    if needs && !spec.confirmed {
        out.needs_confirm = true;
        out.in_tx = session_in_tx(&spec.session);
        return Ok(out);
    }

    // ---- Ambil sesi (eksklusif)
    {
        let mut b = busy().lock().unwrap_or_else(|e| e.into_inner());
        if !b.insert(spec.session.clone()) {
            return Err("Query sebelumnya di tab ini masih berjalan.".into());
        }
    }
    let _guard = BusyGuard(spec.session.clone());
    let cfg = store::get(&spec.conn_id)?;
    let fp = fingerprint(&cfg);
    let existing = sessions().lock().unwrap_or_else(|e| e.into_inner()).remove(&spec.session);
    let mut sess = match existing {
        Some(s) if s.cfg_fp == fp => s,
        Some(s) if s.in_tx => {
            sessions().lock().unwrap_or_else(|e| e.into_inner()).insert(spec.session.clone(), s);
            return Err("Masih ada transaksi terbuka di koneksi sebelumnya. Commit atau Rollback dulu sebelum ganti koneksi.".into());
        }
        _ => {
            let conn = match cfg.engine_kind() {
                crate::driver::Engine::MariaDb | crate::driver::Engine::MySql => SessionConn::MySql(db::connect(&cfg, None)?),
                crate::driver::Engine::Postgres => SessionConn::Postgres(Box::new(crate::driver::pg::connect(&cfg)?)),
                crate::driver::Engine::Sqlite => SessionConn::Sqlite(crate::driver::sqlite::connect(&cfg)?),
            };
            Session { conn, cfg_fp: fp, db: String::new(), in_tx: false }
        }
    };
    if mode == "read" && sess.in_tx {
        sessions().lock().unwrap_or_else(|e| e.into_inner()).insert(spec.session.clone(), sess);
        return Err("Ada transaksi terbuka. Commit atau Rollback dulu sebelum memakai mode \"Baca saja\".".into());
    }

    let cancel_handle = match &sess.conn {
        SessionConn::MySql(c) => RunningCancel::MySql(cfg.clone(), c.connection_id()),
        SessionConn::Postgres(c) => RunningCancel::Postgres(c.cancel_token(), cfg.clone()),
        SessionConn::Sqlite(c) => RunningCancel::Sqlite(std::sync::Arc::new(c.get_interrupt_handle())),
    };
    running().lock().unwrap_or_else(|e| e.into_inner()).insert(spec.session.clone(), cancel_handle);

    let (res, healthy) = match &mut sess.conn {
        SessionConn::Postgres(client) => {
            let r = crate::driver::pg::exec_query_session(client, &mut sess.db, &mut sess.in_tx, &eff_spec, &stmts, &plan, max_rows);
            let ok = !client.is_closed();
            (r, ok)
        }
        SessionConn::Sqlite(conn) => {
            let r = crate::driver::sqlite::exec_query_session(conn, &mut sess.db, &mut sess.in_tx, &eff_spec, &stmts, &plan, max_rows);
            (r, true)
        }
        SessionConn::MySql(conn) => {
            let t0 = Instant::now();
            let mut my_out = out;
            let res = (|| -> Result<(), String> {
                if !spec.db.is_empty() && spec.db != sess.db {
                    conn.query_drop(format!("USE {}", db::q(&spec.db))).map_err(db::err)?;
                    sess.db = spec.db.clone();
                }
                db::enforce_strict(conn)?;
                match mode {
                    "read" => conn.query_drop("START TRANSACTION READ ONLY").map_err(db::err)?,
                    "tx" if !sess.in_tx => {
                        conn.query_drop("START TRANSACTION").map_err(db::err)?;
                        sess.in_tx = true;
                    }
                    _ => {}
                }
                let stop = spec.stop_on_error.unwrap_or(true);
                for (i, s) in stmts.iter().enumerate() {
                    let mut r =
                        StmtResult { index: i, sql: preview(s), kind: plan[i].1.kind.clone(), full_sql: s.clone(), ..Default::default() };
                    let st = Instant::now();
                    if let Err(e) = exec_one(conn, s, if stmts.len() == 1 { spec.offset } else { 0 }, max_rows, &mut r) {
                        r.error = Some(e);
                    }
                    r.ms = st.elapsed().as_millis();
                    if r.error.is_none() && !r.columns.is_empty() {
                        let cur_db = sess.db.clone();
                        let set = crate::grid::edit_info(conn, s, &cur_db, &r.col_meta);
                        r.set_edit(set);
                    }
                    if plan[i].1.kind == "use" {
                        if let Ok(Some(d)) = conn.query_first::<Option<String>, _>("SELECT DATABASE()") {
                            sess.db = d.unwrap_or_default();
                        }
                    }
                    if mode == "tx" && plan[i].1.kind == "ddl" && r.error.is_none() {
                        // DDL meng-commit transaksi secara implisit; mulai transaksi baru agar sisa statement tetap tertahan.
                        r.info = format!("{} Catatan: DDL meng-commit transaksi secara otomatis.", r.info).trim().to_string();
                        conn.query_drop("START TRANSACTION").map_err(db::err)?;
                    }
                    let failed = r.error.is_some();
                    my_out.results.push(r);
                    if failed && stop {
                        my_out.not_run = stmts.len() - i - 1;
                        break;
                    }
                }
                Ok(())
            })();
            if mode == "read" {
                let _ = conn.query_drop("ROLLBACK");
            }
            my_out.total_ms = t0.elapsed().as_millis();
            my_out.in_tx = sess.in_tx;
            let ok = conn.ping().is_ok();
            (res.map(|()| my_out), ok)
        }
    };

    if healthy {
        sessions().lock().unwrap_or_else(|e| e.into_inner()).insert(spec.session.clone(), sess);
    }
    let mut final_out = res?;
    if !healthy {
        final_out.in_tx = false;
    }
    Ok(final_out)
}

fn session_in_tx(session: &str) -> bool {
    sessions().lock().unwrap_or_else(|e| e.into_inner()).get(session).map(|s| s.in_tx).unwrap_or(false)
}

/// Selesaikan transaksi sesi: commit = true untuk COMMIT, false untuk ROLLBACK.
/// Mengembalikan peringatan bila ROLLBACK tidak bisa membatalkan semuanya (tabel non-transaksional).
pub fn finish(session: &str, commit: bool) -> Result<Option<String>, String> {
    if busy().lock().unwrap_or_else(|e| e.into_inner()).contains(session) {
        return Err("Query masih berjalan — tunggu selesai atau batalkan dulu.".into());
    }
    let mut map = sessions().lock().unwrap_or_else(|e| e.into_inner());
    let s = map.get_mut(session).ok_or("Tidak ada sesi aktif.")?;
    let cmd = if commit { "COMMIT" } else { "ROLLBACK" };
    let warn = match &mut s.conn {
        SessionConn::MySql(conn) => {
            conn.query_drop(cmd).map_err(db::err)?;
            if !commit {
                let warns: Vec<mysql::Row> = conn.query("SHOW WARNINGS").unwrap_or_default();
                if warns.iter().any(|w| db::row_strings(w).get(1).cloned().flatten().as_deref() == Some("1196")) {
                    Some(
                        "Sebagian perubahan TIDAK bisa dibatalkan karena mengenai tabel non-transaksional (MyISAM/Aria). Perubahan pada tabel InnoDB sudah dibatalkan."
                            .into(),
                    )
                } else {
                    None
                }
            } else {
                None
            }
        }
        SessionConn::Postgres(client) => {
            client.batch_execute(cmd).map_err(|e| e.to_string())?;
            None
        }
        SessionConn::Sqlite(conn) => {
            conn.execute_batch(cmd).map_err(|e| e.to_string())?;
            None
        }
    };
    s.in_tx = false;
    Ok(warn)
}

/// Mulai transaksi eksplisit untuk sesi tertentu (mis. tab Data di DB Designer).
pub fn begin_tx(session: &str, conn_id: &str, db: &str) -> Result<(), String> {
    store::require_writable(conn_id, "mulai transaksi")?;
    let _guard = claim(session)?;
    let cfg = store::get(conn_id)?;
    let fp = fingerprint(&cfg);

    let existing = sessions().lock().unwrap_or_else(|e| e.into_inner()).remove(session);
    if let Some(mut s) = existing {
        if s.in_tx {
            if s.cfg_fp == fp {
                if !db.is_empty() && s.db != db {
                    if let SessionConn::MySql(conn) = &mut s.conn {
                        conn.query_drop(format!("USE {}", db::q(db))).map_err(db::err)?;
                    }
                    s.db = db.to_string();
                }
                sessions().lock().unwrap_or_else(|e| e.into_inner()).insert(session.to_string(), s);
                return Ok(());
            }
            sessions().lock().unwrap_or_else(|e| e.into_inner()).insert(session.to_string(), s);
            return Err(
                "Masih ada transaksi terbuka di koneksi sebelumnya. Commit atau Rollback dulu sebelum memulai transaksi baru.".into()
            );
        }
    }

    let mut conn = match cfg.engine_kind() {
        crate::driver::Engine::MariaDb | crate::driver::Engine::MySql => SessionConn::MySql(db::connect_found_rows(&cfg)?),
        crate::driver::Engine::Postgres => SessionConn::Postgres(Box::new(crate::driver::pg::connect(&cfg)?)),
        crate::driver::Engine::Sqlite => SessionConn::Sqlite(crate::driver::sqlite::connect(&cfg)?),
    };
    match &mut conn {
        SessionConn::MySql(c) => {
            if !db.is_empty() {
                c.query_drop(format!("USE {}", db::q(db))).map_err(db::err)?;
            }
            db::enforce_strict(c)?;
            c.query_drop("START TRANSACTION").map_err(db::err)?;
        }
        SessionConn::Postgres(client) => {
            client.batch_execute("BEGIN").map_err(|e| crate::driver::pg::pg_error(&cfg, e.to_string()))?;
        }
        SessionConn::Sqlite(c) => {
            c.execute_batch("BEGIN IMMEDIATE").map_err(|e| format!("SQLite: {e}"))?;
        }
    }
    sessions()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(session.to_string(), Session { conn, cfg_fp: fp, db: db.to_string(), in_tx: true });
    Ok(())
}

/// Jalankan operasi pada koneksi sesi yang sedang memiliki transaksi terbuka.
pub(crate) fn with_open_tx<T, F>(session: &str, conn_id: &str, f: F) -> Result<T, String>
where
    F: FnOnce(&mut SessionConn) -> Result<T, String>,
{
    let _guard = claim(session)?;
    let cfg = store::get(conn_id)?;
    let fp = fingerprint(&cfg);
    let mut sess = {
        let mut map = sessions().lock().unwrap_or_else(|e| e.into_inner());
        let s = map.remove(session).ok_or("Tidak ada transaksi terbuka.")?;
        if !s.in_tx {
            map.insert(session.to_string(), s);
            return Err("Sesi tidak sedang dalam transaksi terbuka.".into());
        }
        if s.cfg_fp != fp {
            map.insert(session.to_string(), s);
            return Err("Transaksi terbuka berasal dari koneksi berbeda.".into());
        }
        s
    };
    let out = f(&mut sess.conn);
    let healthy = match &mut sess.conn {
        SessionConn::MySql(conn) => conn.ping().is_ok(),
        SessionConn::Postgres(client) => !client.is_closed(),
        SessionConn::Sqlite(_) => true,
    };
    if healthy {
        sessions().lock().unwrap_or_else(|e| e.into_inner()).insert(session.to_string(), sess);
    }
    out
}

pub fn cancel(session: &str) {
    let r = running().lock().unwrap_or_else(|e| e.into_inner()).get(session).cloned();
    match r {
        Some(RunningCancel::MySql(cfg, id)) => {
            if let Ok(mut k) = db::connect(&cfg, None) {
                let _ = k.query_drop(format!("KILL QUERY {id}"));
            }
        }
        Some(RunningCancel::Postgres(token, cfg)) => {
            crate::driver::pg::cancel_query(&cfg, &token);
        }
        Some(RunningCancel::Sqlite(handle)) => {
            handle.interrupt();
        }
        None => {}
    }
}

pub fn close(session: &str) {
    if let Some(mut s) = sessions().lock().unwrap_or_else(|e| e.into_inner()).remove(session) {
        match &mut s.conn {
            SessionConn::MySql(conn) => {
                let _ = conn.query_drop("ROLLBACK");
            }
            SessionConn::Postgres(client) => {
                let _ = client.batch_execute("ROLLBACK");
            }
            SessionConn::Sqlite(conn) => {
                let _ = conn.execute_batch("ROLLBACK");
            }
        }
    }
}

/// Ada sesi query yang masih memegang transaksi terbuka?
pub fn any_open_tx() -> bool {
    sessions().lock().unwrap_or_else(|e| e.into_inner()).values().any(|s| s.in_tx)
}

pub fn status(session: &str) -> bool {
    session_in_tx(session)
}

// --------------------------------------------------------------------------
// Query tersimpan & riwayat (disimpan lokal di folder aplikasi)
// --------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SavedQuery {
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub sql: String,
    #[serde(default)]
    pub conn_id: String,
    #[serde(default)]
    pub db: String,
    #[serde(default)]
    pub updated: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct HistoryItem {
    pub sql: String,
    pub conn_id: String,
    pub db: String,
    pub mode: String,
    pub at: String,
    pub ok: bool,
    pub ms: u128,
    pub summary: String,
}

fn read_json<T: serde::de::DeserializeOwned + Default>(file: &str) -> T {
    std::fs::read_to_string(store::app_dir().join(file)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn write_json<T: Serialize>(file: &str, v: &T) -> Result<(), String> {
    store::write_private(&store::app_dir().join(file), &serde_json::to_string_pretty(v).map_err(|e| e.to_string())?)
}

pub fn saved_list() -> Vec<SavedQuery> {
    let mut v: Vec<SavedQuery> = read_json("queries.json");
    v.sort_by_key(|a| a.name.to_lowercase());
    v
}

pub fn saved_save(mut q: SavedQuery) -> Result<SavedQuery, String> {
    if q.name.trim().is_empty() {
        return Err("Nama query wajib diisi.".into());
    }
    q.name = q.name.trim().to_string();
    let mut all: Vec<SavedQuery> = read_json("queries.json");
    if q.id.is_empty() {
        q.id = store::new_id("q");
    }
    if all.iter().any(|x| x.id != q.id && x.name.eq_ignore_ascii_case(&q.name)) {
        return Err(format!("Sudah ada query bernama '{}'.", q.name));
    }
    q.updated = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    match all.iter_mut().find(|x| x.id == q.id) {
        Some(slot) => *slot = q.clone(),
        None => all.push(q.clone()),
    }
    write_json("queries.json", &all)?;
    Ok(q)
}

pub fn saved_delete(id: &str) -> Result<(), String> {
    let mut all: Vec<SavedQuery> = read_json("queries.json");
    all.retain(|x| x.id != id);
    write_json("queries.json", &all)
}

pub fn history() -> Vec<HistoryItem> {
    read_json("history.json")
}

pub fn history_add(item: HistoryItem) {
    let mut all: Vec<HistoryItem> = read_json("history.json");
    all.insert(0, item);
    all.truncate(200);
    let _ = write_json("history.json", &all);
}

pub fn history_clear() -> Result<(), String> {
    write_json("history.json", &Vec::<HistoryItem>::new())
}

/// Jalankan + catat ke riwayat (dipanggil dari dispatch).
pub fn run_logged(spec: &RunSpec) -> Result<RunResult, String> {
    let r = run(spec);
    let executed = spec.offset == 0
        && match &r {
            // halaman berikutnya bukan eksekusi baru → tidak masuk riwayat
            Ok(x) => !x.needs_confirm && x.blocked.is_none(),
            Err(_) => true,
        };
    if executed {
        let (ok, ms, summary) = match &r {
            Ok(x) => {
                let errs = x.results.iter().filter(|s| s.error.is_some()).count();
                (
                    errs == 0,
                    x.total_ms,
                    format!("{} statement{}", x.results.len(), if errs > 0 { format!(", {errs} error") } else { String::new() }),
                )
            }
            Err(e) => (false, 0, e.lines().next().unwrap_or("").to_string()),
        };
        history_add(HistoryItem {
            sql: spec.sql.chars().take(20000).collect(),
            conn_id: spec.conn_id.clone(),
            db: spec.db.clone(),
            mode: spec.mode.clone(),
            at: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
            ok,
            ms,
            summary,
        });
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_handles_quotes_comments_and_delimiter() {
        let sql = "SELECT 'a;b', \"c;d\", `e;f` FROM t; -- komentar; tidak dipisah\nSELECT 2 /* ; */;\n\nDELIMITER $$\nCREATE PROCEDURE p() BEGIN SELECT 1; SELECT 2; END$$\nDELIMITER ;\nSELECT 'it''s'";
        let s = split_sql(sql);
        assert_eq!(s.len(), 4, "{s:#?}");
        assert_eq!(s[0], "SELECT 'a;b', \"c;d\", `e;f` FROM t");
        assert!(s[1].starts_with("-- komentar; tidak dipisah\nSELECT 2"));
        assert_eq!(s[2], "CREATE PROCEDURE p() BEGIN SELECT 1; SELECT 2; END");
        assert_eq!(s[3], "SELECT 'it''s'");
        assert!(split_sql("  -- hanya komentar\n ; ").is_empty());
    }

    #[test]
    fn classify_statements() {
        assert_eq!(classify("select * from t").kind, "read");
        assert_eq!(classify("-- x\n(SELECT 1)").kind, "read");
        assert_eq!(classify("WITH a AS (SELECT 1) SELECT * FROM a").kind, "read");
        assert_eq!(classify("SELECT * FROM t INTO OUTFILE '/tmp/x'").kind, "write");
        assert!(classify("DELETE FROM t").risk.is_some());
        assert!(classify("DELETE FROM t WHERE id = 1").risk.is_none());
        assert!(classify("UPDATE t SET a = 'WHERE'").risk.is_some(), "WHERE di dalam string tidak dihitung");
        assert_eq!(classify("DROP TABLE t").kind, "ddl");
        assert!(classify("TRUNCATE t").risk.is_some());
        assert_eq!(classify("CREATE TABLE x (id INT)").kind, "ddl");
        assert_eq!(classify("COMMIT").kind, "tx");
        assert_eq!(classify("USE app").kind, "use");
        assert_eq!(classify("SHOW TABLES").kind, "read");
        assert_eq!(classify("EXPLAIN SELECT 1").kind, "read");
        assert_eq!(classify("WITH d AS (DELETE FROM t RETURNING *) SELECT * FROM d").kind, "write");
        assert!(classify("WITH d AS (DELETE FROM t RETURNING *) SELECT * FROM d").risk.is_some());
        assert_eq!(classify("WITH c AS (SELECT 1) DELETE FROM t").kind, "write");
        assert_eq!(classify("WITH c AS (SELECT 1) UPDATE t SET a = 1").kind, "write");
        assert_eq!(classify("WITH c AS (SELECT 1) INSERT INTO t VALUES (1)").kind, "write");
        assert_eq!(classify("EXPLAIN ANALYZE DELETE FROM t").kind, "write");
        assert!(classify("EXPLAIN ANALYZE DELETE FROM t").risk.is_some());
        assert_eq!(classify("EXPLAIN ANALYZE SELECT 1").kind, "read");
        assert_eq!(classify("EXPLAIN (ANALYZE, BUFFERS) UPDATE t SET a = 1").kind, "write");
        assert_eq!(classify("EXPLAIN ANALYZE WITH d AS (DELETE FROM t RETURNING *) SELECT * FROM d").kind, "write");
        assert_eq!(classify("EXPLAIN DELETE FROM t").kind, "read");
        assert_eq!(
            referenced_tables("DELETE a FROM `legacy`.`pelanggan` a JOIN kota k ON k.id=a.kota WHERE a.nama='FROM x'"),
            vec![(None, "kota".to_string()), (Some("legacy".to_string()), "pelanggan".to_string())]
        );
        assert_eq!(referenced_tables("INSERT IGNORE INTO t2 SELECT * FROM t1"), vec![(None, "t1".to_string()), (None, "t2".to_string())]);
        assert_eq!(referenced_tables("UPDATE LOW_PRIORITY t SET a=1"), vec![]);
        assert_eq!(referenced_tables("SELECT * FROM \"public\".\"users\""), vec![(Some("public".to_string()), "users".to_string())]);
        assert_eq!(classify("PRAGMA table_info(users)").kind, "read");
        assert_eq!(classify("PRAGMA foreign_keys = ON").kind, "write");
    }

    #[test]
    fn split_handles_pg_dollar_quotes() {
        let sql = "CREATE FUNCTION f() RETURNS int AS $$ BEGIN RETURN 1; END; $$ LANGUAGE plpgsql;\n\
                   SELECT $tag$a;b$tag$;\nSELECT 3;";
        let s = split_sql(sql);
        assert_eq!(s.len(), 3, "{s:#?}");
        assert!(s[0].contains("RETURN 1; END;"));
        assert_eq!(s[1], "SELECT $tag$a;b$tag$");
        assert_eq!(s[2], "SELECT 3");
    }

    #[test]
    fn read_only_conn_blocks_writes_and_allows_select() {
        let db_path = std::env::temp_dir().join("tautdb_ro_query_test.sqlite");
        let _ = std::fs::remove_file(&db_path);
        rusqlite::Connection::open(&db_path).unwrap();
        let conn_id = "test_ro_sqlite_q";
        {
            let mut list = store::TEST_CONNS.lock().unwrap_or_else(|e| e.into_inner());
            list.retain(|c| c.id != conn_id);
            list.push(store::ConnConfig {
                id: conn_id.into(),
                name: "Prod RO".into(),
                engine: "sqlite".into(),
                host: db_path.to_string_lossy().into_owned(),
                read_only: true,
                ..Default::default()
            });
        }
        let mk = |sql: &str, mode: &str| RunSpec {
            session: "ro_s".into(),
            conn_id: conn_id.into(),
            db: "".into(),
            sql: sql.into(),
            mode: mode.into(),
            confirmed: true,
            stop_on_error: Some(true),
            max_rows: 100,
            offset: 0,
        };
        let err = run(&mk("CREATE TABLE x (id INT)", "auto")).unwrap_err();
        assert!(err.contains("Hanya-Baca") && err.contains("Prod RO"), "{err}");
        let err_w = run(&mk("INSERT INTO x VALUES (1)", "tx")).unwrap_err();
        assert!(err_w.contains("Hanya-Baca"), "{err_w}");
        let err_cte = run(&mk("WITH d AS (DELETE FROM x RETURNING *) SELECT * FROM d", "auto")).unwrap_err();
        assert!(err_cte.contains("Hanya-Baca"), "{err_cte}");
        let err_cte_tx = run(&mk("WITH c AS (SELECT 1) DELETE FROM x", "tx")).unwrap_err();
        assert!(err_cte_tx.contains("Hanya-Baca"), "{err_cte_tx}");
        let err_ex = run(&mk("EXPLAIN ANALYZE DELETE FROM x", "auto")).unwrap_err();
        assert!(err_ex.contains("Hanya-Baca"), "{err_ex}");
        let ok_r = run(&mk("SELECT 42 AS n", "read")).unwrap();
        assert!(ok_r.blocked.is_none());
        assert_eq!(ok_r.results[0].rows[0][0].as_deref(), Some("42"));
        // Mode "tx" dan "auto" pada profil Read-Only dipaksa menjadi mode "read" di level DB (tidak membuka transaksi tulis).
        let ok_tx_forced = run(&mk("SELECT 42 AS n", "tx")).unwrap();
        assert!(!ok_tx_forced.in_tx);
        let ok_auto_forced = run(&mk("SELECT 42 AS n", "auto")).unwrap();
        assert!(!ok_auto_forced.in_tx);
        store::TEST_CONNS.lock().unwrap_or_else(|e| e.into_inner()).retain(|c| c.id != conn_id);
        let _ = std::fs::remove_file(&db_path);
    }
}
