//! Mesin transfer tabel → tabel lintas engine (`MariaDB`, `MySQL`, `PostgreSQL`, `SQLite`)
//! dengan validasi struktur & isi data, transformasi, lookup 1–2 langkah, ganti nilai,
//! pilih kolom terisi pertama, penulisan batch transaksional, dan verifikasi checksum CRC32.

use crate::db::{self, ColInfo};
use crate::driver::{self, Engine};
use crate::store::ConnConfig;
use crate::transfer::{self, ColVerify, FfConflict, Fix, Issue, Mapping, Preflight, Progress, Report, SourceJoin, TransferSpec, CANCEL};
use mysql::prelude::*;
use mysql::{Conn as MyConn, Params, Value as MyValue};
use postgres::{types::ToSql, Client as PgClient, Row as PgRow};
use rusqlite::types::{Value as SqliteValue, ValueRef};
use rusqlite::{params_from_iter, Connection as SqliteConn};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Mutex, OnceLock};

// --------------------------------------------------------------------------
// Pembatalan koneksi PostgreSQL yang sedang berjalan
// --------------------------------------------------------------------------

static PG_RUNNING: OnceLock<Mutex<Vec<(usize, ConnConfig, postgres::CancelToken)>>> = OnceLock::new();
static PG_SEQ: OnceLock<Mutex<usize>> = OnceLock::new();

fn pg_running() -> &'static Mutex<Vec<(usize, ConnConfig, postgres::CancelToken)>> {
    PG_RUNNING.get_or_init(|| Mutex::new(Vec::new()))
}

fn next_pg_token_id() -> usize {
    let m = PG_SEQ.get_or_init(|| Mutex::new(1));
    let mut g = m.lock().unwrap_or_else(|e| e.into_inner());
    let id = *g;
    *g += 1;
    id
}

pub(crate) struct PgRunGuard(Vec<usize>);

impl PgRunGuard {
    fn new(items: Vec<(usize, ConnConfig, postgres::CancelToken)>) -> Self {
        let ids: Vec<usize> = items.iter().map(|(id, _, _)| *id).collect();
        pg_running().lock().unwrap_or_else(|e| e.into_inner()).extend(items);
        PgRunGuard(ids)
    }
}

impl Drop for PgRunGuard {
    fn drop(&mut self) {
        if !self.0.is_empty() {
            pg_running().lock().unwrap_or_else(|e| e.into_inner()).retain(|(id, _, _)| !self.0.contains(id));
        }
    }
}

/// Batalkan seluruh query PostgreSQL yang sedang berjalan dari job transfer.
pub fn cancel_running() {
    let items: Vec<(ConnConfig, postgres::CancelToken)> =
        pg_running().lock().unwrap_or_else(|e| e.into_inner()).iter().map(|(_, c, t)| (c.clone(), t.clone())).collect();
    for (c, tok) in items {
        driver::pg::cancel_query(&c, &tok);
    }
}

// --------------------------------------------------------------------------
// Nilai lintas engine & kanonikalisasi checksum CRC32
// --------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum XVal {
    Null,
    Bool(bool),
    Int(i64),
    UInt(u64),
    Float(f64),
    Text(String),
    Bytes(Vec<u8>),
    /// Kolom BIT: nilai (paling banyak 64 bit) dan lebar deklarasinya.
    Bits(u64, usize),
}

impl XVal {
    pub fn is_null(&self) -> bool {
        matches!(self, XVal::Null)
    }

    pub fn to_display(&self) -> Option<String> {
        match self {
            XVal::Null => None,
            XVal::Bool(b) => Some(if *b { "true" } else { "false" }.into()),
            XVal::Int(i) => Some(i.to_string()),
            XVal::UInt(u) => Some(u.to_string()),
            XVal::Float(f) => Some(format_float(*f)),
            XVal::Text(s) => Some(s.clone()),
            XVal::Bytes(b) => Some(String::from_utf8_lossy(b).into_owned()),
            XVal::Bits(n, _) => Some(n.to_string()),
        }
    }

    pub fn to_text_lossy(&self) -> String {
        self.to_display().unwrap_or_default()
    }

    fn as_bool_opt(&self) -> Option<bool> {
        match self {
            XVal::Bool(b) => Some(*b),
            XVal::Int(1) | XVal::UInt(1) => Some(true),
            XVal::Int(0) | XVal::UInt(0) => Some(false),
            XVal::Float(f) if *f == 1.0 => Some(true),
            XVal::Float(f) if *f == 0.0 => Some(false),
            XVal::Text(s) => parse_bool_text(s),
            XVal::Bytes(b) => parse_bool_text(&String::from_utf8_lossy(b)),
            XVal::Bits(n @ (0 | 1), _) => Some(*n == 1),
            _ => None,
        }
    }

    /// Representasi byte kanonik berdasarkan kelas & jenis kolom tujuan sehingga nilai yang setara
    /// di MariaDB/MySQL, PostgreSQL, dan SQLite menghasilkan checksum CRC32 yang identik.
    pub fn canonical_bytes(&self, tgt_class: &str, tgt_is_bool: bool) -> Vec<u8> {
        if self.is_null() {
            return vec![0u8];
        }
        if tgt_class == "bin" {
            let raw = match self {
                XVal::Bytes(b) => b.as_slice(),
                XVal::Bits(n, w) => return to_upper_hex(&bits_bytes(*n, *w)).into_bytes(),
                _ => return to_upper_hex(self.to_text_lossy().as_bytes()).into_bytes(),
            };
            return to_upper_hex(raw).into_bytes();
        }
        if tgt_is_bool {
            if let Some(b) = self.as_bool_opt() {
                return if b { b"1".to_vec() } else { b"0".to_vec() };
            }
        }
        match tgt_class {
            "date" => normalize_date_canon(&self.to_text_lossy()).into_bytes(),
            "num" => match self {
                XVal::Bool(b) => {
                    if *b {
                        b"1".to_vec()
                    } else {
                        b"0".to_vec()
                    }
                }
                _ => normalize_num_canon(&self.to_text_lossy()).into_bytes(),
            },
            _ => self.to_text_lossy().into_bytes(),
        }
    }

    fn to_mysql_value(&self, tgt_class: &str, tgt_is_bool: bool, tgt_is_bit: bool) -> MyValue {
        match self {
            XVal::Null => MyValue::NULL,
            XVal::Bool(b) => MyValue::Int(if *b { 1 } else { 0 }),
            XVal::Int(i) => MyValue::Int(*i),
            XVal::UInt(u) => MyValue::UInt(*u),
            XVal::Float(f) => MyValue::Double(*f),
            XVal::Bytes(b) => MyValue::Bytes(b.clone()),
            XVal::Bits(n, w) if tgt_class == "bin" => MyValue::Bytes(bits_bytes(*n, *w)),
            XVal::Bits(n, _) => MyValue::UInt(*n),
            // BIT menerima string sebagai byte mentah: teks "5" akan tersimpan sebagai 53.
            XVal::Text(s) if tgt_is_bit && s.trim().parse::<u64>().is_ok() => MyValue::UInt(s.trim().parse().unwrap_or_default()),
            XVal::Text(s) => {
                if tgt_is_bool {
                    if let Some(b) = parse_bool_text(s) {
                        return MyValue::Int(if b { 1 } else { 0 });
                    }
                }
                if tgt_class == "date" {
                    return MyValue::Bytes(strip_mysql_utc_date(s).into_bytes());
                }
                MyValue::Bytes(s.as_bytes().to_vec())
            }
        }
    }

    fn to_pg_text_param(&self, tgt_is_bool: bool) -> Option<String> {
        match self {
            XVal::Null => None,
            XVal::Bool(b) => Some(
                if tgt_is_bool {
                    if *b {
                        "true"
                    } else {
                        "false"
                    }
                } else {
                    if *b {
                        "1"
                    } else {
                        "0"
                    }
                }
                .into(),
            ),
            XVal::Int(i) => {
                if tgt_is_bool {
                    Some(if *i != 0 { "true" } else { "false" }.into())
                } else {
                    Some(i.to_string())
                }
            }
            XVal::UInt(u) => {
                if tgt_is_bool {
                    Some(if *u != 0 { "true" } else { "false" }.into())
                } else {
                    Some(u.to_string())
                }
            }
            XVal::Float(f) => Some(format_float(*f)),
            XVal::Text(s) => {
                if tgt_is_bool {
                    if let Some(b) = parse_bool_text(s) {
                        return Some(if b { "true" } else { "false" }.into());
                    }
                }
                Some(s.clone())
            }
            XVal::Bytes(b) => Some(String::from_utf8_lossy(b).into_owned()),
            XVal::Bits(n, _) if tgt_is_bool => Some(if *n != 0 { "true" } else { "false" }.into()),
            XVal::Bits(n, _) => Some(n.to_string()),
        }
    }

    /// Nilai untuk kolom PostgreSQL `bit(n)` / `bit varying`: deretan 0/1, diisi nol di kiri sampai lebar kolom
    /// (CAST teks → bit(n) justru mengisi di kanan, sehingga nilainya berubah).
    fn to_pg_bit_param(&self, tgt: &ColInfo) -> Option<String> {
        let (n, src_width) = match self {
            XVal::Null => return None,
            XVal::Bool(b) => (u64::from(*b), 1),
            XVal::Int(i) if *i >= 0 => (*i as u64, 1),
            XVal::UInt(u) => (*u, 1),
            XVal::Bits(n, w) => (*n, *w),
            other => return other.to_pg_text_param(false),
        };
        let width = if is_varbit(tgt) { src_width } else { bit_width(&tgt.col_type) };
        Some(format!("{n:0width$b}"))
    }

    fn to_pg_bytea_param(&self) -> Option<Vec<u8>> {
        match self {
            XVal::Null => None,
            XVal::Bytes(b) => Some(b.clone()),
            XVal::Bits(n, w) => Some(bits_bytes(*n, *w)),
            other => Some(other.to_text_lossy().into_bytes()),
        }
    }

    fn to_sqlite_value(&self, tgt_class: &str, tgt_is_bool: bool) -> SqliteValue {
        match self {
            XVal::Null => SqliteValue::Null,
            XVal::Bool(b) => SqliteValue::Integer(if *b { 1 } else { 0 }),
            XVal::Int(i) => SqliteValue::Integer(*i),
            XVal::UInt(u) => i64::try_from(*u).map(SqliteValue::Integer).unwrap_or_else(|_| SqliteValue::Text(u.to_string())),
            XVal::Float(f) => SqliteValue::Real(*f),
            XVal::Bytes(b) => SqliteValue::Blob(b.clone()),
            XVal::Bits(n, w) if tgt_class == "bin" => SqliteValue::Blob(bits_bytes(*n, *w)),
            XVal::Bits(n, _) => i64::try_from(*n).map(SqliteValue::Integer).unwrap_or_else(|_| SqliteValue::Text(n.to_string())),
            XVal::Text(s) => {
                if tgt_is_bool {
                    if let Some(b) = parse_bool_text(s) {
                        return SqliteValue::Integer(if b { 1 } else { 0 });
                    }
                }
                if tgt_class == "num" {
                    let t = s.trim();
                    if let Ok(i) = t.parse::<i64>() {
                        return SqliteValue::Integer(i);
                    }
                    if !t.is_empty() && is_ascii_number(t) {
                        if let Ok(f) = t.parse::<f64>() {
                            return SqliteValue::Real(f);
                        }
                    }
                }
                SqliteValue::Text(s.clone())
            }
        }
    }
}

fn format_float(f: f64) -> String {
    if f == 0.0 {
        "0".into()
    } else {
        f.to_string()
    }
}

/// Kolom `bit(n)` (MariaDB/MySQL & PostgreSQL). `bit varying` ditangani terpisah oleh `is_varbit`.
fn is_bit(c: &ColInfo) -> bool {
    let t = c.col_type.to_lowercase();
    t == "bit" || t.starts_with("bit(")
}

fn is_varbit(c: &ColInfo) -> bool {
    let t = c.col_type.to_lowercase();
    t.starts_with("bit varying") || t.starts_with("varbit")
}

fn bit_width(col_type: &str) -> usize {
    col_type.split(['(', ')']).nth(1).and_then(|n| n.trim().parse().ok()).unwrap_or(1)
}

/// Byte big-endian selebar kolom BIT, sama dengan yang dikirim server MariaDB/MySQL.
fn bits_bytes(n: u64, width: usize) -> Vec<u8> {
    n.to_be_bytes()[8 - width.div_ceil(8).clamp(1, 8)..].to_vec()
}

/// Bentuk baku UUID (huruf kecil, bertanda hubung), seperti yang disimpan PostgreSQL. None bila bukan UUID.
fn canon_uuid(s: &str) -> Option<String> {
    let hex: String = s.trim().trim_start_matches('{').trim_end_matches('}').chars().filter(|c| *c != '-').collect();
    if hex.len() != 32 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let h = hex.to_ascii_lowercase();
    Some(format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..]))
}

fn to_upper_hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{b:02X}"));
    }
    s
}

fn parse_bool_text(s: &str) -> Option<bool> {
    match s.trim().to_ascii_lowercase().as_str() {
        "1" | "t" | "true" | "y" | "ya" | "yes" => Some(true),
        "0" | "f" | "false" | "n" | "tidak" | "tdk" | "no" => Some(false),
        _ => None,
    }
}

fn strip_mysql_utc_date(s: &str) -> String {
    let mut out = s.trim().replace('T', " ");
    for suf in ["+00:00", "+0000", "+00", "Z"] {
        if let Some(stripped) = out.strip_suffix(suf) {
            out = stripped.to_string();
            break;
        }
    }
    out
}

fn normalize_date_canon(s: &str) -> String {
    let mut out = strip_mysql_utc_date(s);
    if let Some(dot) = out.rfind('.') {
        let tail = &out[dot + 1..];
        if !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit()) {
            let trimmed_frac = tail.trim_end_matches('0');
            if trimmed_frac.is_empty() {
                out.truncate(dot);
            } else {
                out.truncate(dot + 1 + trimmed_frac.len());
            }
        }
    }
    // DATE dan DATETIME/TIMESTAMP tengah malam adalah nilai yang sama ("2024-01-01" = "2024-01-01 00:00:00").
    if let Some(day) = out.strip_suffix(" 00:00:00").filter(|d| d.contains('-')) {
        out = day.to_string();
    }
    out
}

fn normalize_num_canon(s: &str) -> String {
    let t = s.trim();
    if t.is_empty() || !is_ascii_number(t) {
        return t.to_string();
    }
    if t.contains(['e', 'E']) {
        if let Ok(f) = t.parse::<f64>() {
            return format_float(f);
        }
        return t.to_string();
    }
    let mut norm = if let Some((int_part, frac_part)) = t.split_once('.') {
        let frac = frac_part.trim_end_matches('0');
        if frac.is_empty() {
            int_part.to_string()
        } else {
            format!("{int_part}.{frac}")
        }
    } else {
        t.to_string()
    };
    if norm == "-0" {
        norm = "0".into();
    }
    norm
}

pub(crate) fn is_ascii_number(s: &str) -> bool {
    let s = s.trim();
    if s.is_empty() {
        return false;
    }
    let bytes = s.as_bytes();
    let mut i = 0usize;
    if bytes[i] == b'-' {
        i += 1;
        if i >= bytes.len() {
            return false;
        }
    }
    let mut digits = 0usize;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        digits += 1;
        i += 1;
    }
    if digits == 0 {
        return false;
    }
    if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        let mut frac = 0usize;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            frac += 1;
            i += 1;
        }
        if frac == 0 {
            return false;
        }
    }
    if i < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
        i += 1;
        if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
            i += 1;
        }
        let mut exp = 0usize;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            exp += 1;
            i += 1;
        }
        if exp == 0 {
            return false;
        }
    }
    i == bytes.len()
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut c = flate2::Crc::new();
    c.update(bytes);
    c.sum()
}

struct ChecksumAcc {
    col_sums: Vec<u128>,
    row_sum: u128,
}

impl ChecksumAcc {
    fn new(ncols: usize) -> Self {
        ChecksumAcc { col_sums: vec![0; ncols], row_sum: 0 }
    }

    fn push_row(&mut self, canon_cols: &[Vec<u8>]) {
        let mut row_buf = Vec::new();
        for (i, cb) in canon_cols.iter().enumerate() {
            self.col_sums[i] += crc32(cb) as u128;
            if i > 0 {
                row_buf.push(31u8);
            }
            row_buf.extend_from_slice(cb);
        }
        self.row_sum += crc32(&row_buf) as u128;
    }

    fn finish(self) -> (Vec<String>, String) {
        (self.col_sums.into_iter().map(|s| s.to_string()).collect(), self.row_sum.to_string())
    }
}

// --------------------------------------------------------------------------
// Abstraksi koneksi sumber & tujuan (MariaDB/MySQL, PostgreSQL, SQLite)
// --------------------------------------------------------------------------

pub(crate) struct PgConn {
    client: PgClient,
    in_tx: bool,
}

/// Foreign key: tabel `child_db.child` merujuk `parent`.
pub(crate) struct FkRef {
    pub child_db: String,
    pub child: String,
    pub parent: String,
}

pub(crate) enum EngineConn {
    MySql(MyConn),
    Pg(Box<PgConn>),
    Sqlite(SqliteConn),
}

struct SelectColSpec {
    sql_expr: String,
    is_bin: bool,
    is_bool: bool,
    is_bit: bool,
}

pub(crate) struct ConnBundle {
    pub(crate) conn: EngineConn,
    /// Nama engine dari profil koneksi (MariaDB atau MySQL) untuk teks ke pengguna. `EngineConn::engine()`
    /// sengaja menyamakan keluarga MySQL karena dialek SQL-nya sama; label ini membedakannya.
    label: &'static str,
    _mysql_guard: Option<transfer::Running>,
    _pg_guard: Option<PgRunGuard>,
}

pub(crate) fn open_conn(cfg: &ConnConfig, db_name: Option<&str>) -> Result<ConnBundle, String> {
    let engine = cfg.engine_kind();
    match engine {
        Engine::MariaDb | Engine::MySql => {
            let c = db::connect(cfg, db_name)?;
            let id = c.connection_id();
            Ok(ConnBundle {
                conn: EngineConn::MySql(c),
                label: engine.label(),
                _mysql_guard: Some(transfer::Running::new(&[(cfg, id)])),
                _pg_guard: None,
            })
        }
        Engine::Postgres => {
            let c = driver::pg::connect(cfg)?;
            let tok = c.cancel_token();
            let guard = PgRunGuard::new(vec![(next_pg_token_id(), cfg.clone(), tok)]);
            Ok(ConnBundle {
                conn: EngineConn::Pg(Box::new(PgConn { client: c, in_tx: false })),
                label: engine.label(),
                _mysql_guard: None,
                _pg_guard: Some(guard),
            })
        }
        Engine::Sqlite => {
            let c = driver::sqlite::connect(cfg)?;
            Ok(ConnBundle { conn: EngineConn::Sqlite(c), label: engine.label(), _mysql_guard: None, _pg_guard: None })
        }
    }
}

impl EngineConn {
    fn engine(&self) -> Engine {
        match self {
            EngineConn::MySql(_) => Engine::MySql,
            EngineConn::Pg(_) => Engine::Postgres,
            EngineConn::Sqlite(_) => Engine::Sqlite,
        }
    }

    pub(crate) fn columns(&mut self, db_name: &str, table: &str) -> Result<Vec<ColInfo>, String> {
        match self {
            EngineConn::MySql(c) => db::columns(c, db_name, table),
            EngineConn::Pg(p) => driver::pg::columns(&mut p.client, db_name, table),
            EngineConn::Sqlite(c) => driver::sqlite::columns(c, db_name, table),
        }
    }

    fn primary_key(&mut self, db_name: &str, table: &str) -> Result<Vec<String>, String> {
        match self {
            EngineConn::MySql(c) => db::primary_key(c, db_name, table),
            EngineConn::Pg(p) => driver::pg::primary_key(&mut p.client, db_name, table),
            EngineConn::Sqlite(c) => driver::sqlite::primary_key(c, db_name, table),
        }
    }

    fn table_engine_kind(&mut self, db_name: &str, table: &str) -> Result<String, String> {
        match self {
            EngineConn::MySql(c) => db::table_engine(c, db_name, table),
            EngineConn::Pg(p) => driver::pg::table_kind(&mut p.client, db_name, table),
            EngineConn::Sqlite(c) => driver::sqlite::table_kind(c, db_name, table),
        }
    }

    fn count_rows(&mut self, db_name: &str, table: &str) -> Result<u64, String> {
        match self {
            EngineConn::MySql(c) => db::count_rows(c, db_name, table),
            EngineConn::Pg(p) => driver::pg::count_rows(&mut p.client, db_name, table),
            EngineConn::Sqlite(c) => driver::sqlite::count_rows(c, db_name, table),
        }
    }

    /// Apakah tabel berisi minimal satu baris.
    pub(crate) fn has_rows(&mut self, db_name: &str, table: &str) -> Result<bool, String> {
        let e = self.engine();
        let sql = format!("SELECT 1 FROM {}.{} LIMIT 1", e.quote_ident(db_name), e.quote_ident(table));
        match self {
            EngineConn::MySql(c) => Ok(c.query_first::<u8, _>(sql).map_err(db::err)?.is_some()),
            EngineConn::Pg(p) => Ok(p.client.query_opt(&sql, &[]).map_err(driver::pg::pg_err)?.is_some()),
            EngineConn::Sqlite(c) => c.prepare(&sql).and_then(|mut st| st.exists([])).map_err(driver::sqlite::sq_err),
        }
    }

    /// Semua foreign key yang merujuk tabel di `db_name`, termasuk dari database/schema lain di server yang sama.
    pub(crate) fn foreign_keys_to(&mut self, db_name: &str) -> Result<Vec<FkRef>, String> {
        match self {
            EngineConn::MySql(c) => c
                .exec_map(
                    "SELECT DISTINCT TABLE_SCHEMA, TABLE_NAME, REFERENCED_TABLE_NAME FROM information_schema.KEY_COLUMN_USAGE \
                     WHERE REFERENCED_TABLE_SCHEMA = ?",
                    (db_name,),
                    |(child_db, child, parent)| FkRef { child_db, child, parent },
                )
                .map_err(db::err),
            EngineConn::Pg(p) => Ok(p
                .client
                .query(
                    "SELECT DISTINCT cn.nspname::text, c.relname::text, p.relname::text FROM pg_constraint k \
                     JOIN pg_class c ON c.oid = k.conrelid JOIN pg_namespace cn ON cn.oid = c.relnamespace \
                     JOIN pg_class p ON p.oid = k.confrelid JOIN pg_namespace pn ON pn.oid = p.relnamespace \
                     WHERE k.contype = 'f' AND pn.nspname = $1",
                    &[&db_name],
                )
                .map_err(driver::pg::pg_err)?
                .into_iter()
                .map(|r| FkRef { child_db: r.get(0), child: r.get(1), parent: r.get(2) })
                .collect()),
            EngineConn::Sqlite(c) => {
                let mut st = c
                    .prepare(
                        "SELECT DISTINCT m.name, f.\"table\" FROM sqlite_master m JOIN pragma_foreign_key_list(m.name) f \
                         WHERE m.type = 'table'",
                    )
                    .map_err(driver::sqlite::sq_err)?;
                let rows = st
                    .query_map([], |r| Ok(FkRef { child_db: db_name.to_string(), child: r.get(0)?, parent: r.get(1)? }))
                    .map_err(driver::sqlite::sq_err)?;
                rows.collect::<Result<_, _>>().map_err(driver::sqlite::sq_err)
            }
        }
    }

    fn single_unique(&mut self, db_name: &str, table: &str, col: &str) -> Result<bool, String> {
        match self {
            EngineConn::MySql(c) => {
                let n: Option<u64> = c
                    .exec_first(
                        "SELECT COUNT(*) FROM (SELECT INDEX_NAME FROM information_schema.STATISTICS WHERE TABLE_SCHEMA=? AND TABLE_NAME=? AND NON_UNIQUE=0 \
                         GROUP BY INDEX_NAME HAVING COUNT(*)=1 AND MAX(COLUMN_NAME)=?) u",
                        (db_name, table, col),
                    )
                    .map_err(db::err)?;
                Ok(n.unwrap_or(0) > 0)
            }
            EngineConn::Pg(p) => driver::pg::single_unique(&mut p.client, db_name, table, col),
            EngineConn::Sqlite(c) => driver::sqlite::single_unique(c, db_name, table, col),
        }
    }

    fn begin_snapshot(&mut self) -> Result<(), String> {
        match self {
            EngineConn::MySql(c) => transfer::begin_snapshot(c),
            EngineConn::Pg(p) => {
                p.client.batch_execute("BEGIN TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY").map_err(driver::pg::pg_err)?;
                p.in_tx = true;
                Ok(())
            }
            EngineConn::Sqlite(c) => c.execute_batch("BEGIN DEFERRED").map_err(driver::sqlite::sq_err),
        }
    }

    fn end_snapshot(&mut self) {
        match self {
            EngineConn::MySql(c) => {
                let _ = c.query_drop("ROLLBACK");
            }
            EngineConn::Pg(p) => {
                let _ = p.client.batch_execute("ROLLBACK");
                p.in_tx = false;
            }
            EngineConn::Sqlite(c) => {
                let _ = c.execute_batch("ROLLBACK");
            }
        }
    }

    fn prepare_target(&mut self) -> Result<(), String> {
        match self {
            EngineConn::MySql(c) => db::enforce_strict(c),
            EngineConn::Pg(_) | EngineConn::Sqlite(_) => Ok(()),
        }
    }

    fn begin_write_tx(&mut self) -> Result<(), String> {
        match self {
            EngineConn::MySql(c) => c.query_drop("START TRANSACTION").map_err(db::err),
            EngineConn::Pg(p) => {
                p.client.batch_execute("BEGIN").map_err(driver::pg::pg_err)?;
                p.in_tx = true;
                Ok(())
            }
            EngineConn::Sqlite(c) => c.execute_batch("BEGIN IMMEDIATE").map_err(driver::sqlite::sq_err),
        }
    }

    fn commit_write_tx(&mut self) -> Result<(), String> {
        match self {
            EngineConn::MySql(c) => c.query_drop("COMMIT").map_err(db::err),
            EngineConn::Pg(p) => {
                p.in_tx = false;
                p.client.batch_execute("COMMIT").map_err(driver::pg::pg_err)
            }
            EngineConn::Sqlite(c) => c.execute_batch("COMMIT").map_err(driver::sqlite::sq_err),
        }
    }

    fn rollback_write_tx(&mut self) {
        match self {
            EngineConn::MySql(c) => {
                let _ = c.query_drop("ROLLBACK");
            }
            EngineConn::Pg(p) => {
                let _ = p.client.batch_execute("ROLLBACK");
                p.in_tx = false;
            }
            EngineConn::Sqlite(c) => {
                let _ = c.execute_batch("ROLLBACK");
            }
        }
    }

    fn truncate_table(&mut self, db_name: &str, table: &str, atomic: bool) -> Result<(), String> {
        let fq = self.engine().fq(db_name, table);
        match self {
            EngineConn::MySql(c) => {
                let sql = if atomic { format!("DELETE FROM {fq}") } else { format!("TRUNCATE TABLE {fq}") };
                c.query_drop(sql).map_err(db::err)
            }
            EngineConn::Pg(p) => {
                let sql = if atomic { format!("DELETE FROM {fq}") } else { format!("TRUNCATE TABLE {fq}") };
                p.client.batch_execute(&sql).map_err(driver::pg::pg_err)
            }
            EngineConn::Sqlite(c) => c.execute_batch(&format!("DELETE FROM {fq}")).map_err(driver::sqlite::sq_err),
        }
    }

    fn max_batch_rows(&mut self, desired: usize, ncols: usize) -> (usize, usize) {
        let ncols = ncols.max(1);
        match self {
            EngineConn::MySql(c) => {
                let per = desired.clamp(1, 5000).min((2000 / ncols).max(1));
                let max_packet: u64 = c.query_first("SELECT @@max_allowed_packet").ok().flatten().unwrap_or(4 * 1024 * 1024);
                let budget = ((max_packet / 4).clamp(64 * 1024, 2 * 1024 * 1024)) as usize;
                (per, budget)
            }
            EngineConn::Pg(_) => (desired.clamp(1, 5000).min((2000 / ncols).max(1)), 4 * 1024 * 1024),
            EngineConn::Sqlite(_) => (desired.clamp(1, 5000).min((30000 / ncols).max(1)), 16 * 1024 * 1024),
        }
    }

    /// Streaming baca hasil query dengan tipe aman untuk MariaDB/MySQL, PostgreSQL, dan SQLite.
    fn stream_select(
        &mut self,
        specs: &[SelectColSpec],
        from: &str,
        limit: Option<u64>,
        on_row: &mut dyn FnMut(Vec<XVal>) -> Result<(), String>,
    ) -> Result<(), String> {
        let lim = limit.map(|n| format!(" LIMIT {n}")).unwrap_or_default();
        match self {
            EngineConn::MySql(c) => {
                let proj = specs.iter().map(|s| s.sql_expr.as_str()).collect::<Vec<_>>().join(", ");
                let sql = format!("SELECT {proj} FROM {from}{lim}");
                let res = c.exec_iter(sql, ()).map_err(|e| tr!("Gagal membaca sumber: {e}", "Failed to read the source: {e}"))?;
                for row in res {
                    if CANCEL.load(Ordering::SeqCst) {
                        return Err(tr!("Dibatalkan oleh pengguna.", "Cancelled by the user."));
                    }
                    let row = row.map_err(|e| tr!("Gagal membaca baris: {e}", "Failed to read row: {e}"))?;
                    let types = row.columns();
                    let vals = row.unwrap();
                    let mut out = Vec::with_capacity(specs.len());
                    for (i, sp) in specs.iter().enumerate() {
                        out.push(mysql_to_xval(vals.get(i), types.get(i), sp.is_bin, sp.is_bool));
                    }
                    on_row(out)?;
                }
                Ok(())
            }
            EngineConn::Pg(p) => {
                let proj = specs
                    .iter()
                    .map(|s| if s.is_bin { s.sql_expr.clone() } else { format!("CAST(({}) AS TEXT)", s.sql_expr) })
                    .collect::<Vec<_>>()
                    .join(", ");
                let sql = format!("SELECT {proj} FROM {from}{lim}");
                if limit.is_some_and(|n| n <= 2000) {
                    let rows = p.client.query(&sql, &[]).map_err(|e| tr!("Query gagal: {}", "Query failed: {}", driver::pg::pg_err(e)))?;
                    for r in rows {
                        if CANCEL.load(Ordering::SeqCst) {
                            return Err(tr!("Dibatalkan oleh pengguna.", "Cancelled by the user."));
                        }
                        on_row(pg_row_to_xvals(&r, specs)?)?;
                    }
                    return Ok(());
                }
                let local_tx = !p.in_tx;
                if local_tx {
                    p.client
                        .batch_execute("BEGIN TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
                        .map_err(|e| tr!("Query sumber gagal: {}", "Source query failed: {}", driver::pg::pg_err(e)))?;
                }
                if let Err(e) = p.client.batch_execute(&format!("DECLARE __ads_cur NO SCROLL CURSOR FOR {sql}")) {
                    if local_tx {
                        let _ = p.client.batch_execute("ROLLBACK");
                    }
                    return Err(tr!("Query sumber gagal: {}", "Source query failed: {}", driver::pg::pg_err(e)));
                }
                let mut loop_res: Result<(), String> = Ok(());
                loop {
                    if CANCEL.load(Ordering::SeqCst) {
                        loop_res = Err(tr!("Dibatalkan oleh pengguna.", "Cancelled by the user."));
                        break;
                    }
                    let rows = match p.client.query("FETCH 2000 FROM __ads_cur", &[]) {
                        Ok(r) => r,
                        Err(e) => {
                            loop_res = Err(tr!("Gagal membaca baris: {}", "Failed to read row: {}", driver::pg::pg_err(e)));
                            break;
                        }
                    };
                    if rows.is_empty() {
                        break;
                    }
                    for r in &rows {
                        if CANCEL.load(Ordering::SeqCst) {
                            loop_res = Err(tr!("Dibatalkan oleh pengguna.", "Cancelled by the user."));
                            break;
                        }
                        match pg_row_to_xvals(r, specs).and_then(&mut *on_row) {
                            Ok(()) => {}
                            Err(e) => {
                                loop_res = Err(e);
                                break;
                            }
                        }
                    }
                    if loop_res.is_err() {
                        break;
                    }
                }
                let _ = p.client.batch_execute("CLOSE __ads_cur");
                if local_tx {
                    let _ = p.client.batch_execute("ROLLBACK");
                }
                loop_res
            }
            EngineConn::Sqlite(c) => {
                let proj = specs.iter().map(|s| s.sql_expr.as_str()).collect::<Vec<_>>().join(", ");
                let sql = format!("SELECT {proj} FROM {from}{lim}");
                let mut stmt = c.prepare(&sql).map_err(|e| tr!("Query SQLite gagal: {e}", "SQLite query failed: {e}"))?;
                let mut iter = stmt.query([]).map_err(|e| tr!("Query SQLite gagal: {e}", "SQLite query failed: {e}"))?;
                while let Some(r) = iter.next().map_err(|e| tr!("Gagal membaca baris SQLite: {e}", "Failed to read SQLite row: {e}"))? {
                    if CANCEL.load(Ordering::SeqCst) {
                        return Err(tr!("Dibatalkan oleh pengguna.", "Cancelled by the user."));
                    }
                    let mut out = Vec::with_capacity(specs.len());
                    for (i, sp) in specs.iter().enumerate() {
                        let vref = r.get_ref(i).map_err(driver::sqlite::sq_err)?;
                        out.push(sqlite_to_xval(vref, sp.is_bool));
                    }
                    on_row(out)?;
                }
                Ok(())
            }
        }
    }

    /// Half-duplex chunked read khusus MySQL/MariaDB: kuras setiap chunk penuh sebelum memanggil `on_row`
    /// agar socket baca dan tulis ke server/VM virtual tidak pernah tumpang tindih secara bersamaan.
    #[allow(clippy::too_many_arguments)]
    fn stream_select_chunked(
        &mut self,
        specs: &[SelectColSpec],
        from: &str,
        pk: &[String],
        has_where: bool,
        has_joins: bool,
        limit: Option<u64>,
        tgt_plans: &[XColPlan],
        on_row: &mut dyn FnMut(Vec<XVal>) -> Result<(), String>,
    ) -> Result<(), String> {
        let c = match self {
            EngineConn::MySql(c) => c,
            _ => return self.stream_select(specs, from, limit, on_row),
        };
        let chunk_rows_cap: usize = if specs.iter().any(|sp| sp.is_bin) {
            50
        } else {
            transfer::chunk_size_for_col_kinds(tgt_plans.iter().map(|pl| (pl.target.class.as_str(), pl.target.data_type.as_str())))
        };
        let proj = specs.iter().map(|s| s.sql_expr.as_str()).collect::<Vec<_>>().join(", ");
        let use_keyset = pk.len() == 1 && !has_joins && limit.is_none();
        let fallback_order = if pk.is_empty() {
            String::new()
        } else {
            format!(
                " ORDER BY {} ASC",
                pk.iter()
                    .map(|k| format!("{}.{}", Engine::MySql.quote_ident("s"), Engine::MySql.quote_ident(k)))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        let mut last_pk: Option<MyValue> = None;
        let mut offset = 0usize;
        let max_lim = limit.map(|n| n as usize);

        loop {
            if CANCEL.load(Ordering::SeqCst) {
                return Err(tr!("Dibatalkan oleh pengguna.", "Cancelled by the user."));
            }
            let take = match max_lim {
                Some(m) if offset >= m => break,
                Some(m) => chunk_rows_cap.min(m - offset),
                None => chunk_rows_cap,
            };
            let mut chunk: Vec<Vec<XVal>> = Vec::with_capacity(take);
            {
                let res = if use_keyset {
                    let pk_col = format!("{}.{}", Engine::MySql.quote_ident("s"), Engine::MySql.quote_ident(&pk[0]));
                    match &last_pk {
                        None => c.exec_iter(format!("SELECT {proj}, {pk_col} FROM {from} ORDER BY {pk_col} ASC LIMIT {take}"), ()),
                        Some(k) => {
                            let kw = if has_where { "AND" } else { "WHERE" };
                            c.exec_iter(
                                format!("SELECT {proj}, {pk_col} FROM {from} {kw} ({pk_col} > ?) ORDER BY {pk_col} ASC LIMIT {take}"),
                                (k.clone(),),
                            )
                        }
                    }
                } else {
                    c.exec_iter(format!("SELECT {proj} FROM {from}{fallback_order} LIMIT {take} OFFSET {offset}"), ())
                };
                let res = res.map_err(|e| tr!("Gagal membaca sumber: {e}", "Failed to read the source: {e}"))?;
                for row in res {
                    if CANCEL.load(Ordering::SeqCst) {
                        return Err(tr!("Dibatalkan oleh pengguna.", "Cancelled by the user."));
                    }
                    let row = row.map_err(|e| tr!("Gagal membaca baris: {e}", "Failed to read row: {e}"))?;
                    let types = row.columns();
                    let mut vals = row.unwrap();
                    if use_keyset {
                        if let Some(pkv) = vals.pop() {
                            last_pk = Some(pkv);
                        }
                    }
                    let mut out = Vec::with_capacity(specs.len());
                    for (i, sp) in specs.iter().enumerate() {
                        out.push(mysql_to_xval(vals.get(i), types.get(i), sp.is_bin, sp.is_bool));
                    }
                    chunk.push(out);
                }
            }
            let fetched = chunk.len();
            if fetched == 0 {
                break;
            }
            offset += fetched;
            for out in chunk {
                on_row(out)?;
            }
            if fetched < take {
                break;
            }
        }
        Ok(())
    }

    fn write_batch(
        &mut self,
        db_name: &str,
        table: &str,
        cols: &[&ColInfo],
        pk: &[String],
        write_mode: &str,
        rows: &[Vec<XVal>],
    ) -> Result<(u64, u64), String> {
        if rows.is_empty() {
            return Ok((0, 0));
        }
        let n = rows.len();
        match self {
            EngineConn::MySql(c) => {
                let verb = if write_mode == "INSERT_IGNORE" { "INSERT IGNORE INTO" } else { "INSERT INTO" };
                let col_list = cols.iter().map(|c| Engine::MySql.quote_ident(&c.name)).collect::<Vec<_>>().join(", ");
                let one = format!("({})", vec!["?"; cols.len()].join(","));
                let values = vec![one; n].join(",");
                let mut sql = format!("{verb} {} ({col_list}) VALUES {values}", Engine::MySql.fq(db_name, table));
                if write_mode == "UPSERT" {
                    let upd = cols
                        .iter()
                        .map(|c| {
                            let qi = Engine::MySql.quote_ident(&c.name);
                            format!("{qi}=VALUES({qi})")
                        })
                        .collect::<Vec<_>>()
                        .join(", ");
                    sql.push_str(" ON DUPLICATE KEY UPDATE ");
                    sql.push_str(&upd);
                }
                let mut params = Vec::with_capacity(n * cols.len());
                let flags: Vec<(&str, bool, bool)> =
                    cols.iter().map(|c| (c.class.as_str(), transfer::is_bool_target(c), is_bit(c))).collect();
                for r in rows {
                    for (v, (cls, is_bool, is_bit)) in r.iter().zip(&flags) {
                        params.push(v.to_mysql_value(cls, *is_bool, *is_bit));
                    }
                }
                c.exec_drop(sql, Params::Positional(params)).map_err(db::err)?;
                let aff = c.affected_rows();
                let written = if write_mode == "UPSERT" { n as u64 } else { aff };
                let skipped = if write_mode == "INSERT_IGNORE" { n as u64 - aff.min(n as u64) } else { 0 };
                Ok((written, skipped))
            }
            EngineConn::Pg(p) => {
                let c = &mut p.client;
                let target_fq = Engine::Postgres.fq(db_name, table);
                let col_list = cols.iter().map(|c| Engine::Postgres.quote_ident(&c.name)).collect::<Vec<_>>().join(", ");
                let mut idx = 0usize;
                let mut rows_sql = Vec::with_capacity(n);
                enum PgBind {
                    Text(Option<String>),
                    Bytea(Option<Vec<u8>>),
                }
                let mut binds: Vec<PgBind> = Vec::with_capacity(n * cols.len());
                let bools: Vec<bool> = cols.iter().map(|c| transfer::is_bool_target(c)).collect();

                for r in rows {
                    let mut phs = Vec::with_capacity(cols.len());
                    for (v, (ci, is_bool)) in r.iter().zip(cols.iter().zip(&bools)) {
                        idx += 1;
                        if ci.class == "bin" {
                            phs.push(format!("${idx}"));
                            binds.push(PgBind::Bytea(v.to_pg_bytea_param()));
                        } else if is_bit(ci) || is_varbit(ci) {
                            // Lewat varbit: panjang yang tidak pas ditolak server, bukan dipotong diam-diam.
                            phs.push(format!("CAST(${idx}::text AS varbit)"));
                            binds.push(PgBind::Text(v.to_pg_bit_param(ci)));
                        } else if ci.col_type.is_empty() {
                            phs.push(format!("${idx}"));
                            binds.push(PgBind::Text(v.to_pg_text_param(*is_bool)));
                        } else {
                            phs.push(format!("CAST(${idx}::text AS {})", ci.col_type));
                            binds.push(PgBind::Text(v.to_pg_text_param(*is_bool)));
                        }
                    }
                    rows_sql.push(format!("({})", phs.join(", ")));
                }
                let mut sql = format!("INSERT INTO {target_fq} ({col_list}) VALUES {}", rows_sql.join(", "));
                if write_mode == "INSERT_IGNORE" {
                    sql.push_str(" ON CONFLICT DO NOTHING");
                } else if write_mode == "UPSERT" {
                    let pk_list = pk.iter().map(|k| Engine::Postgres.quote_ident(k)).collect::<Vec<_>>().join(", ");
                    let upd: Vec<String> = cols
                        .iter()
                        .filter(|col| !pk.contains(&col.name))
                        .map(|col| {
                            let qn = Engine::Postgres.quote_ident(&col.name);
                            format!("{qn} = EXCLUDED.{qn}")
                        })
                        .collect();
                    if upd.is_empty() {
                        sql.push_str(&format!(" ON CONFLICT ({pk_list}) DO NOTHING"));
                    } else {
                        sql.push_str(&format!(" ON CONFLICT ({pk_list}) DO UPDATE SET {}", upd.join(", ")));
                    }
                }
                let refs: Vec<&(dyn ToSql + Sync)> = binds
                    .iter()
                    .map(|b| match b {
                        PgBind::Text(t) => t as &(dyn ToSql + Sync),
                        PgBind::Bytea(by) => by as &(dyn ToSql + Sync),
                    })
                    .collect();
                let aff = c.execute(&sql, &refs).map_err(driver::pg::pg_err)?;
                let written = if write_mode == "UPSERT" { n as u64 } else { aff };
                let skipped = if write_mode == "INSERT_IGNORE" { n as u64 - aff.min(n as u64) } else { 0 };
                Ok((written, skipped))
            }
            EngineConn::Sqlite(c) => {
                let target_fq = Engine::Sqlite.fq(db_name, table);
                let col_list = cols.iter().map(|c| Engine::Sqlite.quote_ident(&c.name)).collect::<Vec<_>>().join(", ");
                let one = format!("({})", vec!["?"; cols.len()].join(","));
                let values = vec![one; n].join(",");
                let mut sql = format!("INSERT INTO {target_fq} ({col_list}) VALUES {values}");
                if write_mode == "INSERT_IGNORE" {
                    sql.push_str(" ON CONFLICT DO NOTHING");
                } else if write_mode == "UPSERT" {
                    let pk_list = pk.iter().map(|k| Engine::Sqlite.quote_ident(k)).collect::<Vec<_>>().join(", ");
                    let upd: Vec<String> = cols
                        .iter()
                        .filter(|col| !pk.contains(&col.name))
                        .map(|col| {
                            let qn = Engine::Sqlite.quote_ident(&col.name);
                            format!("{qn} = excluded.{qn}")
                        })
                        .collect();
                    if upd.is_empty() {
                        sql.push_str(&format!(" ON CONFLICT ({pk_list}) DO NOTHING"));
                    } else {
                        sql.push_str(&format!(" ON CONFLICT ({pk_list}) DO UPDATE SET {}", upd.join(", ")));
                    }
                }
                let mut params = Vec::with_capacity(n * cols.len());
                let flags: Vec<(&str, bool)> = cols.iter().map(|c| (c.class.as_str(), transfer::is_bool_target(c))).collect();
                for r in rows {
                    for (v, (cls, is_bool)) in r.iter().zip(&flags) {
                        params.push(v.to_sqlite_value(cls, *is_bool));
                    }
                }
                let aff = c.execute(&sql, params_from_iter(params.iter())).map_err(driver::sqlite::sq_err)? as u64;
                let written = if write_mode == "UPSERT" { n as u64 } else { aff };
                let skipped = if write_mode == "INSERT_IGNORE" { n as u64 - aff.min(n as u64) } else { 0 };
                Ok((written, skipped))
            }
        }
    }
}

fn mysql_to_xval(v: Option<&MyValue>, col: Option<&mysql::Column>, is_bin: bool, is_bool: bool) -> XVal {
    use mysql::consts::ColumnType::*;
    let ty = col.map(|c| c.column_type());
    match v {
        None | Some(MyValue::NULL) => XVal::Null,
        Some(MyValue::Bytes(b)) if ty == Some(MYSQL_TYPE_BIT) && b.len() <= 8 => {
            let n = b.iter().fold(0u64, |acc, x| acc << 8 | u64::from(*x));
            XVal::Bits(n, col.map_or(1, |c| c.column_length() as usize))
        }
        // Pustaka mysql menulis DATETIME tengah malam tanpa jam, sehingga tidak terbedakan dari DATE.
        Some(MyValue::Date(y, m, d, 0, 0, 0, 0)) if matches!(ty, Some(MYSQL_TYPE_DATETIME | MYSQL_TYPE_TIMESTAMP)) => {
            XVal::Text(format!("{y:04}-{m:02}-{d:02} 00:00:00"))
        }
        Some(MyValue::Int(i)) => {
            if is_bool && (*i == 0 || *i == 1) {
                XVal::Bool(*i == 1)
            } else {
                XVal::Int(*i)
            }
        }
        Some(MyValue::UInt(u)) => {
            if is_bool && (*u == 0 || *u == 1) {
                XVal::Bool(*u == 1)
            } else {
                XVal::UInt(*u)
            }
        }
        // Lewat teks: 0.1 (FLOAT) tetap 0.1, bukan 0.10000000149011612.
        Some(MyValue::Float(f)) => XVal::Float(f.to_string().parse().unwrap_or(f64::from(*f))),
        Some(MyValue::Double(d)) => XVal::Float(*d),
        Some(MyValue::Bytes(b)) => {
            if is_bin {
                XVal::Bytes(b.clone())
            } else {
                XVal::Text(String::from_utf8_lossy(b).into_owned())
            }
        }
        Some(other) => XVal::Text(db::vs(other).unwrap_or_default()),
    }
}

fn pg_row_to_xvals(row: &PgRow, specs: &[SelectColSpec]) -> Result<Vec<XVal>, String> {
    let mut out = Vec::with_capacity(specs.len());
    for (i, sp) in specs.iter().enumerate() {
        if sp.is_bin {
            let v: Option<Vec<u8>> = row.try_get(i).map_err(driver::pg::pg_err)?;
            out.push(v.map(XVal::Bytes).unwrap_or(XVal::Null));
        } else {
            let v: Option<String> = row.try_get(i).map_err(driver::pg::pg_err)?;
            out.push(match v {
                None => XVal::Null,
                Some(s) if sp.is_bit => match u64::from_str_radix(&s, 2) {
                    Ok(n) if s.len() <= 64 => XVal::Bits(n, s.len()),
                    _ => XVal::Text(s),
                },
                Some(s) if sp.is_bool => match parse_bool_text(&s) {
                    Some(b) => XVal::Bool(b),
                    None => XVal::Text(s),
                },
                Some(s) => XVal::Text(s),
            });
        }
    }
    Ok(out)
}

fn sqlite_to_xval(v: ValueRef<'_>, is_bool: bool) -> XVal {
    match v {
        ValueRef::Null => XVal::Null,
        ValueRef::Integer(i) => {
            if is_bool && (i == 0 || i == 1) {
                XVal::Bool(i == 1)
            } else {
                XVal::Int(i)
            }
        }
        ValueRef::Real(f) => XVal::Float(f),
        ValueRef::Text(b) => XVal::Text(String::from_utf8_lossy(b).into_owned()),
        ValueRef::Blob(b) => XVal::Bytes(b.to_vec()),
    }
}

fn value_byte_size(v: &XVal) -> usize {
    match v {
        XVal::Bytes(b) => b.len() + 9,
        XVal::Text(s) => s.len() + 9,
        _ => 16,
    }
}

fn same_sqlite_file(a: &ConnConfig, b: &ConnConfig) -> bool {
    if a.engine_kind() != Engine::Sqlite || b.engine_kind() != Engine::Sqlite {
        return false;
    }
    let pa = fs::canonicalize(a.host.trim()).unwrap_or_else(|_| PathBuf::from(a.host.trim()));
    let pb = fs::canonicalize(b.host.trim()).unwrap_or_else(|_| PathBuf::from(b.host.trim()));
    pa == pb
}

// --------------------------------------------------------------------------
// Dialek SQL sumber & JOIN
// --------------------------------------------------------------------------

fn col_ref_for(eng: Engine, name: &str, qualify_base: bool) -> String {
    if let Some((alias, col)) = name.split_once('.') {
        format!("{}.{}", eng.quote_ident(alias), eng.quote_ident(col))
    } else if qualify_base {
        format!("{}.{}", eng.quote_ident("s"), eng.quote_ident(name))
    } else {
        eng.quote_ident(name)
    }
}

fn cast_text_sql(eng: Engine, expr: &str) -> String {
    match eng {
        Engine::MariaDb | Engine::MySql => format!("CAST({expr} AS CHAR)"),
        Engine::Postgres | Engine::Sqlite => format!("CAST({expr} AS TEXT)"),
    }
}

fn build_source_joins_for(
    eng: Engine,
    src_db: &str,
    joins: &[SourceJoin],
    base_cols: &[ColInfo],
    join_cols: &HashMap<String, Vec<ColInfo>>,
) -> Result<(String, HashMap<String, ColInfo>), String> {
    let mut src_map: HashMap<String, ColInfo> = base_cols.iter().map(|c| (c.name.clone(), c.clone())).collect();
    let mut used_aliases: HashSet<String> = HashSet::from(["s".to_string()]);
    let mut sql = String::new();

    for (idx, j) in joins.iter().enumerate() {
        let kind = match j.kind.trim().to_ascii_uppercase().as_str() {
            "" | "LEFT" => "LEFT",
            "INNER" => "INNER",
            other => {
                return Err(tr!(
                    "JOIN #{}: jenis '{other}' tidak dikenal (gunakan LEFT atau INNER).",
                    "JOIN #{}: unknown type '{other}' (use LEFT or INNER).",
                    idx + 1
                ))
            }
        };
        let table = j.table.trim();
        if table.is_empty() {
            return Err(tr!("JOIN #{}: pilih tabel yang akan digabungkan.", "JOIN #{}: choose the table to join.", idx + 1));
        }
        let alias = j.alias.trim();
        if !valid_join_alias(alias) {
            return Err(tr!(
                "JOIN #{} ({table}): alias '{alias}' hanya boleh huruf, angka, atau '_' (maks 32 karakter).",
                "JOIN #{} ({table}): alias '{alias}' may only contain letters, digits, or '_' (max 32 characters).",
                idx + 1
            ));
        }
        let alias_lc = alias.to_ascii_lowercase();
        if alias_lc.starts_with("__lk") || !used_aliases.insert(alias_lc) {
            return Err(tr!(
                "JOIN #{} ({table}): alias '{alias}' bentrok atau tidak diizinkan (gunakan mis. j1, j2).",
                "JOIN #{} ({table}): alias '{alias}' conflicts or is not allowed (use e.g. j1, j2).",
                idx + 1
            ));
        }
        let cols = join_cols.get(table).ok_or_else(|| {
            tr!("JOIN #{} ({table}): kolom tabel tidak ditemukan.", "JOIN #{} ({table}): table columns not found.", idx + 1)
        })?;
        let rmap: HashMap<&str, &ColInfo> = cols.iter().map(|c| (c.name.as_str(), c)).collect();
        if j.on.is_empty() {
            return Err(tr!(
                "JOIN '{alias}' ({table}): isi minimal satu pasangan kunci ON.",
                "JOIN '{alias}' ({table}): add at least one ON key pair."
            ));
        }
        let mut conds = Vec::with_capacity(j.on.len());
        for pair in &j.on {
            let l = pair.left.trim();
            let r = pair.right.trim();
            if l.is_empty() || r.is_empty() {
                return Err(tr!(
                    "JOIN '{alias}' ({table}): lengkapi pasangan kolom kiri & kanan pada kunci ON.",
                    "JOIN '{alias}' ({table}): fill in both the left and right columns of the ON key."
                ));
            }
            if !src_map.contains_key(l) {
                return Err(tr!(
                    "JOIN '{alias}' ({table}): kolom kiri '{l}' tidak ada di tabel utama / join sebelumnya.",
                    "JOIN '{alias}' ({table}): left column '{l}' does not exist in the main table / earlier joins."
                ));
            }
            if !rmap.contains_key(r) {
                return Err(tr!(
                    "JOIN '{alias}' ({table}): kolom kanan '{r}' tidak ada di tabel '{table}'.",
                    "JOIN '{alias}' ({table}): right column '{r}' does not exist in table '{table}'."
                ));
            }
            let lsql = col_ref_for(eng, l, true);
            let rsql = format!("{}.{}", eng.quote_ident(alias), eng.quote_ident(r));
            if j.loose {
                conds.push(format!("LOWER(TRIM({})) = LOWER(TRIM({}))", cast_text_sql(eng, &lsql), cast_text_sql(eng, &rsql)));
            } else {
                conds.push(format!("{lsql} = {rsql}"));
            }
        }
        sql.push_str(&format!(" {kind} JOIN {} AS {} ON {}", eng.fq(src_db, table), eng.quote_ident(alias), conds.join(" AND ")));
        for c in cols {
            let mut jc = c.clone();
            let full = format!("{alias}.{}", c.name);
            jc.name = full.clone();
            src_map.insert(full, jc);
        }
    }
    Ok((sql, src_map))
}

fn valid_join_alias(alias: &str) -> bool {
    let mut chars = alias.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    !alias.is_empty()
        && alias.chars().count() <= 32
        && (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

// --------------------------------------------------------------------------
// Struktur rencana pemetaan lintas engine
// --------------------------------------------------------------------------

struct LookupDict {
    side: String,
    label: String,
    result_class: String,
    loose: bool,
    dict: HashMap<Vec<u8>, XVal>,
    ambiguous: HashSet<Vec<u8>>,
    /// Pemetaan ID hasil (kanonik) -> key sumber untuk verifikasi balik kolom lookup tujuan.
    reverse_dict: HashMap<Vec<u8>, Vec<u8>>,
}

struct CompiledVMap {
    loose: bool,
    empty_as_null: bool,
    on_missing: String,
    map: HashMap<String, Option<String>>,
}

struct CompiledFF {
    sources: Vec<String>,
    source_idxs: Vec<usize>,
    on_conflict: String,
    rules: HashMap<String, String>,
    labels: Option<Vec<String>>,
}

enum XMode {
    Column(usize),
    Concat { idxs: Vec<usize>, sep: String },
    Constant(String),
    Null,
    Expr(usize),
    ValueMap { src_idx: usize, vm: CompiledVMap },
    FirstFilled(CompiledFF),
    Lookup { src_idxs: Vec<usize>, empty_as_null: bool, loose: bool, on_missing: String, steps: Vec<LookupDict> },
}

struct XColPlan {
    target: ColInfo,
    src_class: String,
    mode_name: String,
    exact: bool,
    skip_bad: bool,
    transforms: Vec<String>,
    overflow_null: Option<u64>,
    overflow_trunc: Option<u64>,
    if_null: Option<String>,
    mode: XMode,
    has_tgt_lookup: bool,
}

struct XPrepared {
    pk: Vec<String>,
    pk_idxs: Vec<usize>,
    tgt_pk: Vec<String>,
    select_specs: Vec<SelectColSpec>,
    display_select_sql: String,
    from_sql: String,
    has_where: bool,
    has_joins: bool,
    plans: Vec<XColPlan>,
    issues: Vec<Issue>,
    src_engine: String,
    tgt_engine: String,
    tgt_engine_kind: Engine,
    src_col_names: Vec<String>,
}

struct LoadedDict {
    dict: HashMap<Vec<u8>, XVal>,
    ambiguous: HashSet<Vec<u8>>,
    reverse_dict: HashMap<Vec<u8>, Vec<u8>>,
}

fn load_lookup_dict(
    conn: &mut EngineConn,
    db_name: &str,
    step: &transfer::LookupStep,
    result_col_info: &ColInfo,
    loose: bool,
) -> Result<LoadedDict, String> {
    let eng = conn.engine();
    let fq = eng.fq(db_name, &step.table);
    let mut specs: Vec<SelectColSpec> = step
        .match_cols
        .iter()
        .map(|c| SelectColSpec { sql_expr: eng.quote_ident(c), is_bin: false, is_bool: false, is_bit: false })
        .collect();
    let res_is_bool = transfer::is_bool_target(result_col_info);
    specs.push(SelectColSpec {
        sql_expr: eng.quote_ident(&step.result_col),
        is_bin: result_col_info.class == "bin",
        is_bool: res_is_bool,
        is_bit: is_bit(result_col_info),
    });
    let nn = step.match_cols.iter().map(|c| format!("{} IS NOT NULL", eng.quote_ident(c))).collect::<Vec<_>>().join(" AND ");
    let from = format!("{fq} WHERE {nn}");
    let is_tgt = step.side == "tgt";

    let mut dict: HashMap<Vec<u8>, XVal> = HashMap::new();
    let mut ambiguous: HashSet<Vec<u8>> = HashSet::new();
    let mut reverse_dict: HashMap<Vec<u8>, Vec<u8>> = HashMap::new();

    conn.stream_select(&specs, &from, None, &mut |mut row| {
        let res = row.pop().unwrap_or(XVal::Null);
        let mut parts: Vec<Vec<u8>> = Vec::with_capacity(row.len());
        for v in &row {
            let Some(k) = norm_key_part(v, loose) else {
                return Ok(());
            };
            parts.push(k);
        }
        let key = join_key_parts(&parts);
        match dict.get(&key) {
            Some(prev) if prev != &res => {
                ambiguous.insert(key.clone());
            }
            Some(_) => {}
            None => {
                if is_tgt && !res.is_null() {
                    let rev_key = res.canonical_bytes(&result_col_info.class, res_is_bool);
                    reverse_dict.entry(rev_key).or_insert_with(|| key.clone());
                }
                dict.insert(key, res);
            }
        }
        Ok(())
    })?;
    Ok(LoadedDict { dict, ambiguous, reverse_dict })
}

fn norm_key_part(v: &XVal, loose: bool) -> Option<Vec<u8>> {
    let s = v.to_display()?;
    if loose {
        Some(s.trim().to_lowercase().into_bytes())
    } else {
        Some(s.into_bytes())
    }
}

fn join_key_parts(parts: &[Vec<u8>]) -> Vec<u8> {
    if parts.len() == 1 {
        return parts[0].clone();
    }
    let mut out = Vec::new();
    for (i, p) in parts.iter().enumerate() {
        if i > 0 {
            out.push(0x1F);
        }
        out.extend_from_slice(p);
    }
    out
}

fn check_transforms_list(transforms: &[String]) -> Result<(), String> {
    for t in transforms {
        if !matches!(
            t.as_str(),
            "trim"
                | "null_if_empty"
                | "zero_date_null"
                | "upper"
                | "lower"
                | "strip_html"
                | "digits_only"
                | "mmyyyy_to_yyyymm"
                | "yyyymm_to_mmyyyy"
                | "bool_to_01"
                | "truncate_len"
        ) {
            return Err(tr!("Transformasi '{t}' tidak dikenal.", "Unknown transform '{t}'."));
        }
    }
    Ok(())
}

pub(crate) fn apply_transforms_val(mut v: XVal, transforms: &[String]) -> XVal {
    for t in transforms {
        v = match t.as_str() {
            "trim" => match v.to_display() {
                None => XVal::Null,
                Some(s) => XVal::Text(s.trim().to_string()),
            },
            "null_if_empty" => match &v {
                XVal::Null => XVal::Null,
                _ => {
                    if v.to_text_lossy().is_empty() {
                        XVal::Null
                    } else {
                        v
                    }
                }
            },
            "zero_date_null" => match v.to_display() {
                Some(s) if s.starts_with("0000-00-00") => XVal::Null,
                _ => v,
            },
            "upper" => match v.to_display() {
                None => XVal::Null,
                Some(s) => XVal::Text(s.to_uppercase()),
            },
            "lower" => match v.to_display() {
                None => XVal::Null,
                Some(s) => XVal::Text(s.to_lowercase()),
            },
            "strip_html" => match v.to_display() {
                None => XVal::Null,
                Some(s) => XVal::Text(strip_html_tags(&s)),
            },
            "digits_only" => match v.to_display() {
                None => XVal::Null,
                Some(s) => XVal::Text(s.chars().filter(|c| c.is_ascii_digit()).collect()),
            },
            "mmyyyy_to_yyyymm" => match v.to_display() {
                None => XVal::Null,
                Some(s) => {
                    let tr = s.trim();
                    let chars: Vec<char> = tr.chars().collect();
                    if chars.len() == 6 {
                        let yyyy: String = chars[2..6].iter().collect();
                        let mm: String = chars[0..2].iter().collect();
                        XVal::Text(format!("{yyyy}{mm}"))
                    } else {
                        XVal::Text(s)
                    }
                }
            },
            "yyyymm_to_mmyyyy" => match v.to_display() {
                None => XVal::Null,
                Some(s) => {
                    let tr = s.trim();
                    let chars: Vec<char> = tr.chars().collect();
                    if chars.len() == 6 {
                        let mm: String = chars[4..6].iter().collect();
                        let yyyy: String = chars[0..4].iter().collect();
                        XVal::Text(format!("{mm}{yyyy}"))
                    } else {
                        XVal::Text(s)
                    }
                }
            },
            "bool_to_01" => match v.as_bool_opt() {
                None if v.is_null() => XVal::Null,
                Some(true) => XVal::Text("1".into()),
                Some(false) => XVal::Text("0".into()),
                None => v,
            },
            "truncate_len" => v,
            _ => v,
        };
    }
    v
}

pub(crate) fn strip_html_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for ch in s.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

fn is_filled_val(v: &XVal) -> bool {
    let Some(s) = v.to_display() else {
        return false;
    };
    !s.trim().is_empty() && !s.starts_with("0000-00-00")
}

/// `tgt_table` adalah salah satu `src_tables` secara fisik, walau lewat profil koneksi lain.
pub(crate) fn is_source_table(
    src: &mut EngineConn,
    src_db: &str,
    src_tables: &[&str],
    tgt: &mut EngineConn,
    tgt_db: &str,
    tgt_table: &str,
) -> Result<bool, String> {
    match (src, tgt) {
        (EngineConn::MySql(a), EngineConn::MySql(b)) => db::same_table(a, src_db, src_tables, b, tgt_db, tgt_table),
        (EngineConn::Pg(a), EngineConn::Pg(b)) => {
            Ok(src_db == tgt_db && src_tables.contains(&tgt_table) && driver::pg::same_database(&mut a.client, &mut b.client)?)
        }
        (EngineConn::Sqlite(a), EngineConn::Sqlite(b)) => {
            let file = |c: &SqliteConn| c.path().and_then(|p| fs::canonicalize(p).ok());
            Ok(src_tables.iter().any(|t| t.eq_ignore_ascii_case(tgt_table)) && file(a).is_some() && file(a) == file(b))
        }
        _ => Ok(false),
    }
}

/// `src_label`/`tgt_label`: nama engine dari profil koneksi, hanya untuk teks (lihat `ConnBundle::label`).
fn prepare_x(
    spec: &TransferSpec,
    src: &mut EngineConn,
    tgt: &mut EngineConn,
    src_label: &str,
    tgt_label: &str,
) -> Result<XPrepared, String> {
    let mut issues = Vec::new();
    let t = |s: &str| format!("{}.{}", spec.tgt_table, s);
    let src_eng = src.engine();
    let tgt_eng = tgt.engine();

    // Dibandingkan di server, bukan per profil: dua profil bisa menuju database yang sama, dan "Kosongkan tujuan"
    // akan menghapus data sumber.
    let src_tables = transfer::source_tables(spec);
    if is_source_table(src, &spec.src_db, &src_tables, tgt, &spec.tgt_db, &spec.tgt_table)? {
        return Err(tr!(
            "Tabel asal/join dan tabel tujuan tidak boleh sama.",
            "The source/join table and the target table must not be the same."
        ));
    }
    if spec.where_clause.contains(';') {
        return Err(tr!("Filter WHERE tidak boleh mengandung ';'.", "The WHERE filter must not contain ';'."));
    }
    if !matches!(spec.write_mode.as_str(), "INSERT" | "INSERT_IGNORE" | "UPSERT") {
        return Err(tr!("Mode tulis '{}' tidak dikenal.", "Unknown write mode '{}'.", spec.write_mode));
    }
    if spec.truncate_first && !spec.confirm_overwrite {
        return Err(tr!("Pengosongan tabel tujuan butuh konfirmasi eksplisit.", "Emptying the target table needs explicit confirmation."));
    }

    let src_cols = src.columns(&spec.src_db, &spec.src_table)?;
    let tgt_cols = tgt.columns(&spec.tgt_db, &spec.tgt_table)?;
    let tgt_pk = tgt.primary_key(&spec.tgt_db, &spec.tgt_table)?;

    let mut join_cols_map: HashMap<String, Vec<ColInfo>> = HashMap::new();
    for j in &spec.joins {
        let jt = j.table.trim();
        if !jt.is_empty() && !join_cols_map.contains_key(jt) {
            join_cols_map.insert(jt.to_string(), src.columns(&spec.src_db, jt)?);
        }
    }
    let (src_joins_sql, src_map) = build_source_joins_for(src_eng, &spec.src_db, &spec.joins, &src_cols, &join_cols_map)?;
    let has_joins = !spec.joins.is_empty();
    let qualify_base = has_joins;
    let tgt_map: HashMap<String, ColInfo> = tgt_cols.iter().map(|c| (c.name.clone(), c.clone())).collect();

    let active: Vec<&Mapping> = spec.mappings.iter().filter(|m| m.mode != "skip").collect();
    if active.is_empty() {
        return Err(tr!("Belum ada kolom yang dipetakan.", "No columns are mapped yet."));
    }

    let pk = src.primary_key(&spec.src_db, &spec.src_table)?;
    struct SelectReg<'a> {
        specs: Vec<SelectColSpec>,
        idx_map: HashMap<String, usize>,
        names: Vec<String>,
        eng: Engine,
        qualify: bool,
        src_map: &'a HashMap<String, ColInfo>,
    }
    impl SelectReg<'_> {
        fn ensure_col(&mut self, name: &str) -> usize {
            if let Some(&idx) = self.idx_map.get(name) {
                return idx;
            }
            let info = self.src_map.get(name);
            let idx = self.specs.len();
            self.specs.push(SelectColSpec {
                sql_expr: col_ref_for(self.eng, name, self.qualify),
                is_bin: info.is_some_and(|c| c.class == "bin"),
                is_bool: info.is_some_and(transfer::is_bool_target),
                is_bit: info.is_some_and(is_bit),
            });
            self.idx_map.insert(name.to_string(), idx);
            self.names.push(name.to_string());
            idx
        }
        fn push_expr(&mut self, label: String, raw: &str, tc: &ColInfo) -> usize {
            let idx = self.specs.len();
            self.specs.push(SelectColSpec {
                sql_expr: format!("({raw})"),
                is_bin: tc.class == "bin",
                is_bool: transfer::is_bool_target(tc),
                is_bit: false,
            });
            self.names.push(label);
            idx
        }
    }
    let mut sreg =
        SelectReg { specs: Vec::new(), idx_map: HashMap::new(), names: Vec::new(), eng: src_eng, qualify: qualify_base, src_map: &src_map };

    let mut pk_idxs = Vec::with_capacity(pk.len());
    for k in &pk {
        if src_map.contains_key(k) {
            pk_idxs.push(sreg.ensure_col(k));
        }
    }

    let mut seen = HashSet::new();
    let mut plans = Vec::new();

    for m in active {
        let tc = tgt_map.get(&m.target).ok_or_else(|| {
            tr!("Kolom tujuan '{}' tidak ada di {}.", "Target column '{}' does not exist in {}.", m.target, spec.tgt_table)
        })?;
        if !seen.insert(m.target.clone()) {
            return Err(tr!("Kolom tujuan '{}' dipetakan lebih dari sekali.", "Target column '{}' is mapped more than once.", m.target));
        }
        if tc.is_generated() {
            return Err(tr!(
                "Kolom tujuan '{}' adalah generated column, tidak bisa diisi.",
                "Target column '{}' is a generated column and cannot be filled.",
                m.target
            ));
        }
        check_transforms_list(&m.transforms)?;

        let mode_norm = if m.mode.is_empty() { "column".to_string() } else { m.mode.clone() };
        let (xmode, src_class, has_tgt_lookup) = match mode_norm.as_str() {
            "column" => {
                let s = m.sources.first().ok_or_else(|| {
                    tr!("Kolom tujuan '{}': pilih 1 kolom asal.", "Target column '{}': choose 1 source column.", m.target)
                })?;
                let c = src_map.get(s).ok_or_else(|| {
                    tr!("Kolom asal '{s}' tidak ada (dipetakan ke '{}').", "Source column '{s}' does not exist (mapped to '{}').", m.target)
                })?;
                let idx = sreg.ensure_col(&c.name);
                let cls = if m.transforms.iter().any(|t| !matches!(t.as_str(), "null_if_empty" | "zero_date_null" | "truncate_len")) {
                    "str".into()
                } else {
                    c.class.clone()
                };
                (XMode::Column(idx), cls, false)
            }
            "concat" => {
                if m.sources.is_empty() {
                    return Err(tr!(
                        "Kolom tujuan '{}': pilih minimal 1 kolom asal untuk digabung.",
                        "Target column '{}': choose at least 1 source column to concatenate.",
                        m.target
                    ));
                }
                let mut idxs = Vec::with_capacity(m.sources.len());
                for s in &m.sources {
                    let c = src_map.get(s).ok_or_else(|| {
                        tr!(
                            "Kolom asal '{s}' tidak ada (dipetakan ke '{}').",
                            "Source column '{s}' does not exist (mapped to '{}').",
                            m.target
                        )
                    })?;
                    idxs.push(sreg.ensure_col(&c.name));
                }
                (XMode::Concat { idxs, sep: m.separator.clone() }, "str".into(), false)
            }
            "constant" => (XMode::Constant(m.constant.clone()), "str".into(), false),
            "null" => (XMode::Null, "null".into(), false),
            "expr" => {
                let raw = transfer::validate_sql_expr(&m.expr, &m.target)?;
                let idx = sreg.push_expr(format!("expr:{}", m.target), &raw, tc);
                (XMode::Expr(idx), "expr".into(), false)
            }
            "valuemap" => {
                if !matches!(m.match_mode.as_str(), "" | "loose" | "exact") {
                    return Err(tr!(
                        "Kolom tujuan '{}': mode pencocokan '{}' tidak dikenal.",
                        "Target column '{}': unknown match mode '{}'.",
                        m.target,
                        m.match_mode
                    ));
                }
                if !matches!(m.on_missing.as_str(), "" | "error" | "null" | "keep") {
                    return Err(tr!(
                        "Kolom tujuan '{}': pilihan untuk nilai tak terdaftar '{}' tidak dikenal.",
                        "Target column '{}': unknown option for unmapped values '{}'.",
                        m.target,
                        m.on_missing
                    ));
                }
                if m.sources.len() != 1 {
                    return Err(tr!(
                        "Kolom tujuan '{}': ganti nilai butuh tepat 1 kolom asal.",
                        "Target column '{}': a value map needs exactly 1 source column.",
                        m.target
                    ));
                }
                if !m.transforms.is_empty() {
                    return Err(tr!(
                        "Kolom tujuan '{}': transformasi tidak bisa dipakai bersama ganti nilai.",
                        "Target column '{}': transforms cannot be combined with a value map.",
                        m.target
                    ));
                }
                if m.value_map.is_empty() {
                    return Err(tr!(
                        "Kolom tujuan '{}': isi minimal satu pasangan nilai asal → nilai tujuan.",
                        "Target column '{}': add at least one source value → target value pair.",
                        m.target
                    ));
                }
                if m.on_missing == "null" && !tc.nullable {
                    return Err(tr!(
                        "Kolom tujuan '{}' NOT NULL: pilihan 'isi NULL' untuk nilai tak terdaftar tidak bisa dipakai.",
                        "Target column '{}' is NOT NULL: the 'set NULL' option for unmapped values cannot be used.",
                        m.target
                    ));
                }
                if !tc.nullable && m.value_map.iter().any(|e| e.to.is_none()) {
                    return Err(tr!(
                        "Kolom tujuan '{}' NOT NULL: ada nilai asal yang dipetakan ke NULL.",
                        "Target column '{}' is NOT NULL: some source values are mapped to NULL.",
                        m.target
                    ));
                }
                let c = src_map.get(&m.sources[0]).ok_or_else(|| {
                    tr!(
                        "Kolom asal '{}' tidak ada (dipetakan ke '{}').",
                        "Source column '{}' does not exist (mapped to '{}').",
                        m.sources[0],
                        m.target
                    )
                })?;
                if !matches!(c.class.as_str(), "str" | "num") {
                    return Err(tr!(
                        "Kolom tujuan '{}': ganti nilai hanya untuk kolom asal teks atau angka (kolom '{}' bertipe {}).",
                        "Target column '{}': value maps only work on text or numeric source columns (column '{}' is {}).",
                        m.target,
                        c.name,
                        c.col_type
                    ));
                }
                let loose = m.match_mode != "exact";
                let mut vmap = HashMap::new();
                for e in &m.value_map {
                    let k = if loose { e.from.trim().to_lowercase() } else { e.from.clone() };
                    if vmap.insert(k, e.to.clone()).is_some() {
                        return Err(tr!(
                            "Kolom tujuan '{}': nilai asal '{}' terdaftar lebih dari sekali.",
                            "Target column '{}': source value '{}' is listed more than once.",
                            m.target,
                            e.from
                        ));
                    }
                }
                let on_missing = if m.on_missing.is_empty() { "error" } else { m.on_missing.as_str() }.into();
                let src_idx = sreg.ensure_col(&c.name);
                (
                    XMode::ValueMap { src_idx, vm: CompiledVMap { loose, empty_as_null: m.empty_as_null, on_missing, map: vmap } },
                    "str".into(),
                    false,
                )
            }
            "firstfilled" => {
                let col = &m.target;
                if !matches!(m.on_conflict.as_str(), "" | "error" | "first") {
                    return Err(tr!(
                        "Kolom tujuan '{col}': pilihan bila lebih dari satu kolom terisi '{}' tidak dikenal.",
                        "Target column '{col}': unknown 'more than one column filled' option '{}'.",
                        m.on_conflict
                    ));
                }
                if m.sources.len() < 2 {
                    return Err(tr!(
                        "Kolom tujuan '{col}': pilih minimal 2 kolom asal (urutan = prioritas).",
                        "Target column '{col}': choose at least 2 source columns (order = priority)."
                    ));
                }
                if !m.transforms.is_empty() {
                    return Err(tr!(
                        "Kolom tujuan '{col}': transformasi tidak bisa dipakai bersama pilih-kolom-terisi.",
                        "Target column '{col}': transforms cannot be combined with first filled column."
                    ));
                }
                let mut f_seen = HashSet::new();
                let mut classes = HashSet::new();
                let mut src_idxs = Vec::with_capacity(m.sources.len());
                for s in &m.sources {
                    if !f_seen.insert(s.as_str()) {
                        return Err(tr!(
                            "Kolom tujuan '{col}': kolom asal '{s}' dipilih lebih dari sekali.",
                            "Target column '{col}': source column '{s}' is selected more than once."
                        ));
                    }
                    let c = src_map.get(s).ok_or_else(|| {
                        tr!("Kolom asal '{s}' tidak ada (dipetakan ke '{col}').", "Source column '{s}' does not exist (mapped to '{col}').")
                    })?;
                    if !matches!(c.class.as_str(), "str" | "num" | "date") {
                        return Err(tr!(
                            "Kolom tujuan '{col}': kolom asal '{s}' bertipe {} tidak didukung (teks, angka, atau tanggal).",
                            "Target column '{col}': source column '{s}' of type {} is not supported (text, number, or date).",
                            c.col_type
                        ));
                    }
                    classes.insert(c.class.clone());
                    src_idxs.push(sreg.ensure_col(&c.name));
                }
                let labels = if !m.value_map.is_empty() {
                    for e in &m.value_map {
                        if !m.sources.contains(&e.from) {
                            return Err(tr!(
                                "Kolom tujuan '{col}': label untuk kolom '{}' yang bukan kolom asal.",
                                "Target column '{col}': label for column '{}', which is not a source column.",
                                e.from
                            ));
                        }
                        if e.to.as_deref().unwrap_or("").is_empty() {
                            return Err(tr!(
                                "Kolom tujuan '{col}': label untuk kolom '{}' belum diisi.",
                                "Target column '{col}': the label for column '{}' is empty.",
                                e.from
                            ));
                        }
                    }
                    if let Some(s) = m.sources.iter().find(|s| m.value_map.iter().filter(|e| &e.from == *s).count() != 1) {
                        return Err(tr!(
                            "Kolom tujuan '{col}': kolom '{s}' harus punya tepat satu label.",
                            "Target column '{col}': column '{s}' must have exactly one label."
                        ));
                    }
                    Some(
                        m.sources
                            .iter()
                            .map(|s| m.value_map.iter().find(|e| &e.from == s).and_then(|e| e.to.clone()).unwrap_or_default())
                            .collect::<Vec<_>>(),
                    )
                } else {
                    None
                };
                let mut rules = HashMap::new();
                for r in &m.conflict_rules {
                    if r.cols.len() < 2 || r.cols.iter().any(|c| !m.sources.contains(c)) {
                        return Err(tr!(
                            "Kolom tujuan '{col}': aturan bentrok harus berisi minimal 2 kolom asal ({}).",
                            "Target column '{col}': a conflict rule must contain at least 2 source columns ({}).",
                            r.cols.join("+")
                        ));
                    }
                    if !r.cols.contains(&r.pick) {
                        return Err(tr!(
                            "Kolom tujuan '{col}': kolom yang diakui '{}' bukan bagian dari {}.",
                            "Target column '{col}': the chosen column '{}' is not part of {}.",
                            r.pick,
                            r.cols.join("+")
                        ));
                    }
                    let key = m.sources.iter().filter(|s| r.cols.contains(s)).cloned().collect::<Vec<_>>().join(",");
                    if rules.insert(key.clone(), r.pick.clone()).is_some() {
                        return Err(tr!(
                            "Kolom tujuan '{col}': aturan untuk {key} ditulis lebih dari sekali.",
                            "Target column '{col}': the rule for {key} is written more than once."
                        ));
                    }
                }
                let cls =
                    if labels.is_some() || classes.len() != 1 { "str".to_string() } else { classes.into_iter().next().unwrap_or_default() };
                let on_conflict = if m.on_conflict.is_empty() { "error" } else { m.on_conflict.as_str() }.into();
                (
                    XMode::FirstFilled(CompiledFF { sources: m.sources.clone(), source_idxs: src_idxs, on_conflict, rules, labels }),
                    cls,
                    false,
                )
            }
            "lookup" => {
                let col = &m.target;
                if !matches!(m.match_mode.as_str(), "" | "loose" | "exact") {
                    return Err(tr!(
                        "Kolom tujuan '{col}': mode pencocokan '{}' tidak dikenal.",
                        "Target column '{col}': unknown match mode '{}'.",
                        m.match_mode
                    ));
                }
                if !matches!(m.on_missing.as_str(), "" | "error" | "null") {
                    return Err(tr!(
                        "Kolom tujuan '{col}': pilihan bila tidak ketemu '{}' tidak dikenal.",
                        "Target column '{col}': unknown 'when missing' option '{}'.",
                        m.on_missing
                    ));
                }
                if m.lookup.is_empty() || m.lookup.len() > 2 {
                    return Err(tr!(
                        "Kolom tujuan '{col}': lookup butuh 1 atau 2 langkah.",
                        "Target column '{col}': lookup needs 1 or 2 steps."
                    ));
                }
                if m.sources.is_empty() {
                    return Err(tr!(
                        "Kolom tujuan '{col}': pilih kolom asal untuk lookup.",
                        "Target column '{col}': choose a source column for the lookup."
                    ));
                }
                if m.on_missing == "null" && !tc.nullable {
                    return Err(tr!(
                        "Kolom tujuan '{col}' NOT NULL: pilihan 'isi NULL bila tidak ketemu' tidak bisa dipakai.",
                        "Target column '{col}' is NOT NULL: the 'set NULL when missing' option cannot be used."
                    ));
                }
                let mut uniq = HashSet::new();
                if let Some(d) = m.sources.iter().find(|s| !uniq.insert(s.as_str())) {
                    return Err(tr!(
                        "Kolom tujuan '{col}': kolom asal '{d}' dipilih lebih dari sekali untuk kunci lookup.",
                        "Target column '{col}': source column '{d}' is selected more than once for the lookup key."
                    ));
                }
                let mut src_idxs = Vec::with_capacity(m.sources.len());
                for s in &m.sources {
                    let c = src_map.get(s).ok_or_else(|| {
                        tr!("Kolom asal '{s}' tidak ada (dipetakan ke '{col}').", "Source column '{s}' does not exist (mapped to '{col}').")
                    })?;
                    src_idxs.push(sreg.ensure_col(&c.name));
                }
                let loose = m.match_mode != "exact";
                let mut steps = Vec::with_capacity(m.lookup.len());
                let mut last_class = String::new();
                for (i, st) in m.lookup.iter().enumerate() {
                    let want = if i == 0 { m.sources.len() } else { 1 };
                    if st.table.is_empty()
                        || st.result_col.is_empty()
                        || st.match_cols.len() != want
                        || st.match_cols.iter().any(String::is_empty)
                    {
                        return Err(tr!(
                            "Kolom tujuan '{col}', langkah {}: lengkapi tabel, {want} kolom pencocok, dan kolom hasil.",
                            "Target column '{col}', step {}: fill in the table, {want} match columns, and the result column.",
                            i + 1
                        ));
                    }
                    let mut u = HashSet::new();
                    if let Some(d) = st.match_cols.iter().find(|c| !c.is_empty() && !u.insert(c.as_str())) {
                        return Err(tr!(
                            "Kolom tujuan '{col}', langkah {}: kolom pencocok '{d}' dipilih lebih dari sekali ({}). Pilih kolom yang berbeda untuk tiap bagian kunci.", "Target column '{col}', step {}: match column '{d}' is selected more than once ({}). Choose a different column for each part of the key.",
                            i + 1,
                            st.match_cols.join("+")
                        ));
                    }
                    if st.side == "tgt" && i + 1 != m.lookup.len() {
                        return Err(tr!(
                            "Kolom tujuan '{col}': langkah di database tujuan harus menjadi langkah terakhir.",
                            "Target column '{col}': a step in the target database must be the last step."
                        ));
                    }
                    if st.side != "src" && st.side != "tgt" {
                        return Err(tr!(
                            "Kolom tujuan '{col}', langkah {}: sisi '{}' tidak dikenal (src/tgt).",
                            "Target column '{col}', step {}: unknown side '{}' (src/tgt).",
                            i + 1,
                            st.side
                        ));
                    }
                    let (conn, db_name) = if st.side == "tgt" { (&mut *tgt, &spec.tgt_db) } else { (&mut *src, &spec.src_db) };
                    let lcols = conn.columns(db_name, &st.table)?;
                    if lcols.is_empty() {
                        return Err(tr!(
                            "Kolom tujuan '{col}', langkah {}: tabel {db_name}.{} tidak ada.",
                            "Target column '{col}', step {}: table {db_name}.{} does not exist.",
                            i + 1,
                            st.table
                        ));
                    }
                    for c in st.match_cols.iter().chain(std::iter::once(&st.result_col)) {
                        if !lcols.iter().any(|x| &x.name == c) {
                            return Err(tr!(
                                "Kolom tujuan '{col}', langkah {}: kolom '{c}' tidak ada di {db_name}.{}.",
                                "Target column '{col}', step {}: column '{c}' does not exist in {db_name}.{}.",
                                i + 1,
                                st.table
                            ));
                        }
                    }
                    let res_col_info = lcols.iter().find(|x| x.name == st.result_col).unwrap();
                    last_class = res_col_info.class.clone();
                    if st.side == "tgt" && !conn.single_unique(db_name, &st.table, &st.result_col)? {
                        return Err(tr!(
                            "Kolom tujuan '{col}': kolom hasil {}.{} harus PRIMARY KEY atau UNIQUE (satu kolom) agar hasil lookup bisa diverifikasi.", "Target column '{col}': result column {}.{} must be a PRIMARY KEY or UNIQUE (single column) so lookup results can be verified.",
                            st.table, st.result_col
                        ));
                    }
                    let loaded = load_lookup_dict(conn, db_name, st, res_col_info, loose)?;
                    steps.push(LookupDict {
                        side: st.side.clone(),
                        label: format!("{db_name}.{}.{}", st.table, st.match_cols.join("+")),
                        result_class: res_col_info.class.clone(),
                        loose,
                        dict: loaded.dict,
                        ambiguous: loaded.ambiguous,
                        reverse_dict: loaded.reverse_dict,
                    });
                }
                let has_tgt = steps.last().is_some_and(|s| s.side == "tgt");
                let on_missing = if m.on_missing.is_empty() { "error" } else { m.on_missing.as_str() }.into();
                (XMode::Lookup { src_idxs, empty_as_null: m.empty_as_null, loose, on_missing, steps }, last_class, has_tgt)
            }
            other => return Err(tr!("Mode pemetaan '{other}' tidak dikenal.", "Unknown mapping mode '{other}'.")),
        };

        // Kompatibilitas tipe
        let obj = t(&m.target);
        match (src_class.as_str(), tc.class.as_str()) {
            ("expr", _) => {}
            ("null", _) if !tc.nullable => issues.push(Issue::new(
                "error",
                "tipe",
                &obj,
                tr!("Diisi NULL padahal kolom tujuan NOT NULL.", "Set to NULL although the target column is NOT NULL."),
            )),
            (a, b) if a == b || a == "null" => {}
            ("str", "num") => issues.push(Issue::new(
                "warn",
                "tipe",
                &obj,
                tr!(
                    "Teks -> angka ({}). Isi data akan dicek apakah semuanya angka valid.",
                    "Text -> number ({}). The data will be checked for valid numbers.",
                    tc.col_type
                ),
            )),
            ("str", "date") => issues.push(Issue::new(
                "warn",
                "tipe",
                &obj,
                tr!(
                    "Teks -> tanggal ({}). Nilai yang bukan format tanggal akan ditolak tujuan.",
                    "Text -> date ({}). Values that are not dates will be rejected by the target.",
                    tc.col_type
                ),
            )),
            ("bin", "str") => issues.push(Issue::new(
                "warn",
                "tipe",
                &obj,
                tr!(
                    "Biner -> teks: byte yang bukan UTF-8 valid dapat ditolak.",
                    "Binary -> text: bytes that are not valid UTF-8 may be rejected."
                ),
            )),
            ("str", "json") | ("json", "str") => {}
            (a, b) => issues.push(Issue::new(
                "info",
                "tipe",
                &obj,
                tr!("Konversi tipe {a} -> {b} ({}).", "Type conversion {a} -> {b} ({}).", tc.col_type),
            )),
        }

        // Panjang deklarasi
        if m.mode == "column" || m.mode.is_empty() {
            if let (Some(sc), Some(tl)) = (m.sources.first().and_then(|s| src_map.get(s)), tc.max_len) {
                if let Some(sl) = sc.max_len {
                    if sl > tl {
                        issues.push(Issue::new(
                            "warn",
                            "panjang",
                            &obj,
                            tr!(
                                "Kapasitas asal {} ({}) > tujuan {} ({}). Isi data akan dicek.",
                                "Source capacity {} ({}) > target {} ({}). The data will be checked.",
                                sc.col_type,
                                sl,
                                tc.col_type,
                                tl
                            ),
                        ));
                    }
                }
            }
        }

        if !matches!(m.on_overflow.as_str(), "" | "error" | "null" | "truncate") {
            return Err(tr!(
                "Kolom tujuan '{}': pilihan bila lebih panjang '{}' tidak dikenal.",
                "Target column '{}': unknown 'when too long' option '{}'.",
                m.target,
                m.on_overflow
            ));
        }
        let has_trunc_tf = m.transforms.iter().any(|t| t == "truncate_len");
        if m.on_overflow == "null" && has_trunc_tf {
            return Err(tr!(
                "Kolom tujuan '{}': opsi 'lebih panjang → NULL' dan 'potong sesuai panjang kolom' tidak bisa dipilih bersamaan.",
                "Target column '{}': the 'too long → NULL' and 'truncate to column length' options cannot be used together.",
                m.target
            ));
        }
        let mut overflow_null = None;
        let mut overflow_trunc = None;
        if m.on_overflow == "null" {
            let cap = match (tc.max_len, tc.class.as_str()) {
                (Some(c), "str" | "bin") => c,
                _ => {
                    return Err(tr!(
                        "Kolom tujuan '{}' ({}) tidak berbatas panjang teks: opsi 'lebih panjang → NULL' tidak berlaku.",
                        "Target column '{}' ({}) has no text length limit: the 'too long → NULL' option does not apply.",
                        m.target,
                        tc.col_type
                    ))
                }
            };
            if !tc.nullable {
                return Err(tr!(
                    "Kolom tujuan '{}' NOT NULL: opsi 'lebih panjang → NULL' tidak bisa dipakai.",
                    "Target column '{}' is NOT NULL: the 'too long → NULL' option cannot be used.",
                    m.target
                ));
            }
            if has_tgt_lookup {
                return Err(tr!(
                    "Kolom tujuan '{}': opsi 'lebih panjang → NULL' tidak berlaku untuk lookup ke database tujuan.",
                    "Target column '{}': the 'too long → NULL' option does not apply to lookups into the target database.",
                    m.target
                ));
            }
            overflow_null = Some(cap);
        } else if m.on_overflow == "truncate" || has_trunc_tf {
            let cap = match (tc.max_len, tc.class.as_str()) {
                (Some(c), "str" | "bin") => c,
                _ => {
                    return Err(tr!(
                        "Kolom tujuan '{}' ({}) tidak berbatas panjang teks: opsi potong sesuai panjang kolom tidak berlaku.",
                        "Target column '{}' ({}) has no text length limit: the truncate option does not apply.",
                        m.target,
                        tc.col_type
                    ))
                }
            };
            if has_tgt_lookup {
                return Err(tr!(
                    "Kolom tujuan '{}': opsi potong sesuai panjang kolom tidak berlaku untuk lookup ke database tujuan.",
                    "Target column '{}': the truncate option does not apply to lookups into the target database.",
                    m.target
                ));
            }
            overflow_trunc = Some(cap);
        }

        let mut if_null = None;
        if let Some(val) = &m.if_null {
            if has_tgt_lookup {
                return Err(tr!(
                    "Kolom tujuan '{}': opsi nilai pengganti tidak berlaku untuk lookup ke database tujuan.",
                    "Target column '{}': the fallback value option does not apply to lookups into the target database.",
                    m.target
                ));
            }
            if tc.class == "date" && val.trim().starts_with("0000-00-00") {
                return Err(tr!(
                    "Kolom tujuan '{}' bertipe {}: tanggal '0000-00-00' tidak valid untuk strict mode. Gunakan tanggal valid (mis. '1970-01-01' atau '1900-01-01').", "Target column '{}' is {}: the date '0000-00-00' is invalid in strict mode. Use a valid date (e.g. '1970-01-01' or '1900-01-01').",
                    m.target, tc.col_type
                ));
            }
            if_null = Some(val.clone());
        }

        plans.push(XColPlan {
            target: tc.clone(),
            src_class,
            mode_name: mode_norm,
            exact: m.match_mode == "exact",
            skip_bad: m.skip_bad,
            transforms: m.transforms.clone(),
            overflow_null,
            overflow_trunc,
            if_null,
            mode: xmode,
            has_tgt_lookup,
        });
    }

    for c in &tgt_cols {
        if c.is_required() && !seen.contains(&c.name) {
            issues.push(
                Issue::new(
                    "error",
                    "wajib",
                    &t(&c.name),
                    tr!(
                        "Kolom tujuan NOT NULL tanpa default ({}) belum dipetakan.",
                        "NOT NULL target column without a default ({}) is not mapped yet.",
                        c.col_type
                    ),
                )
                .with(&c.name, 0, vec![]),
            );
        }
    }

    // Validasi UPSERT untuk PostgreSQL & SQLite (butuh PRIMARY KEY lengkap dipetakan)
    if spec.write_mode == "UPSERT" {
        if matches!(tgt_eng, Engine::Postgres | Engine::Sqlite) {
            if tgt_pk.is_empty() {
                issues.push(Issue::new(
                    "error",
                    "kunci",
                    &spec.tgt_table,
                    tr!(
                        "Mode UPSERT di {} memerlukan PRIMARY KEY pada tabel tujuan.",
                        "UPSERT mode on {} requires a PRIMARY KEY on the target table.",
                        tgt_label
                    ),
                ));
            } else if let Some(missing_pk) = tgt_pk.iter().find(|k| !seen.contains(*k)) {
                issues.push(Issue::new(
                    "error",
                    "kunci",
                    &t(missing_pk),
                    tr!(
                        "Mode UPSERT di {} memerlukan seluruh kolom PRIMARY KEY ikut dipetakan ('{missing_pk}' belum dipetakan).",
                        "UPSERT mode on {} requires every PRIMARY KEY column to be mapped ('{missing_pk}' is not mapped).",
                        tgt_label
                    ),
                ));
            }
        } else if !tgt_cols.iter().any(|c| c.key == "PRI" || c.key == "UNI") {
            issues.push(Issue::new(
                "warn",
                "kunci",
                &spec.tgt_table,
                tr!(
                    "Mode UPSERT tapi tabel tujuan tidak punya PRIMARY/UNIQUE key: semua baris akan menjadi INSERT.",
                    "UPSERT mode, but the target table has no PRIMARY/UNIQUE key: every row will become an INSERT."
                ),
            ));
        }
    }

    if spec.write_mode == "INSERT_IGNORE" {
        issues.push(Issue::new(
            "warn",
            "mode",
            &spec.tgt_table,
            "INSERT IGNORE melewati baris duplikat; jumlah baris yang dilewati dicatat di laporan.",
        ));
    }

    // Info / warning engine
    let src_engine_kind = src.table_engine_kind(&spec.src_db, &spec.src_table)?;
    let tgt_engine_kind = tgt.table_engine_kind(&spec.tgt_db, &spec.tgt_table)?;
    if src_engine_kind.eq_ignore_ascii_case("VIEW") || src_engine_kind.is_empty() {
        issues.push(Issue::new(
            "info",
            "engine",
            &spec.src_table,
            tr!(
                "Sumber berupa VIEW: pembacaan berjalan dalam snapshot READ ONLY.",
                "The source is a VIEW: it is read inside a READ ONLY snapshot."
            ),
        ));
    } else if !matches!(src_engine_kind.as_str(), "InnoDB" | "PostgreSQL" | "SQLite") {
        issues.push(Issue::new(
            "warn",
            "engine",
            &spec.src_table,
            tr!(
                "Tabel asal ber-engine {src_engine_kind}: tidak ada snapshot konsisten. Hentikan penulisan ke tabel asal selama transfer.", "The source table uses the {src_engine_kind} engine: no consistent snapshot. Stop writes to the source table during the transfer."
            ),
        ));
    }
    for j in &spec.joins {
        let jt = j.table.trim();
        let je = src.table_engine_kind(&spec.src_db, jt)?;
        if !je.is_empty() && !matches!(je.as_str(), "InnoDB" | "PostgreSQL" | "SQLite" | "VIEW") {
            issues.push(Issue::new(
                "warn",
                "engine",
                jt,
                tr!(
                    "Tabel join {jt} ber-engine {je}: tidak transaksional. Hentikan penulisan ke {jt} selama transfer.",
                    "Join table {jt} uses the {je} engine: not transactional. Stop writes to {jt} during the transfer."
                ),
            ));
        }
    }
    if !matches!(tgt_engine_kind.as_str(), "InnoDB" | "PostgreSQL" | "SQLite") {
        issues.push(Issue::new(
            "warn",
            "engine",
            &spec.tgt_table,
            tr!(
                "Tabel tujuan ber-engine {tgt_engine_kind}: tidak transaksional, ROLLBACK tidak mungkin bila gagal di tengah.",
                "The target table uses the {tgt_engine_kind} engine: not transactional, so ROLLBACK is impossible if it fails midway."
            ),
        ));
    }
    if src_eng != tgt_eng {
        issues.push(Issue::new(
            "info",
            "engine",
            &spec.tgt_table,
            tr!(
                "Transfer lintas-engine: {} → {}. Nilai & checksum diverifikasi per baris di aplikasi.",
                "Cross-engine transfer: {} → {}. Values and checksums are verified row by row in the app.",
                src_label,
                tgt_label
            ),
        ));
    }

    let base = src_eng.fq(&spec.src_db, &spec.src_table);
    let w = if spec.where_clause.trim().is_empty() { String::new() } else { format!(" WHERE ({})", spec.where_clause.trim()) };
    let from_sql = if spec.limit > 0 && !has_joins {
        let order = if pk.is_empty() { "1".to_string() } else { pk.iter().map(|c| src_eng.quote_ident(c)).collect::<Vec<_>>().join(", ") };
        format!("(SELECT * FROM {base}{w} ORDER BY {order} LIMIT {}) AS {}{src_joins_sql}", spec.limit, src_eng.quote_ident("s"))
    } else if spec.limit > 0 {
        let order = if pk.is_empty() { "1".to_string() } else { pk.iter().map(|c| src_eng.quote_ident(c)).collect::<Vec<_>>().join(", ") };
        format!("(SELECT * FROM {base} ORDER BY {order} LIMIT {}) AS {}{src_joins_sql}{w}", spec.limit, src_eng.quote_ident("s"))
    } else {
        format!("{base} AS {}{src_joins_sql}{w}", src_eng.quote_ident("s"))
    };

    if sreg.specs.is_empty() {
        // Mis. semua kolom dipetakan sebagai constant / NULL: tetap baca 1 kolom dummy agar jumlah baris sesuai.
        sreg.specs.push(SelectColSpec { sql_expr: "1".into(), is_bin: false, is_bool: false, is_bit: false });
        sreg.names.push("_one".into());
    }
    let proj = sreg.specs.iter().map(|s| s.sql_expr.as_str()).collect::<Vec<_>>().join(", ");
    let display_select_sql = format!("SELECT {proj} FROM {from_sql}");

    let has_where = (spec.limit == 0 || has_joins) && !spec.where_clause.trim().is_empty();
    Ok(XPrepared {
        pk,
        pk_idxs,
        tgt_pk,
        select_specs: sreg.specs,
        display_select_sql,
        from_sql,
        has_where,
        has_joins,
        plans,
        issues,
        src_engine: src_label.into(),
        tgt_engine: tgt_label.into(),
        tgt_engine_kind: tgt_eng,
        src_col_names: sreg.names,
    })
}

// --------------------------------------------------------------------------
// Evaluasi baris & pengumpulan temuan statistik
// --------------------------------------------------------------------------

struct ColIssueTracker {
    // null error
    nulls: u64,
    null_ex: Vec<String>,
    // length error
    len_errs: u64,
    len_max: u64,
    len_ex: Vec<String>,
    // overflow warn
    ov_null_n: u64,
    ov_null_ex: Vec<String>,
    ov_trunc_n: u64,
    ov_trunc_ex: Vec<String>,
    // if_null warn
    if_null_n: u64,
    if_null_ex: Vec<String>,
    // zero date error
    zeros: u64,
    zero_ex: Vec<String>,
    // nonnum error
    nonnum: u64,
    nonnum_ex: Vec<String>,
    // valuemap missing
    vm_rows: u64,
    vm_groups: HashMap<String, u64>,
    // firstfilled conflicts: combo -> (count, examples)
    ff_groups: HashMap<String, (u64, Vec<String>)>,
    // lookup per-step: (missing_count, missing_distinct_keys, amb_count, amb_keys)
    lk_missing: Vec<(u64, HashSet<Vec<u8>>, Vec<String>)>,
    lk_amb: Vec<(u64, HashSet<Vec<u8>>, Vec<String>)>,
    // skip_bad stats: reason -> count, + samples
    skip_reasons: BTreeMap<String, u64>,
    skip_rows: u64,
    skip_ex: Vec<String>,
}

impl ColIssueTracker {
    fn new(plan: &XColPlan) -> Self {
        let lk_steps = match &plan.mode {
            XMode::Lookup { steps, .. } => steps.len(),
            _ => 0,
        };
        ColIssueTracker {
            nulls: 0,
            null_ex: Vec::new(),
            len_errs: 0,
            len_max: 0,
            len_ex: Vec::new(),
            ov_null_n: 0,
            ov_null_ex: Vec::new(),
            ov_trunc_n: 0,
            ov_trunc_ex: Vec::new(),
            if_null_n: 0,
            if_null_ex: Vec::new(),
            zeros: 0,
            zero_ex: Vec::new(),
            nonnum: 0,
            nonnum_ex: Vec::new(),
            vm_rows: 0,
            vm_groups: HashMap::new(),
            ff_groups: HashMap::new(),
            lk_missing: vec![(0, HashSet::new(), Vec::new()); lk_steps],
            lk_amb: vec![(0, HashSet::new(), Vec::new()); lk_steps],
            skip_reasons: BTreeMap::new(),
            skip_rows: 0,
            skip_ex: Vec::new(),
        }
    }
}

fn push_ex(vec: &mut Vec<String>, ex: impl FnOnce() -> String, cap: usize) {
    if vec.len() < cap {
        vec.push(ex());
    }
}

fn pk_prefix(prep: &XPrepared, row: &[XVal]) -> String {
    prep.pk
        .iter()
        .zip(&prep.pk_idxs)
        .map(|(k, &idx)| format!("{k}={}", row.get(idx).and_then(XVal::to_display).unwrap_or_else(|| "NULL".into())))
        .collect::<Vec<_>>()
        .join(", ")
}

fn row_ex(prep: &XPrepared, row: &[XVal], target: &str, val: &XVal, with_len: bool) -> String {
    let mut parts = Vec::new();
    let pk = pk_prefix(prep, row);
    if !pk.is_empty() {
        parts.push(pk);
    }
    let disp = val.to_display().unwrap_or_else(|| "NULL".into());
    let len_s = if with_len { tr!(" ({} karakter)", " ({} characters)", disp.chars().count()) } else { String::new() };
    parts.push(format!("{target}={disp}{len_s}"));
    format!("[{}]", parts.join(", "))
}

type SkipItem = (usize, String, String);
type EvalRowOut = (Vec<XVal>, Vec<SkipItem>);

/// Evaluasi satu baris untuk seluruh kolom rencana; bila `track` aktif, kumpulkan temuan validasi/statistik.
fn eval_row(prep: &XPrepared, row: &[XVal], lenient: bool, mut trackers: Option<&mut Vec<ColIssueTracker>>) -> Result<EvalRowOut, String> {
    let mut out = Vec::with_capacity(prep.plans.len());
    let mut row_skips: Vec<(usize, String, String)> = Vec::new();

    for (ci, pl) in prep.plans.iter().enumerate() {
        let tr = trackers.as_deref_mut().map(|v| &mut v[ci]);
        let mut tr = tr;
        let mut skip_reasons_col: Vec<String> = Vec::new();
        let mut raw_display_for_skip: Option<String> = None;

        // 1. Hitung nilai awal berdasar mode
        let mut val: XVal = match &pl.mode {
            XMode::Column(idx) => apply_transforms_val(row[*idx].clone(), &pl.transforms),
            XMode::Concat { idxs, sep } => {
                let parts: Vec<String> = idxs.iter().filter_map(|&i| row[i].to_display()).collect();
                let joined = XVal::Text(parts.join(sep));
                apply_transforms_val(joined, &pl.transforms)
            }
            XMode::Constant(s) => apply_transforms_val(XVal::Text(s.clone()), &pl.transforms),
            XMode::Null => apply_transforms_val(XVal::Null, &pl.transforms),
            XMode::Expr(idx) => apply_transforms_val(row[*idx].clone(), &pl.transforms),
            XMode::ValueMap { src_idx, vm } => {
                let raw = &row[*src_idx];
                raw_display_for_skip = Some(raw.to_display().unwrap_or_else(|| "NULL".into()));
                let eff = if vm.empty_as_null {
                    match raw.to_display() {
                        Some(s) if s.trim().is_empty() => None,
                        other => other,
                    }
                } else {
                    raw.to_display()
                };
                match eff {
                    None => XVal::Null,
                    Some(s) => {
                        let k = if vm.loose { s.trim().to_lowercase() } else { s.clone() };
                        if let Some(mapped) = vm.map.get(&k) {
                            match mapped {
                                Some(t) => XVal::Text(t.clone()),
                                None => XVal::Null,
                            }
                        } else {
                            if pl.skip_bad && vm.on_missing == "error" {
                                skip_reasons_col.push(tr!("nilai belum terdaftar di pemetaan", "value not listed in the map"));
                            } else if let Some(ref mut t) = tr {
                                t.vm_rows += 1;
                                *t.vm_groups.entry(s.clone()).or_insert(0) += 1;
                            }
                            if vm.on_missing == "keep" {
                                XVal::Text(s)
                            } else {
                                XVal::Null
                            }
                        }
                    }
                }
            }
            XMode::FirstFilled(ff) => {
                let filled_flags: Vec<bool> = ff.source_idxs.iter().map(|&i| is_filled_val(&row[i])).collect();
                let filled_names: Vec<&str> = ff.sources.iter().zip(&filled_flags).filter(|(_, &f)| f).map(|(s, _)| s.as_str()).collect();
                raw_display_for_skip = Some(
                    ff.sources
                        .iter()
                        .zip(&ff.source_idxs)
                        .map(|(s, &i)| format!("{s}={}", row[i].to_display().unwrap_or_else(|| "NULL".into())))
                        .collect::<Vec<_>>()
                        .join(" | "),
                );
                let combo = if filled_names.len() > 1 { Some(filled_names.join(",")) } else { None };
                let picked_col: Option<&str> = if let Some(ref ckey) = combo {
                    let rule_pick = ff.rules.get(ckey).map(String::as_str);
                    if let Some(ref mut t) = tr {
                        let entry = t.ff_groups.entry(ckey.clone()).or_insert_with(|| (0, Vec::new()));
                        entry.0 += 1;
                        if entry.1.len() < 20 {
                            let mut ex_parts = Vec::new();
                            let pkp = pk_prefix(prep, row);
                            if !pkp.is_empty() {
                                ex_parts.push(pkp);
                            }
                            for ((sname, &sidx), &isf) in ff.sources.iter().zip(&ff.source_idxs).zip(&filled_flags) {
                                if isf {
                                    ex_parts.push(format!("{sname}={}", row[sidx].to_text_lossy()));
                                }
                            }
                            entry.1.push(ex_parts.join(", "));
                        }
                    }
                    if let Some(p) = rule_pick {
                        Some(p)
                    } else if ff.on_conflict == "first" {
                        Some(filled_names[0])
                    } else {
                        if pl.skip_bad {
                            skip_reasons_col.push(tr!("lebih dari satu kolom terisi", "more than one column filled"));
                        }
                        filled_names.first().copied()
                    }
                } else {
                    filled_names.first().copied()
                };
                match picked_col {
                    None => XVal::Null,
                    Some(col_name) => {
                        let pos = ff.sources.iter().position(|s| s == col_name).unwrap_or(0);
                        if let Some(lbls) = &ff.labels {
                            XVal::Text(lbls[pos].clone())
                        } else {
                            row[ff.source_idxs[pos]].clone()
                        }
                    }
                }
            }
            XMode::Lookup { src_idxs, empty_as_null, loose, on_missing, steps } => {
                raw_display_for_skip =
                    Some(src_idxs.iter().map(|&i| row[i].to_display().unwrap_or_else(|| "NULL".into())).collect::<Vec<_>>().join(" | "));
                let mut cur_parts: Vec<Vec<u8>> = Vec::with_capacity(src_idxs.len());
                let mut cur_disp: Vec<String> = Vec::with_capacity(src_idxs.len());
                let mut any_null = false;
                for &idx in src_idxs {
                    let mut iv = row[idx].clone();
                    if *empty_as_null {
                        if let Some(s) = iv.to_display() {
                            if s.trim().is_empty() {
                                iv = XVal::Null;
                            }
                        }
                    }
                    iv = apply_transforms_val(iv, &pl.transforms);
                    match norm_key_part(&iv, *loose) {
                        None => {
                            any_null = true;
                            break;
                        }
                        Some(k) => {
                            cur_disp.push(iv.to_text_lossy());
                            cur_parts.push(k);
                        }
                    }
                }
                if any_null {
                    XVal::Null
                } else {
                    let mut result_val = XVal::Null;
                    let mut stop = false;
                    for (si, st) in steps.iter().enumerate() {
                        let key = join_key_parts(&cur_parts);
                        if st.ambiguous.contains(&key) {
                            if let Some(ref mut t) = tr {
                                let entry = &mut t.lk_amb[si];
                                entry.0 += 1;
                                if entry.1.insert(key.clone()) && entry.2.len() < 5 {
                                    entry.2.push(transfer::show_key(&key));
                                }
                            }
                            stop = true;
                            result_val = XVal::Null;
                            break;
                        }
                        if let Some(found) = st.dict.get(&key) {
                            if si + 1 < steps.len() {
                                match norm_key_part(found, st.loose) {
                                    None => {
                                        stop = true;
                                        result_val = XVal::Null;
                                        break;
                                    }
                                    Some(next_k) => {
                                        cur_parts = vec![next_k];
                                        cur_disp = vec![found.to_text_lossy()];
                                    }
                                }
                            } else {
                                result_val = found.clone();
                            }
                        } else {
                            if pl.skip_bad {
                                skip_reasons_col.push(tr!("tidak ketemu di {}", "not found in {}", st.label));
                            } else if tr.is_none() && !lenient && on_missing != "null" {
                                return Err(tr!(
                                    "Nilai lookup {} untuk kolom '{}' tidak ditemukan di {}.",
                                    "Lookup value {} for column '{}' was not found in {}.",
                                    transfer::show_key(&key),
                                    pl.target.name,
                                    st.label
                                ));
                            } else if let Some(ref mut t) = tr {
                                let entry = &mut t.lk_missing[si];
                                entry.0 += 1;
                                if entry.1.insert(key.clone()) && entry.2.len() < 5 {
                                    entry.2.push(transfer::show_key(&key));
                                }
                            }
                            stop = true;
                            result_val = XVal::Null;
                            break;
                        }
                    }
                    if stop {
                        XVal::Null
                    } else {
                        result_val
                    }
                }
            }
        };

        // 2. Overflow (on_overflow = null / truncate)
        if let Some(cap) = pl.overflow_null {
            if let Some(s) = val.to_display() {
                if s.chars().count() as u64 > cap {
                    if let Some(ref mut t) = tr {
                        t.ov_null_n += 1;
                        push_ex(&mut t.ov_null_ex, || row_ex(prep, row, &pl.target.name, &val, true), 5);
                    }
                    val = XVal::Null;
                }
            }
        } else if let Some(cap) = pl.overflow_trunc {
            if let Some(s) = val.to_display() {
                if s.chars().count() as u64 > cap {
                    if let Some(ref mut t) = tr {
                        t.ov_trunc_n += 1;
                        push_ex(&mut t.ov_trunc_ex, || row_ex(prep, row, &pl.target.name, &val, true), 5);
                    }
                    let truncated: String = s.chars().take(cap as usize).collect();
                    val = XVal::Text(truncated);
                }
            }
        }

        // 3. Nilai pengganti bila NULL/kosong (if_null)
        if let Some(rep_val) = &pl.if_null {
            let is_empty_or_null = if pl.target.class == "date" {
                match val.to_display() {
                    None => true,
                    Some(s) => s.trim().is_empty() || s.starts_with("0000-00-00"),
                }
            } else {
                val.is_null()
            };
            if is_empty_or_null {
                if let Some(ref mut t) = tr {
                    t.if_null_n += 1;
                    push_ex(&mut t.if_null_ex, || row_ex(prep, row, &pl.target.name, &val, false), 5);
                }
                val = XVal::Text(rep_val.clone());
            }
        }

        // 4. Cek constraint target (NULL di NOT NULL, panjang > cap, tanggal 0000-00-00, bukan angka)
        if !pl.target.nullable && val.is_null() {
            if pl.skip_bad {
                skip_reasons_col.push(tr!("NULL di kolom NOT NULL", "NULL in a NOT NULL column"));
            } else if let Some(ref mut t) = tr {
                t.nulls += 1;
                push_ex(&mut t.null_ex, || row_ex(prep, row, &pl.target.name, &val, false), 5);
            }
        }
        if !pl.has_tgt_lookup {
            if let (Some(cap), true) = (pl.target.max_len, matches!(pl.target.class.as_str(), "str" | "bin")) {
                if pl.overflow_null.is_none() && pl.overflow_trunc.is_none() {
                    if let Some(s) = val.to_display() {
                        let clen = s.chars().count() as u64;
                        if clen > cap {
                            if pl.skip_bad {
                                skip_reasons_col.push(tr!("lebih dari {cap} karakter", "longer than {cap} characters"));
                            } else if let Some(ref mut t) = tr {
                                t.len_errs += 1;
                                t.len_max = t.len_max.max(clen);
                                push_ex(&mut t.len_ex, || row_ex(prep, row, &pl.target.name, &val, true), 5);
                            }
                        }
                    }
                }
            }
            if pl.target.class == "date" && prep.tgt_engine_kind != Engine::Sqlite {
                if let Some(s) = val.to_display() {
                    if s.starts_with("0000-00-00") {
                        if pl.skip_bad {
                            skip_reasons_col.push("tanggal 0000-00-00".into());
                        } else if let Some(ref mut t) = tr {
                            t.zeros += 1;
                            push_ex(&mut t.zero_ex, || row_ex(prep, row, &pl.target.name, &val, false), 5);
                        }
                    }
                }
            }
            if pl.target.class == "num" && pl.src_class != "num" && !val.is_null() {
                let ok_num = match &val {
                    XVal::Int(_) | XVal::UInt(_) | XVal::Float(_) => true,
                    XVal::Bool(_) => transfer::is_bool_target(&pl.target),
                    _ => {
                        let s = val.to_text_lossy();
                        is_ascii_number(&s) || (transfer::is_bool_target(&pl.target) && parse_bool_text(&s).is_some())
                    }
                };
                if !ok_num {
                    if pl.skip_bad {
                        skip_reasons_col.push("bukan angka".into());
                    } else if let Some(ref mut t) = tr {
                        t.nonnum += 1;
                        push_ex(&mut t.nonnum_ex, || row_ex(prep, row, &pl.target.name, &val, false), 5);
                    }
                }
            }
        }

        if !skip_reasons_col.is_empty() {
            let reason = skip_reasons_col.join("; ");
            let disp = raw_display_for_skip.unwrap_or_else(|| val.to_display().unwrap_or_else(|| "NULL".into()));
            if let Some(ref mut t) = tr {
                t.skip_rows += 1;
                for r in &skip_reasons_col {
                    *t.skip_reasons.entry(r.clone()).or_insert(0) += 1;
                }
                push_ex(&mut t.skip_ex, || row_ex(prep, row, &pl.target.name, &XVal::Text(disp.clone()), false), 5);
            }
            row_skips.push((ci, reason, disp));
        }

        out.push(val);
    }

    Ok((out, row_skips))
}

fn fixes_for_x(kind: &str, pl: &XColPlan) -> Vec<Fix> {
    let dummy = transfer::ColPlan {
        target: pl.target.clone(),
        expr: String::new(),
        src_class: pl.src_class.clone(),
        src_steps: vec![],
        tgt_lookup: None,
        null_missing: pl.mode_name == "lookup" && matches!(&pl.mode, XMode::Lookup { on_missing, .. } if on_missing == "null"),
        vmap: None,
        ff: None,
        overflow_null: pl.overflow_null.map(|c| (String::new(), c)),
        overflow_trunc: pl.overflow_trunc.map(|c| (String::new(), c)),
        if_null: pl.if_null.as_ref().map(|v| (String::new(), v.clone())),
        mode: pl.mode_name.clone(),
        exact: pl.exact,
        skip_bad: pl.skip_bad,
        skip_keys: vec![],
        display: String::new(),
    };
    transfer::fixes_for(kind, &dummy)
}

fn finalize_trackers(prep: &XPrepared, trackers: Vec<ColIssueTracker>, issues: &mut Vec<Issue>, tgt_table: &str) -> (Vec<FfConflict>, u64) {
    let mut ff_conflicts = Vec::new();
    let mut rows_excluded = 0u64;

    for (pl, tr) in prep.plans.iter().zip(trackers) {
        let tc = &pl.target;
        let obj = format!("{tgt_table}.{}", tc.name);

        if tr.skip_rows > 0 {
            let reasons = tr.skip_reasons.iter().map(|(r, c)| format!("{r} ({c})")).collect::<Vec<_>>().join(", ");
            let ex = if tr.skip_ex.is_empty() { String::new() } else { tr!(" Contoh: {}.", " Example: {}.", tr.skip_ex.join(", ")) };
            issues.push(
                Issue::new(
                    "warn",
                    "lewati",
                    &obj,
                    tr!(
                        "{} baris dilewati (tidak dimigrasikan): {reasons}.{ex} Data di database asal tidak berubah; simpan daftarnya (CSV) untuk diperbaiki.", "{} rows skipped (not migrated): {reasons}.{ex} Data in the source database is unchanged; save the list (CSV) to fix them.",
                        tr.skip_rows
                    ),
                )
                .with(&tc.name, tr.skip_rows, vec![]),
            );
            rows_excluded += tr.skip_rows;
        }

        if let XMode::Lookup { on_missing, steps, .. } = &pl.mode {
            for (si, st) in steps.iter().enumerate() {
                let (amb_n, _, ref amb_ex) = tr.lk_amb[si];
                if amb_n > 0 {
                    issues.push(
                        Issue::new(
                            "error",
                            "lookup",
                            &obj,
                            tr!(
                                "{amb_n} baris cocok dengan lebih dari satu nilai di {} — lookup ambigu. Contoh: {}",
                                "{amb_n} rows match more than one value in {} — ambiguous lookup. Example: {}",
                                st.label,
                                amb_ex.join(", ")
                            ),
                        )
                        .with(&tc.name, amb_n, fixes_for_x("lookup-ambigu", pl)),
                    );
                }
                let (miss_n, ref miss_keys, ref miss_ex) = tr.lk_missing[si];
                if miss_n > 0 {
                    if on_missing == "null" {
                        issues.push(Issue::new(
                            "warn",
                            "lookup",
                            &obj,
                            tr!(
                                "{} nilai berbeda tidak ditemukan di {} ({miss_n} baris) → diisi NULL. Contoh: {}",
                                "{} distinct values not found in {} ({miss_n} rows) → set to NULL. Example: {}",
                                miss_keys.len(),
                                st.label,
                                miss_ex.join(", ")
                            ),
                        ));
                    } else {
                        let mut fixes = fixes_for_x("lookup", pl);
                        if miss_keys.iter().any(|b| transfer::looks_like_mmyyyy(b)) {
                            fixes.insert(0, transfer::fix("mmyyyy_to_yyyymm"));
                        } else if miss_keys.iter().any(|b| transfer::looks_like_yyyymm(b)) {
                            fixes.insert(0, transfer::fix("yyyymm_to_mmyyyy"));
                        }
                        issues.push(
                            Issue::new(
                                "error",
                                "lookup",
                                &obj,
                                tr!(
                                    "{} nilai berbeda tidak ditemukan di {} ({miss_n} baris). Contoh: {}",
                                    "{} distinct values not found in {} ({miss_n} rows). Example: {}",
                                    miss_keys.len(),
                                    st.label,
                                    miss_ex.join(", ")
                                ),
                            )
                            .with(&tc.name, miss_n, fixes),
                        );
                    }
                }
            }
        }

        if let XMode::ValueMap { vm, .. } = &pl.mode {
            if tr.vm_rows > 0 {
                let mut pairs: Vec<(&String, &u64)> = tr.vm_groups.iter().collect();
                pairs.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
                let shown = pairs
                    .iter()
                    .take(5)
                    .map(|(v, c)| tr!("{} ({c} baris)", "{} ({c} rows)", transfer::show_key(v.as_bytes())))
                    .collect::<Vec<_>>()
                    .join(", ");
                let msg = tr!(
                    "{} nilai asal belum terdaftar di pemetaan ({} baris). Contoh: {shown}",
                    "{} source values are not listed in the map ({} rows). Example: {shown}",
                    pairs.len(),
                    tr.vm_rows
                );
                match vm.on_missing.as_str() {
                    "keep" => {
                        issues.push(Issue::new("warn", "ganti-nilai", &obj, tr!("{msg} → dibiarkan apa adanya.", "{msg} → kept as is.")))
                    }
                    "null" => issues.push(Issue::new("warn", "ganti-nilai", &obj, tr!("{msg} → diisi NULL.", "{msg} → set to NULL."))),
                    _ => issues.push(Issue::new("error", "ganti-nilai", &obj, msg).with(
                        &tc.name,
                        tr.vm_rows,
                        fixes_for_x("ganti-nilai", pl),
                    )),
                }
            }
        }

        if let XMode::FirstFilled(ff) = &pl.mode {
            let mut entries: Vec<(String, u64, Vec<String>)> = tr.ff_groups.into_iter().map(|(k, (n, ex))| (k, n, ex)).collect();
            entries.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            for (key, rows, examples) in entries {
                let cols: Vec<String> = key.split(',').map(String::from).collect();
                let shown = cols.join(" + ");
                let ex = examples.iter().take(5).map(|e| format!("[{e}]")).collect::<Vec<_>>().join(", ");
                let more = if rows as usize > examples.len().min(5) { " …" } else { "" };
                let pick = ff.rules.get(&key).cloned();
                let msg = tr!(
                    "{rows} baris terisi bersamaan di {shown}. Contoh: {ex}{more}",
                    "{rows} rows have several columns filled at once in {shown}. Example: {ex}{more}"
                );
                let pick = match (&pick, ff.on_conflict.as_str()) {
                    (Some(c), _) => {
                        issues.push(Issue::new("info", "kolom-terisi", &obj, format!("{msg} → diakui {c}.")));
                        pick
                    }
                    (None, "first") => {
                        issues.push(Issue::new(
                            "warn",
                            "kolom-terisi",
                            &obj,
                            tr!("{msg} → dipakai {} (pertama pada urutan).", "{msg} → using {} (first in order).", cols[0]),
                        ));
                        Some(cols[0].clone())
                    }
                    _ => {
                        if !pl.skip_bad {
                            issues.push(
                                Issue::new(
                                    "error",
                                    "kolom-terisi",
                                    &obj,
                                    tr!(
                                        "{msg}. Pilih kolom yang diakui, atau \"Pakai yang pertama\".",
                                        "{msg}. Choose the column to keep, or \"Use first\"."
                                    ),
                                )
                                .with(&tc.name, rows, fixes_for_x("kolom-terisi", pl)),
                            );
                        }
                        None
                    }
                };
                ff_conflicts.push(FfConflict { target: tc.name.clone(), sources: ff.sources.clone(), cols, rows, examples, pick });
            }
        }

        if tr.nulls > 0 {
            let ex = if tr.null_ex.is_empty() { String::new() } else { tr!(" Contoh: {}.", " Example: {}.", tr.null_ex.join(", ")) };
            issues.push(
                Issue::new(
                    "error",
                    "null",
                    &obj,
                    tr!(
                        "{} baris bernilai NULL, kolom tujuan NOT NULL.{ex} Beri transformasi/default atau ubah kolom tujuan.",
                        "{} rows are NULL but the target column is NOT NULL.{ex} Add a transform/default or change the target column.",
                        tr.nulls
                    ),
                )
                .with(&tc.name, tr.nulls, fixes_for_x("null", pl)),
            );
        }
        if tr.ov_null_n > 0 {
            let cap = pl.overflow_null.unwrap_or(0);
            let ex = if tr.ov_null_ex.is_empty() { String::new() } else { tr!(" Contoh: {}.", " Example: {}.", tr.ov_null_ex.join(", ")) };
            issues.push(Issue::new(
                "warn",
                "panjang",
                &obj,
                tr!(
                    "{} baris lebih panjang dari {} ({cap}) → diisi NULL (tidak dipotong).{ex} Perbaiki baris ini di sumber lalu migrasikan ulang kolomnya.", "{} rows are longer than {} ({cap}) → set to NULL (not truncated).{ex} Fix these rows at the source, then migrate the column again.",
                    tr.ov_null_n, tc.col_type
                ),
            ));
        }
        if tr.ov_trunc_n > 0 {
            let cap = pl.overflow_trunc.unwrap_or(0);
            let ex =
                if tr.ov_trunc_ex.is_empty() { String::new() } else { tr!(" Contoh: {}.", " Example: {}.", tr.ov_trunc_ex.join(", ")) };
            issues.push(Issue::new(
                "warn",
                "panjang",
                &obj,
                tr!(
                    "{} baris lebih panjang dari {} ({cap}) -> dipotong menjadi {cap} karakter.{ex}",
                    "{} rows are longer than {} ({cap}) -> truncated to {cap} characters.{ex}",
                    tr.ov_trunc_n,
                    tc.col_type
                ),
            ));
        }
        if tr.if_null_n > 0 {
            let val = pl.if_null.as_deref().unwrap_or("");
            let ex = if tr.if_null_ex.is_empty() { String::new() } else { tr!(" Contoh: {}.", " Example: {}.", tr.if_null_ex.join(", ")) };
            issues.push(
                Issue::new(
                    "warn",
                    "null",
                    &obj,
                    tr!(
                        "{} baris bernilai NULL/kosong → diisi nilai pengganti '{val}'.{ex}",
                        "{} rows are NULL/empty → filled with fallback value '{val}'.{ex}",
                        tr.if_null_n
                    ),
                )
                .with(&tc.name, tr.if_null_n, vec![]),
            );
        }
        if tr.len_errs > 0 {
            let cap = tc.max_len.unwrap_or(0);
            let ex = if tr.len_ex.is_empty() { String::new() } else { tr!(" Contoh: {}.", " Example: {}.", tr.len_ex.join(", ")) };
            issues.push(
                Issue::new(
                    "error",
                    "panjang",
                    &obj,
                    tr!(
                        "Data terpanjang {} karakter > kapasitas {} ({cap}); {} baris melebihi.{ex} Data akan terpotong — perbaiki datanya (atau tambah transformasi), jangan sekadar memperbesar kolom tujuan.", "Longest value is {} characters > capacity {} ({cap}); {} rows exceed it.{ex} The data would be truncated — fix the data (or add a transform) rather than just enlarging the target column.",
                        tr.len_max, tc.col_type, tr.len_errs
                    ),
                )
                .with(&tc.name, tr.len_errs, fixes_for_x("panjang", pl)),
            );
        }
        if tr.zeros > 0 {
            let ex = if tr.zero_ex.is_empty() { String::new() } else { tr!(" Contoh: {}.", " Example: {}.", tr.zero_ex.join(", ")) };
            issues.push(
                Issue::new(
                    "error",
                    "tanggal",
                    &obj,
                    tr!(
                        "{} baris bertanggal '0000-00-00'.{ex} Tambahkan transformasi 'Tanggal 0000 -> NULL' (kolom tujuan harus NULL-able), isi nilai pengganti, atau pakai fallback kolom lain.", "{} rows have the date '0000-00-00'.{ex} Add the 'Dates 0000-00-00 -> NULL' transform (the target column must be nullable), use a fallback value, or fall back to another column.",
                        tr.zeros
                    ),
                )
                .with(&tc.name, tr.zeros, fixes_for_x("tanggal", pl)),
            );
        }
        if tr.nonnum > 0 {
            let ex = if tr.nonnum_ex.is_empty() { String::new() } else { tr!(" Contoh: {}.", " Example: {}.", tr.nonnum_ex.join(", ")) };
            issues.push(
                Issue::new(
                    "error",
                    "angka",
                    &obj,
                    tr!(
                        "{} baris bukan angka valid untuk kolom {}.{ex}",
                        "{} rows are not valid numbers for column {}.{ex}",
                        tr.nonnum,
                        tc.col_type
                    ),
                )
                .with(&tc.name, tr.nonnum, fixes_for_x("angka", pl)),
            );
        }
    }

    (ff_conflicts, rows_excluded)
}

fn check_join_fanout_x(src: &mut EngineConn, spec: &TransferSpec, joined_total: u64, issues: &mut Vec<Issue>) -> Result<(), String> {
    if spec.joins.is_empty() || spec.limit > 0 {
        return Ok(());
    }
    let base_rows = src.count_rows(&spec.src_db, &spec.src_table)?;
    if joined_total > base_rows {
        issues.push(Issue::new(
            "warn",
            "join",
            &spec.src_table,
            tr!(
                "Hasil JOIN menghasilkan {joined_total} baris, lebih banyak dari tabel utama ({base_rows} baris, +{} baris ganda / fan-out). Periksa kunci ON apakah ada duplikat di tabel join.", "The JOIN produces {joined_total} rows, more than the main table ({base_rows} rows, +{} duplicated rows / fan-out). Check the ON keys for duplicates in the join table.",
                joined_total - base_rows
            ),
        ));
    } else if joined_total == base_rows {
        issues.push(Issue::new(
            "info",
            "join",
            &spec.src_table,
            tr!(
                "JOIN 1-ke-1 bersih: {joined_total} baris cocok tepat dengan tabel utama ({base_rows} baris, tanpa fan-out).",
                "Clean 1-to-1 JOIN: {joined_total} rows match the main table exactly ({base_rows} rows, no fan-out)."
            ),
        ));
    } else {
        issues.push(Issue::new(
            "info",
            "join",
            &spec.src_table,
            tr!(
                "Tabel utama memiliki {base_rows} baris; setelah JOIN/filter menghasilkan {joined_total} baris.",
                "The main table has {base_rows} rows; after JOIN/filter there are {joined_total} rows."
            ),
        ));
    }
    Ok(())
}

// --------------------------------------------------------------------------
// Entry points publik (preflight, run, export_skipped)
// --------------------------------------------------------------------------

pub fn preflight(spec: &TransferSpec, sc: &ConnConfig, tc: &ConnConfig, deep: bool) -> Result<Preflight, String> {
    let mut src_b = open_conn(sc, Some(&spec.src_db))?;
    let mut tgt_b = open_conn(tc, Some(&spec.tgt_db))?;
    let prep = prepare_x(spec, &mut src_b.conn, &mut tgt_b.conn, src_b.label, tgt_b.label)?;
    let mut issues = prep.issues.clone();
    let has_lookup = prep.plans.iter().any(|pl| matches!(pl.mode, XMode::Lookup { .. } | XMode::ValueMap { .. } | XMode::FirstFilled(_)));

    src_b.conn.begin_snapshot()?;
    let mut sample_rows: Vec<Vec<Option<String>>> = Vec::new();
    let mut ff_conflicts = Vec::new();
    let mut rows_excluded = 0u64;

    let source_rows = if deep {
        let mut trackers: Vec<ColIssueTracker> = prep.plans.iter().map(ColIssueTracker::new).collect();
        let mut total_joined = 0u64;
        let mut kept_rows = 0u64;
        let stream_res = src_b.conn.stream_select(&prep.select_specs, &prep.from_sql, None, &mut |raw| {
            total_joined += 1;
            let (vals, skips) = eval_row(&prep, &raw, true, Some(&mut trackers))?;
            if skips.is_empty() {
                kept_rows += 1;
                if sample_rows.len() < 10 {
                    sample_rows.push(vals.iter().map(XVal::to_display).collect());
                }
            }
            Ok(())
        });
        if let Err(e) = stream_res {
            src_b.conn.end_snapshot();
            return Err(e);
        }
        let (fc, _excl_sum) = finalize_trackers(&prep, trackers, &mut issues, &spec.tgt_table);
        ff_conflicts = fc;
        rows_excluded = total_joined.saturating_sub(kept_rows);
        check_join_fanout_x(&mut src_b.conn, spec, total_joined, &mut issues)?;
        Some(kept_rows)
    } else {
        let stream_res = src_b.conn.stream_select(&prep.select_specs, &prep.from_sql, Some(10), &mut |raw| {
            let (vals, _) = eval_row(&prep, &raw, true, None)?;
            sample_rows.push(vals.iter().map(XVal::to_display).collect());
            Ok(())
        });
        if let Err(e) = stream_res {
            src_b.conn.end_snapshot();
            return Err(e);
        }
        None
    };

    src_b.conn.end_snapshot();
    let _ = &prep.src_col_names;

    if has_lookup && !deep {
        issues.push(Issue::new(
            "info",
            "lookup",
            &spec.tgt_table,
            tr!("Nilai lookup/ganti nilai yang tidak ketemu atau tidak terdaftar baru diperiksa saat Validasi Penuh. Di contoh lookup, nilai tak ketemu tampil NULL.", "Lookup/value-map values that are missing or unmapped are only checked during Full Validation. In the lookup sample, missing values show as NULL."),
        ));
    }
    let target_rows = tgt_b.conn.count_rows(&spec.tgt_db, &spec.tgt_table)?;
    if target_rows > 0 && !spec.truncate_first {
        issues.push(Issue::new(
            "info",
            "tujuan",
            &spec.tgt_table,
            tr!("Tabel tujuan sudah berisi {target_rows} baris; data baru ditambahkan. Checksum kolom hanya bisa diverifikasi penuh bila tabel tujuan kosong.", "The target table already has {target_rows} rows; new data will be appended. Column checksums can only be fully verified when the target table is empty."),
        ));
    }
    if !deep {
        issues.push(Issue::new(
            "info",
            "analisis",
            &spec.src_table,
            tr!("Analisis isi data (NULL, panjang, tanggal 0000, angka) belum dijalankan. Analisis tetap otomatis dijalankan sebelum transfer.", "Data analysis (NULL, length, 0000 dates, numbers) has not run yet. It still runs automatically before the transfer."),
        ));
    }
    let can_run = !issues.iter().any(|i| i.level == "error");
    Ok(Preflight {
        issues,
        can_run,
        select_sql: prep.display_select_sql,
        sample_columns: prep.plans.iter().map(|x| x.target.name.clone()).collect(),
        sample_rows,
        source_rows,
        target_rows,
        deep,
        src_engine: prep.src_engine,
        tgt_engine: prep.tgt_engine,
        ff_conflicts,
        rows_excluded,
    })
}

pub fn run(
    spec: &TransferSpec,
    sc: &ConnConfig,
    tc: &ConnConfig,
    job: &str,
    progress: &dyn Fn(Progress),
    rep: &mut Report,
) -> Result<(), String> {
    let emit = |stage: &str, done: u64, total: u64, msg: String| {
        progress(Progress { job: job.into(), stage: stage.into(), done, total, message: msg });
    };

    let mut src_b = open_conn(sc, Some(&spec.src_db))?;
    let mut tgt_b = open_conn(tc, Some(&spec.tgt_db))?;

    emit("validasi", 0, 0, tr!("Validasi struktur & pemetaan kolom...", "Validating structure & column mapping..."));
    let prep = prepare_x(spec, &mut src_b.conn, &mut tgt_b.conn, src_b.label, tgt_b.label)?;
    rep.issues = prep.issues.clone();
    rep.select_sql = prep.display_select_sql.clone();

    emit("analisis", 0, 0, tr!("Menganalisis isi data sumber (snapshot konsisten)...", "Analyzing source data (consistent snapshot)..."));
    src_b.conn.begin_snapshot()?;

    let same_sqlite = same_sqlite_file(sc, tc);
    let mut trackers: Vec<ColIssueTracker> = prep.plans.iter().map(ColIssueTracker::new).collect();
    let mut acc = ChecksumAcc::new(prep.plans.len());
    let mut total_joined = 0u64;
    let mut kept_rows = 0u64;
    let mut buffered_rows: Vec<Vec<XVal>> = Vec::new();
    let tgt_meta: Vec<(&str, bool)> = prep.plans.iter().map(|p| (p.target.class.as_str(), transfer::is_bool_target(&p.target))).collect();

    let an_res = src_b.conn.stream_select(&prep.select_specs, &prep.from_sql, None, &mut |raw| {
        total_joined += 1;
        let (vals, skips) = eval_row(&prep, &raw, false, Some(&mut trackers))?;
        if skips.is_empty() {
            kept_rows += 1;
            let canon: Vec<Vec<u8>> =
                vals.iter().zip(&tgt_meta).zip(&prep.plans).map(|((v, (cls, is_b)), pl)| canonical_for_plan(v, pl, cls, *is_b)).collect();
            acc.push_row(&canon);
            if same_sqlite {
                buffered_rows.push(vals);
            }
        }
        Ok(())
    });
    if let Err(e) = an_res {
        src_b.conn.end_snapshot();
        if CANCEL.load(Ordering::SeqCst) {
            rep.verdict = "DIBATALKAN".into();
            return Err(tr!("Dibatalkan oleh pengguna.", "Cancelled by the user."));
        }
        return Err(e);
    }

    let _ = finalize_trackers(&prep, trackers, &mut rep.issues, &spec.tgt_table);
    let rows_excluded = total_joined.saturating_sub(kept_rows);
    rep.rows_excluded = rows_excluded;
    if rep.rows_excluded > 0 && !spec.confirm_skip {
        src_b.conn.end_snapshot();
        rep.verdict = "GAGAL".into();
        return Err(tr!(
            "{} baris akan dilewati (tidak dimigrasikan) karena bermasalah — butuh konfirmasi eksplisit. Tidak ada data yang diubah.",
            "{} rows would be skipped (not migrated) because they fail — explicit confirmation needed. No data was changed.",
            rep.rows_excluded
        ));
    }
    check_join_fanout_x(&mut src_b.conn, spec, total_joined, &mut rep.issues)?;
    rep.rows_source = kept_rows;
    if rep.issues.iter().any(|i| i.level == "error") {
        src_b.conn.end_snapshot();
        rep.verdict = "GAGAL".into();
        return Err(tr!(
            "Validasi data menemukan error — transfer tidak dijalankan, tidak ada data yang diubah.",
            "Data validation found errors — the transfer did not run and no data was changed."
        ));
    }
    let (src_checksums, src_row_cs) = acc.finish();

    if same_sqlite {
        // Lepas snapshot baca pada file SQLite sebelum membuka BEGIN IMMEDIATE pada file yang sama.
        src_b.conn.end_snapshot();
    }

    tgt_b.conn.prepare_target()?;
    rep.target_before = tgt_b.conn.count_rows(&spec.tgt_db, &spec.tgt_table)?;
    if spec.atomic {
        tgt_b.conn.begin_write_tx()?;
    }

    let fail_tx = |tgt: &mut EngineConn, rep: &mut Report, e: String| -> Result<(), String> {
        if spec.atomic {
            tgt.rollback_write_tx();
            rep.rolled_back = true;
            Err(tr!(
                "{e}\nSeluruh perubahan di tabel tujuan sudah di-ROLLBACK.",
                "{e}\nAll changes to the target table have been ROLLED BACK."
            ))
        } else {
            Err(tr!(
                "{e}\nMode non-atomik: {} baris yang sudah ditulis TETAP tersimpan.",
                "{e}\nNon-atomic mode: the {} rows already written REMAIN saved.",
                rep.rows_written
            ))
        }
    };

    if spec.truncate_first {
        emit("kosongkan", 0, kept_rows, format!("Mengosongkan {}...", spec.tgt_table));
        if let Err(e) = tgt_b.conn.truncate_table(&spec.tgt_db, &spec.tgt_table, spec.atomic) {
            if !same_sqlite {
                src_b.conn.end_snapshot();
            }
            return fail_tx(&mut tgt_b.conn, rep, tr!("Gagal mengosongkan tabel tujuan: {e}", "Failed to empty the target table: {e}"));
        }
    }

    let tgt_col_refs: Vec<&ColInfo> = prep.plans.iter().map(|p| &p.target).collect();
    let (per_batch, byte_budget) = tgt_b.conn.max_batch_rows(spec.batch_size, tgt_col_refs.len());
    let mut buf: Vec<Vec<XVal>> = Vec::with_capacity(per_batch);
    let mut buffered_bytes = 0usize;

    emit("transfer", 0, kept_rows, tr!("Menulis data...", "Writing data..."));
    let flush = |buf: &mut Vec<Vec<XVal>>, tgt: &mut EngineConn, rep: &mut Report| -> Result<(), String> {
        let chunk = std::mem::take(buf);
        let n = chunk.len() as u64;
        let (written, skipped) =
            tgt.write_batch(&spec.tgt_db, &spec.tgt_table, &tgt_col_refs, &prep.tgt_pk, &spec.write_mode, &chunk).map_err(|e| {
                tr!(
                    "Gagal menulis batch (baris {}–{}): {e}",
                    "Failed to write batch (rows {}–{}): {e}",
                    rep.rows_read - n + 1,
                    rep.rows_read
                )
            })?;
        rep.rows_written += written;
        rep.rows_skipped += skipped;
        Ok(())
    };

    let mut stream_err: Option<String> = None;
    if same_sqlite {
        for vals in buffered_rows {
            if CANCEL.load(Ordering::SeqCst) {
                stream_err = Some(tr!("Dibatalkan oleh pengguna.", "Cancelled by the user."));
                break;
            }
            buffered_bytes += vals.iter().map(value_byte_size).sum::<usize>();
            buf.push(vals);
            rep.rows_read += 1;
            if buf.len() >= per_batch || buffered_bytes >= byte_budget {
                if let Err(e) = flush(&mut buf, &mut tgt_b.conn, rep) {
                    stream_err = Some(e);
                    break;
                }
                buffered_bytes = 0;
                emit("transfer", rep.rows_read, kept_rows, tr!("{} / {} baris", "{} / {} rows", rep.rows_read, kept_rows));
            }
        }
    } else {
        let lim = (spec.limit > 0).then_some(spec.limit);
        let sres = src_b.conn.stream_select_chunked(
            &prep.select_specs,
            &prep.from_sql,
            &prep.pk,
            prep.has_where,
            prep.has_joins,
            lim,
            &prep.plans,
            &mut |raw| {
                let (vals, skips) = eval_row(&prep, &raw, false, None)?;
                if !skips.is_empty() {
                    return Ok(());
                }
                buffered_bytes += vals.iter().map(value_byte_size).sum::<usize>();
                buf.push(vals);
                rep.rows_read += 1;
                if buf.len() >= per_batch || buffered_bytes >= byte_budget {
                    flush(&mut buf, &mut tgt_b.conn, rep)?;
                    buffered_bytes = 0;
                    emit("transfer", rep.rows_read, kept_rows, tr!("{} / {} baris", "{} / {} rows", rep.rows_read, kept_rows));
                }
                Ok(())
            },
        );
        src_b.conn.end_snapshot();
        if let Err(e) = sres {
            stream_err = Some(e);
        }
    }
    if stream_err.is_none() && !buf.is_empty() {
        if let Err(e) = flush(&mut buf, &mut tgt_b.conn, rep) {
            stream_err = Some(e);
        }
    }
    if let Some(e) = stream_err {
        if CANCEL.load(Ordering::SeqCst) {
            rep.verdict = "DIBATALKAN".into();
        }
        return fail_tx(&mut tgt_b.conn, rep, e);
    }

    drop(tgt_b._mysql_guard.take());
    drop(tgt_b._pg_guard.take());
    if CANCEL.load(Ordering::SeqCst) {
        rep.verdict = "DIBATALKAN".into();
        return fail_tx(&mut tgt_b.conn, rep, tr!("Dibatalkan oleh pengguna.", "Cancelled by the user."));
    }
    // PostgreSQL: baris disalin dengan id eksplisit, jadi sequence identity/serial harus dimajukan
    // (di dalam transaksi yang sama bila atomik) agar INSERT berikutnya di aplikasi tidak bentrok.
    sync_pg_sequences(&mut tgt_b.conn, spec, rep);
    if spec.atomic {
        tgt_b.conn.commit_write_tx()?;
    }

    emit("verifikasi", rep.rows_read, kept_rows, tr!("Verifikasi jumlah baris & checksum...", "Verifying row counts & checksums..."));
    verify_x(spec, &prep, &src_checksums, &src_row_cs, kept_rows, &mut tgt_b.conn, rep)?;
    emit("selesai", rep.rows_read, kept_rows, rep.verdict.clone());
    Ok(())
}

/// Majukan sequence identity/serial tabel tujuan PostgreSQL. Gagal = peringatan (data tetap benar), bukan error transfer.
fn sync_pg_sequences(conn: &mut EngineConn, spec: &TransferSpec, rep: &mut Report) {
    let EngineConn::Pg(p) = conn else { return };
    let mk = |level: &str, col: &str, message: String| transfer::Issue {
        level: level.into(),
        category: "sequence".into(),
        object: format!("{}.{}", spec.tgt_table, col),
        message,
        target: col.into(),
        rows: 0,
        fixes: Vec::new(),
    };
    let in_tx = p.in_tx;
    match driver::pg::sync_identity_sequences(&mut p.client, &spec.tgt_db, &spec.tgt_table, in_tx) {
        Ok(done) => {
            for (col, next) in done {
                rep.issues.push(mk("info", &col, tr!("Sequence kolom {col} dimajukan: id berikutnya {next}.", "Sequence for column {col} advanced: next id is {next}.")));
            }
        }
        Err(e) => rep.issues.push(mk(
            "warn",
            "",
            tr!(
                "Sequence identity/serial tidak bisa disesuaikan otomatis ({e}). INSERT tanpa id berikutnya bisa gagal duplicate key — \
                 jalankan setval() manual ke max(kolom)+1.",
                "The identity/serial sequence could not be adjusted automatically ({e}). INSERTs without an explicit id may fail with a duplicate key — \
                 run setval() manually to max(column)+1."
            ),
        )),
    }
}

/// Normalisasi nilai sumber untuk checksum, termasuk reverse key bagi kolom lookup tujuan.
fn canonical_for_plan(v: &XVal, pl: &XColPlan, cls: &str, is_b: bool) -> Vec<u8> {
    if pl.has_tgt_lookup {
        if v.is_null() {
            return vec![0u8];
        }
        if let XMode::Lookup { steps, .. } = &pl.mode {
            if let Some(last) = steps.last() {
                let res_is_b = transfer::is_bool_target(&pl.target);
                let canon_res = v.canonical_bytes(&last.result_class, res_is_b);
                if let Some(orig_key) = last.reverse_dict.get(&canon_res) {
                    return orig_key.clone();
                }
            }
        }
    }
    if pl.target.col_type.eq_ignore_ascii_case("uuid") {
        if let Some(u) = v.to_display().and_then(|s| canon_uuid(&s)) {
            return u.into_bytes();
        }
    }
    // `bit varying` dibaca kembali sebagai deretan 0/1; samakan bentuk nilai sumbernya.
    if is_varbit(&pl.target) {
        return v.to_pg_bit_param(&pl.target).map_or(vec![0u8], String::into_bytes);
    }
    v.canonical_bytes(cls, is_b)
}

fn verify_x(
    spec: &TransferSpec,
    prep: &XPrepared,
    src_checksums: &[String],
    src_row_cs: &str,
    src_total: u64,
    tgt: &mut EngineConn,
    rep: &mut Report,
) -> Result<(), String> {
    rep.target_after = tgt.count_rows(&spec.tgt_db, &spec.tgt_table)?;
    let started_empty = spec.truncate_first || rep.target_before == 0;

    let read_ok = rep.rows_read == src_total;
    let expected_after = if started_empty { rep.rows_written } else { rep.target_before + rep.rows_written };
    let count_ok = read_ok
        && (spec.write_mode == "UPSERT" || rep.target_after == expected_after)
        && (spec.write_mode != "INSERT" || rep.rows_written == src_total);

    if !started_empty || spec.write_mode == "UPSERT" {
        rep.verdict = if count_ok { "JUMLAH_SAJA" } else { "TIDAK_COCOK" }.into();
        rep.verdict_detail = tr!(
            "Sumber {} baris, dibaca {}, ditulis {}, dilewati {}. Tujuan {} -> {} baris. Checksum kolom tidak dibandingkan karena tabel tujuan sudah berisi data sebelumnya / mode UPSERT.",
            "Source {} rows, read {}, written {}, skipped {}. Target {} -> {} rows. Column checksums were not compared because the target table already had data / UPSERT mode.",
            src_total, rep.rows_read, rep.rows_written, rep.rows_skipped, rep.target_before, rep.target_after
        );
        return Ok(());
    }

    let tgt_eng = tgt.engine();
    let specs: Vec<SelectColSpec> = prep
        .plans
        .iter()
        .map(|pl| SelectColSpec {
            sql_expr: tgt_eng.quote_ident(&pl.target.name),
            is_bin: pl.target.class == "bin",
            is_bool: transfer::is_bool_target(&pl.target),
            is_bit: is_bit(&pl.target),
        })
        .collect();
    let from = tgt_eng.fq(&spec.tgt_db, &spec.tgt_table);
    let mut acc = ChecksumAcc::new(prep.plans.len());
    let flags: Vec<(&str, bool)> = prep.plans.iter().map(|p| (p.target.class.as_str(), transfer::is_bool_target(&p.target))).collect();

    tgt.stream_select(&specs, &from, None, &mut |row| {
        let canon: Vec<Vec<u8>> =
            row.iter().zip(&flags).zip(&prep.plans).map(|((v, (cls, is_b)), pl)| canonical_for_plan(v, pl, cls, *is_b)).collect();
        acc.push_row(&canon);
        Ok(())
    })?;

    let (tgt_checksums, tgt_row_cs) = acc.finish();
    let mut all_match = true;
    let mut only_converted = true;
    for (i, pl) in prep.plans.iter().enumerate() {
        let target_cs = tgt_checksums[i].clone();
        let matched = target_cs == src_checksums[i];
        let converted = pl.src_class != pl.target.class && pl.src_class != "null";
        if !matched {
            all_match = false;
            if !converted {
                only_converted = false;
            }
        }
        rep.columns.push(ColVerify {
            column: pl.target.name.clone(),
            source: src_checksums[i].clone(),
            target: target_cs,
            matched,
            type_converted: converted,
        });
    }
    rep.row_checksum_match = Some(tgt_row_cs == src_row_cs);

    rep.verdict = if !count_ok {
        "TIDAK_COCOK"
    } else if all_match && tgt_row_cs == src_row_cs {
        "TERVERIFIKASI"
    } else if only_converted {
        "TERVERIFIKASI_KONVERSI"
    } else {
        "TIDAK_COCOK"
    }
    .into();
    rep.verdict_detail = match rep.verdict.as_str() {
        "TERVERIFIKASI" => tr!(
            "{} baris identik: jumlah baris, checksum {} kolom, dan checksum per baris cocok 100%.",
            "{} rows identical: row count, checksums of {} columns, and per-row checksum all match 100%.",
            rep.target_after,
            prep.plans.len()
        ),
        "TERVERIFIKASI_KONVERSI" => tr!(
            "Jumlah baris cocok. Checksum berbeda hanya di kolom yang dikonversi tipe (format teks berubah, mis. '1.5' -> '1.50'). Periksa kolom bertanda konversi.",
            "Row counts match. Checksums differ only in type-converted columns (text format changed, e.g. '1.5' -> '1.50'). Check the columns marked as converted."
        ),
        _ => tr!(
            "PERHATIAN: sumber {} baris, dibaca {}, ditulis {}, tujuan {} baris. Lihat kolom yang checksum-nya tidak cocok.",
            "ATTENTION: source {} rows, read {}, written {}, target {} rows. See the columns whose checksums do not match.",
            src_total, rep.rows_read, rep.rows_written, rep.target_after
        ),
    };
    Ok(())
}

pub fn export_skipped(
    spec: &TransferSpec,
    sc: &ConnConfig,
    tc: &ConnConfig,
    path: &str,
    overwrite: bool,
) -> Result<serde_json::Value, String> {
    const MAX_ROWS: usize = 100_000;
    let path = path.trim();
    if path.is_empty() {
        return Err(tr!("Pilih lokasi file CSV.", "Choose a CSV file location."));
    }
    let mut out = PathBuf::from(path);
    if out.extension().is_none() {
        out.set_extension("csv");
    }
    if out.exists() && !overwrite {
        return Err(tr!("File {} sudah ada.", "File {} already exists.", out.display()));
    }

    let mut src_b = open_conn(sc, Some(&spec.src_db))?;
    let mut tgt_b = open_conn(tc, Some(&spec.tgt_db))?;
    let prep = prepare_x(spec, &mut src_b.conn, &mut tgt_b.conn, src_b.label, tgt_b.label)?;
    if !prep.plans.iter().any(|pl| pl.skip_bad) {
        return Err(tr!("Tidak ada kolom dengan opsi 'lewati baris bermasalah'.", "No column has the 'skip failing rows' option."));
    }

    let mut lines = vec![prep
        .pk
        .iter()
        .map(|k| transfer::csv_field(k))
        .chain(["kolom_tujuan", "alasan", "nilai_asal"].map(String::from))
        .collect::<Vec<_>>()
        .join(",")];

    src_b.conn.begin_snapshot()?;
    let mut rows_written = 0usize;
    let mut truncated = false;
    let sres = src_b.conn.stream_select(&prep.select_specs, &prep.from_sql, None, &mut |raw| {
        let (_, skips) = eval_row(&prep, &raw, true, None)?;
        for (ci, reason, disp) in skips {
            if rows_written >= MAX_ROWS {
                truncated = true;
                return Ok(());
            }
            let mut f: Vec<String> =
                prep.pk_idxs.iter().map(|&idx| transfer::csv_field(&raw.get(idx).and_then(XVal::to_display).unwrap_or_default())).collect();
            f.push(transfer::csv_field(&prep.plans[ci].target.name));
            f.push(transfer::csv_field(&reason));
            f.push(transfer::csv_field(&disp));
            lines.push(f.join(","));
            rows_written += 1;
        }
        Ok(())
    });
    src_b.conn.end_snapshot();
    sres?;

    let mut part = out.clone().into_os_string();
    part.push(".part");
    let part = PathBuf::from(part);
    {
        use std::io::Write;
        let mut o = fs::OpenOptions::new();
        o.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600);
        }
        let mut f = o.open(&part).map_err(|e| tr!("Gagal menulis {}: {e}", "Failed to write {}: {e}", part.display()))?;
        f.write_all(("\u{feff}".to_string() + &lines.join("\r\n") + "\r\n").as_bytes())
            .map_err(|e| tr!("Gagal menulis {}: {e}", "Failed to write {}: {e}", part.display()))?;
    }
    fs::rename(&part, &out).map_err(|e| tr!("Gagal menyimpan {}: {e}", "Failed to save {}: {e}", out.display()))?;
    Ok(serde_json::json!({ "path": out.to_string_lossy(), "rows": rows_written, "truncated": truncated }))
}

// --------------------------------------------------------------------------
// Pengujian unit & integrasi SQLite / Lintas-Engine
// --------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bit_values_keep_number_and_width() {
        let col = |t: &str| ColInfo {
            name: "v".into(),
            col_type: t.into(),
            data_type: "bit".into(),
            nullable: true,
            key: String::new(),
            default: None,
            extra: String::new(),
            max_len: None,
            class: db::classify(t).into(),
        };
        let v = XVal::Bits(10, 8);
        assert_eq!(v.to_pg_text_param(false).unwrap(), "10");
        assert_eq!(v.to_pg_bit_param(&col("bit(16)")).unwrap(), "0000000000001010");
        assert_eq!(v.to_pg_bit_param(&col("bit varying(8)")).unwrap(), "00001010");
        // Terlalu lebar: dikirim utuh supaya server menolak, bukan dipotong.
        assert_eq!(v.to_pg_bit_param(&col("bit(2)")).unwrap(), "1010");
        assert_eq!(v.to_pg_bytea_param().unwrap(), [10]);
        assert_eq!(XVal::Bits(256, 9).to_pg_bytea_param().unwrap(), [1, 0]);
        // Teks angka ke kolom BIT MariaDB/MySQL harus jadi angka, bukan byte karakternya.
        assert_eq!(XVal::Text("5".into()).to_mysql_value("num", false, true), MyValue::UInt(5));
        assert_eq!(XVal::Text("5".into()).to_mysql_value("num", false, false), MyValue::Bytes(b"5".to_vec()));
    }

    #[test]
    fn uuid_spellings_are_equal() {
        let want = Some("a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11".to_string());
        for s in ["A0EEBC99-9C0B-4EF8-BB6D-6BB9BD380A11", "a0eebc999c0b4ef8bb6d6bb9bd380a11", "{A0EEBC99-9C0B-4EF8-BB6D-6BB9BD380A11}"] {
            assert_eq!(canon_uuid(s), want);
        }
        assert_eq!(canon_uuid("bukan uuid"), None);
    }
    use crate::store::TEST_CONNS;
    use crate::transfer::{ConflictRule, JoinOn, LookupStep, ValueMapEntry};

    #[test]
    fn xtransfer_canonical_checksum_and_transforms() {
        // Kanonikalisasi nilai lintas-engine
        assert_eq!(XVal::Null.canonical_bytes("str", false), vec![0u8]);
        assert_eq!(XVal::Bool(true).canonical_bytes("num", true), b"1");
        assert_eq!(XVal::Int(0).canonical_bytes("num", true), b"0");
        assert_eq!(XVal::Text("true".into()).canonical_bytes("num", true), b"1");
        assert_eq!(XVal::Text("10.500".into()).canonical_bytes("num", false), b"10.5");
        assert_eq!(XVal::Text("10.00".into()).canonical_bytes("num", false), b"10");
        assert_eq!(XVal::Text("-0.00".into()).canonical_bytes("num", false), b"0");
        assert_eq!(XVal::Text("2025-01-15T10:20:30.000000+00:00".into()).canonical_bytes("date", false), b"2025-01-15 10:20:30");
        assert_eq!(XVal::Bytes(vec![0xDE, 0xAD, 0xBE, 0xEF]).canonical_bytes("bin", false), b"DEADBEEF");
        // DATE = DATETIME tengah malam, tetapi jam 00:00:00 pada kolom TIME dan jam lain tetap utuh.
        assert_eq!(XVal::Text("2024-01-01 00:00:00".into()).canonical_bytes("date", false), b"2024-01-01");
        assert_eq!(XVal::Text("2024-01-01 00:00:01".into()).canonical_bytes("date", false), b"2024-01-01 00:00:01");
        assert_eq!(XVal::Text("00:00:00".into()).canonical_bytes("date", false), b"00:00:00");

        // Seluruh 11 transformasi
        assert_eq!(apply_transforms_val(XVal::Text("  Halo  ".into()), &["trim".into()]), XVal::Text("Halo".into()));
        assert_eq!(apply_transforms_val(XVal::Text("".into()), &["null_if_empty".into()]), XVal::Null);
        assert_eq!(apply_transforms_val(XVal::Text("0000-00-00 00:00:00".into()), &["zero_date_null".into()]), XVal::Null);
        assert_eq!(apply_transforms_val(XVal::Text("Abc".into()), &["upper".into()]), XVal::Text("ABC".into()));
        assert_eq!(apply_transforms_val(XVal::Text("AbC".into()), &["lower".into()]), XVal::Text("abc".into()));
        assert_eq!(apply_transforms_val(XVal::Text("<p>Hi <b>Budi</b></p>".into()), &["strip_html".into()]), XVal::Text("Hi Budi".into()));
        assert_eq!(apply_transforms_val(XVal::Text("32.01-555!".into()), &["digits_only".into()]), XVal::Text("3201555".into()));
        assert_eq!(apply_transforms_val(XVal::Text("032025".into()), &["mmyyyy_to_yyyymm".into()]), XVal::Text("202503".into()));
        assert_eq!(apply_transforms_val(XVal::Text("202503".into()), &["yyyymm_to_mmyyyy".into()]), XVal::Text("032025".into()));
        assert_eq!(apply_transforms_val(XVal::Text("Ya".into()), &["bool_to_01".into()]), XVal::Text("1".into()));
        assert_eq!(apply_transforms_val(XVal::Text("Tidak".into()), &["bool_to_01".into()]), XVal::Text("0".into()));
        assert_eq!(apply_transforms_val(XVal::Text("ok".into()), &["truncate_len".into()]), XVal::Text("ok".into()));
    }

    /// Dua profil ke file SQLite yang sama: transfer ke tabel sumber sendiri ditolak sebelum tabel dikosongkan.
    #[test]
    fn xtransfer_sqlite_same_table_two_profiles_rejected() {
        let dir = std::env::temp_dir().join(format!("ads_xt_same_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.sqlite");
        let c = SqliteConn::open(&path).unwrap();
        c.execute_batch("CREATE TABLE t (id INTEGER PRIMARY KEY, nama TEXT, catatan TEXT); INSERT INTO t VALUES (1,'a','x'),(2,'b','y');")
            .unwrap();
        for id in ["xt_same_a", "xt_same_b"] {
            let cfg = ConnConfig {
                id: id.into(),
                name: id.into(),
                engine: "sqlite".into(),
                host: path.to_string_lossy().into_owned(),
                ..Default::default()
            };
            let mut reg = TEST_CONNS.lock().unwrap_or_else(|e| e.into_inner());
            reg.retain(|x| x.id != id);
            reg.push(cfg);
        }
        // Nama tabel SQLite tidak membedakan huruf besar/kecil.
        for tgt in ["t", "T"] {
            let spec: TransferSpec = serde_json::from_value(serde_json::json!({
                "src_conn": "xt_same_a", "src_db": "main", "src_table": "t",
                "tgt_conn": "xt_same_b", "tgt_db": "main", "tgt_table": tgt,
                "write_mode": "INSERT", "truncate_first": true, "confirm_overwrite": true,
                "mappings": [{"target": "id", "mode": "column", "sources": ["id"]}, {"target": "nama", "mode": "column", "sources": ["nama"]}],
            }))
            .unwrap();
            let r = transfer::execute(&spec, "t", &|_| {});
            let n: i64 = c.query_row("SELECT count(catatan) FROM t", [], |r| r.get(0)).unwrap();
            assert_eq!(n, 2, "data sumber harus utuh ({tgt}): {:?}", r.error);
            assert!(r.error.unwrap_or_default().contains("tidak boleh sama"));
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn xtransfer_sqlite_to_sqlite_full_features() {
        let dir = std::env::temp_dir().join(format!("ads_xt_sq_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let src_path = dir.join("src.sqlite");
        let tgt_path = dir.join("tgt.sqlite");

        {
            let c = SqliteConn::open(&src_path).unwrap();
            c.execute_batch(
                "CREATE TABLE dept (id INTEGER PRIMARY KEY, name TEXT);
                 INSERT INTO dept VALUES (10, 'Teknik'), (20, 'Keuangan');
                 CREATE TABLE legacy_emp (
                   id INTEGER PRIMARY KEY,
                   first TEXT,
                   last TEXT,
                   dept_id INTEGER,
                   agama_kd TEXT,
                   aktif TEXT,
                   tg_resign TEXT,
                   tg_pensiun TEXT,
                   notes TEXT,
                   nik TEXT
                 );
                 CREATE TABLE emp_ext (id INTEGER PRIMARY KEY, bio TEXT);
                 INSERT INTO legacy_emp VALUES
                   (1, '  Budi ', 'Santoso', 10, '1', 'Ya', '2025-01-01', '', '<b>Hello</b>', '32.01.9999'),
                   (2, 'Siti', 'Aminah', 20, '2', 'Tidak', '2025-02-01', '2025-03-01', 'Note panjang sekali', '32020001'),
                   (3, 'Bad', 'Row', 99, '1', 'Ya', NULL, NULL, 'x', '111');
                 INSERT INTO emp_ext VALUES (1, 'Ext Budi'), (2, 'Ext Siti'), (3, 'Ext Bad');",
            )
            .unwrap();
        }
        {
            let c = SqliteConn::open(&tgt_path).unwrap();
            c.execute_batch(
                "CREATE TABLE divisions (id INTEGER PRIMARY KEY, title TEXT NOT NULL UNIQUE);
                 INSERT INTO divisions VALUES (100, 'Teknik'), (200, 'Keuangan');
                 CREATE TABLE employees (
                   id INTEGER PRIMARY KEY,
                   full_name TEXT NOT NULL,
                   div_id INTEGER NOT NULL,
                   religion TEXT NOT NULL,
                   is_active INTEGER NOT NULL,
                   exit_date TEXT,
                   bio_upper TEXT,
                   nik_digits TEXT,
                   tag TEXT
                 );
                 CREATE TABLE master_src (id INTEGER PRIMARY KEY, v TEXT);
                 CREATE TABLE master_same (id INTEGER PRIMARY KEY, v TEXT);",
            )
            .unwrap();
        }
        // Tambahkan master_src di file src agar bisa uji same-file SQLite transfer
        {
            let c = SqliteConn::open(&src_path).unwrap();
            c.execute_batch("CREATE TABLE copy_dest (id INTEGER PRIMARY KEY, name TEXT);").unwrap();
        }

        let sc = ConnConfig {
            id: "xt_sq_src".into(),
            name: "SQ Src".into(),
            engine: "sqlite".into(),
            host: src_path.to_string_lossy().into_owned(),
            ..Default::default()
        };
        let tc = ConnConfig {
            id: "xt_sq_tgt".into(),
            name: "SQ Tgt".into(),
            engine: "sqlite".into(),
            host: tgt_path.to_string_lossy().into_owned(),
            ..Default::default()
        };
        {
            let mut reg = TEST_CONNS.lock().unwrap_or_else(|e| e.into_inner());
            reg.retain(|x| x.id != sc.id && x.id != tc.id);
            reg.push(sc.clone());
            reg.push(tc.clone());
        }

        // distinct_values di SQLite
        let dv = transfer::distinct_values(&sc.id, "main", "legacy_emp", "agama_kd", 10).unwrap();
        assert_eq!(dv.values.len(), 2);

        let mut spec = TransferSpec {
            src_conn: sc.id.clone(),
            src_db: "main".into(),
            src_table: "legacy_emp".into(),
            joins: vec![SourceJoin {
                kind: "LEFT".into(),
                table: "emp_ext".into(),
                alias: "j1".into(),
                on: vec![JoinOn { left: "id".into(), right: "id".into() }],
                loose: false,
            }],
            tgt_conn: tc.id.clone(),
            tgt_db: "main".into(),
            tgt_table: "employees".into(),
            where_clause: String::new(),
            write_mode: "INSERT".into(),
            truncate_first: false,
            confirm_overwrite: false,
            atomic: true,
            batch_size: 100,
            limit: 0,
            confirm_skip: false,
            mappings: vec![
                Mapping { target: "id".into(), mode: "column".into(), sources: vec!["id".into()], ..Default::default() },
                Mapping {
                    target: "full_name".into(),
                    mode: "concat".into(),
                    sources: vec!["first".into(), "last".into()],
                    separator: " ".into(),
                    transforms: vec!["trim".into()],
                    ..Default::default()
                },
                Mapping {
                    target: "div_id".into(),
                    mode: "lookup".into(),
                    sources: vec!["dept_id".into()],
                    lookup: vec![
                        LookupStep { side: "src".into(), table: "dept".into(), match_cols: vec!["id".into()], result_col: "name".into() },
                        LookupStep {
                            side: "tgt".into(),
                            table: "divisions".into(),
                            match_cols: vec!["title".into()],
                            result_col: "id".into(),
                        },
                    ],
                    skip_bad: true,
                    ..Default::default()
                },
                Mapping {
                    target: "religion".into(),
                    mode: "valuemap".into(),
                    sources: vec!["agama_kd".into()],
                    value_map: vec![
                        ValueMapEntry { from: "1".into(), to: Some("islam".into()) },
                        ValueMapEntry { from: "2".into(), to: Some("kristen".into()) },
                    ],
                    ..Default::default()
                },
                Mapping {
                    target: "is_active".into(),
                    mode: "column".into(),
                    sources: vec!["aktif".into()],
                    transforms: vec!["bool_to_01".into()],
                    ..Default::default()
                },
                Mapping {
                    target: "exit_date".into(),
                    mode: "firstfilled".into(),
                    sources: vec!["tg_resign".into(), "tg_pensiun".into()],
                    conflict_rules: vec![ConflictRule { cols: vec!["tg_resign".into(), "tg_pensiun".into()], pick: "tg_pensiun".into() }],
                    ..Default::default()
                },
                Mapping {
                    target: "bio_upper".into(),
                    mode: "column".into(),
                    sources: vec!["j1.bio".into()],
                    transforms: vec!["upper".into()],
                    ..Default::default()
                },
                Mapping {
                    target: "nik_digits".into(),
                    mode: "column".into(),
                    sources: vec!["nik".into()],
                    transforms: vec!["digits_only".into()],
                    ..Default::default()
                },
                Mapping {
                    target: "tag".into(),
                    mode: "expr".into(),
                    expr: "UPPER(s.notes)".into(),
                    transforms: vec!["strip_html".into()],
                    ..Default::default()
                },
            ],
        };

        // Preflight deep: baris 3 (dept_id=99) dilewati -> 2 baris lolos
        let pf = preflight(&spec, &sc, &tc, true).unwrap();
        assert!(pf.can_run, "{:?}", pf.issues);
        assert_eq!(pf.rows_excluded, 1);
        assert_eq!(pf.source_rows, Some(2));
        assert_eq!(pf.ff_conflicts.len(), 1);
        assert_eq!(pf.ff_conflicts[0].pick.as_deref(), Some("tg_pensiun"));

        // Ekspor daftar baris yang dilewati
        let skipped_csv = dir.join("skipped.csv");
        let sk_res = export_skipped(&spec, &sc, &tc, skipped_csv.to_str().unwrap(), true).unwrap();
        assert_eq!(sk_res["rows"], 1);
        assert!(fs::read_to_string(&skipped_csv).unwrap().contains("div_id"));

        // Tanpa confirm_skip harus gagal
        let rep_fail = transfer::execute(&spec, "transfer", &|_| {});
        assert_eq!(rep_fail.verdict, "GAGAL");

        // Dengan confirm_skip -> sukses TERVERIFIKASI
        spec.confirm_skip = true;
        let rep = transfer::execute(&spec, "transfer", &|_| {});
        assert!(rep.error.is_none(), "{:?}", rep);
        assert_eq!(rep.verdict, "TERVERIFIKASI", "{:?}", rep);
        assert_eq!(rep.rows_written, 2);
        assert_eq!(rep.rows_excluded, 1);

        // Uji UPSERT & INSERT_IGNORE
        spec.write_mode = "INSERT_IGNORE".into();
        let rep_ig = transfer::execute(&spec, "transfer", &|_| {});
        assert!(rep_ig.error.is_none());
        assert_eq!(rep_ig.rows_skipped, 2);
        assert_eq!(rep_ig.verdict, "JUMLAH_SAJA");

        spec.write_mode = "UPSERT".into();
        let rep_up = transfer::execute(&spec, "transfer", &|_| {});
        assert!(rep_up.error.is_none());
        assert_eq!(rep_up.verdict, "JUMLAH_SAJA");

        // Uji same-file SQLite -> SQLite (anti SQLITE_BUSY deadlock)
        let same_spec = TransferSpec {
            src_conn: sc.id.clone(),
            src_db: "main".into(),
            src_table: "dept".into(),
            joins: vec![],
            tgt_conn: sc.id.clone(),
            tgt_db: "main".into(),
            tgt_table: "copy_dest".into(),
            where_clause: String::new(),
            write_mode: "INSERT".into(),
            truncate_first: false,
            confirm_overwrite: false,
            atomic: true,
            batch_size: 10,
            limit: 0,
            confirm_skip: false,
            mappings: vec![
                Mapping { target: "id".into(), mode: "column".into(), sources: vec!["id".into()], ..Default::default() },
                Mapping { target: "name".into(), mode: "column".into(), sources: vec!["name".into()], ..Default::default() },
            ],
        };
        let same_rep = transfer::execute(&same_spec, "transfer", &|_| {});
        assert!(same_rep.error.is_none(), "{:?}", same_rep);
        assert_eq!(same_rep.verdict, "TERVERIFIKASI");
        assert_eq!(same_rep.rows_written, 2);

        // Uji atomic ROLLBACK bila gagal duplikat dengan INSERT
        let bad_insert = transfer::execute(&same_spec, "transfer", &|_| {});
        assert_eq!(bad_insert.verdict, "GAGAL");
        assert!(bad_insert.rolled_back);

        // Bersihkan TEST_CONNS & dir
        TEST_CONNS.lock().unwrap_or_else(|e| e.into_inner()).retain(|x| x.id != sc.id && x.id != tc.id);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn it_xtransfer_cross_engine() {
        let Ok(pg_hp) = std::env::var("ADS_PG") else {
            return;
        };
        let Ok(ma_hp) = std::env::var("ADS_MARIADB") else {
            return;
        };
        let Ok(my_hp) = std::env::var("ADS_MYSQL") else {
            return;
        };
        let pw = std::env::var("ADS_PW").unwrap_or_else(|_| "testpw".into());
        let pg_db = std::env::var("ADS_PG_DB").unwrap_or_else(|_| "appdb".into());
        let split = |s: &str, def_p: u16| -> (String, u16) {
            match s.split_once(':') {
                Some((h, p)) => (h.to_string(), p.parse().unwrap_or(def_p)),
                None => (s.to_string(), def_p),
            }
        };
        let (pgh, pgp) = split(&pg_hp, 5432);
        let (mah, map) = split(&ma_hp, 3306);
        let (myh, myp) = split(&my_hp, 3306);

        let dir = std::env::temp_dir().join(format!("ads_xt_it_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let sq_file = dir.join("local.sqlite");
        {
            let c = SqliteConn::open(&sq_file).unwrap();
            c.execute_batch(
                "CREATE TABLE sq_users (id INTEGER PRIMARY KEY, nama TEXT NOT NULL, saldo REAL, tgl TEXT);
                 CREATE TABLE sq_from_pg (id INTEGER PRIMARY KEY, label TEXT NOT NULL, flag INTEGER NOT NULL);",
            )
            .unwrap();
        }

        let ma_cfg = ConnConfig {
            id: "it_xt_ma".into(),
            name: "IT MariaDB".into(),
            engine: "mariadb".into(),
            host: mah,
            port: map,
            user: "root".into(),
            pass: pw.clone(),
            tls_mode: "off".into(),
            ..Default::default()
        };
        let my_cfg = ConnConfig {
            id: "it_xt_my".into(),
            name: "IT MySQL".into(),
            engine: "mysql".into(),
            host: myh,
            port: myp,
            user: "root".into(),
            pass: pw.clone(),
            tls_mode: "off".into(),
            ..Default::default()
        };
        let pg_cfg = ConnConfig {
            id: "it_xt_pg".into(),
            name: "IT PG".into(),
            engine: "postgres".into(),
            host: pgh,
            port: pgp,
            user: "postgres".into(),
            pass: pw,
            default_db: pg_db,
            tls_mode: "off".into(),
            ..Default::default()
        };
        let sq_cfg = ConnConfig {
            id: "it_xt_sq".into(),
            name: "IT SQLite".into(),
            engine: "sqlite".into(),
            host: sq_file.to_string_lossy().into_owned(),
            ..Default::default()
        };

        {
            let mut reg = TEST_CONNS.lock().unwrap_or_else(|e| e.into_inner());
            reg.retain(|x| !["it_xt_ma", "it_xt_my", "it_xt_pg", "it_xt_sq"].contains(&x.id.as_str()));
            reg.extend([ma_cfg.clone(), my_cfg.clone(), pg_cfg.clone(), sq_cfg.clone()]);
        }

        // Siapkan skema & data uji di MariaDB 11, PostgreSQL 16, dan MySQL 8
        let mut ma = db::connect(&ma_cfg, None).unwrap();
        ma.query_drop("SET SESSION sql_mode = ''").unwrap();
        ma.query_drop("CREATE DATABASE IF NOT EXISTS xt_ma").unwrap();
        ma.query_drop("USE xt_ma").unwrap();
        ma.query_drop("DROP TABLE IF EXISTS ma_emp, ma_dept").unwrap();
        ma.query_drop("CREATE TABLE ma_dept (id INT PRIMARY KEY, kode VARCHAR(10))").unwrap();
        ma.query_drop("INSERT INTO ma_dept VALUES (1, 'ENG'), (2, 'FIN')").unwrap();
        ma.query_drop(
            "CREATE TABLE ma_emp (id INT PRIMARY KEY, first_name VARCHAR(40), last_name VARCHAR(40), dept_id INT, active_txt VARCHAR(10), joined DATE, created_at DATETIME, salary DECIMAL(12,2), pic LONGBLOB)",
        )
        .unwrap();
        ma.query_drop("INSERT INTO ma_emp VALUES (1, 'Budi', 'Utomo', 1, 'Ya', '2024-05-01', '2025-01-15 10:20:30', 1250.50, X'CAFEBABE'), (2, 'Siti', 'Nur', 2, 'Tidak', '0000-00-00', '2025-02-20 08:00:00', 3000.00, X'DEADBEEF')")
            .unwrap();

        let mut pg = driver::pg::connect(&pg_cfg).unwrap();
        pg.batch_execute(
            "DROP TABLE IF EXISTS public.pg_emp, public.pg_depts, public.pg_pipe_child, public.pg_pipe_master, public.pg_bad_src;
             CREATE TABLE public.pg_depts (id INT PRIMARY KEY, code VARCHAR(20) NOT NULL UNIQUE);
             CREATE TABLE public.pg_emp (id INT PRIMARY KEY, full_name VARCHAR(80) NOT NULL, dept_id INT NOT NULL, is_active BOOLEAN NOT NULL, joined DATE, created_ts TIMESTAMPTZ NOT NULL, saldo NUMERIC(12,2) NOT NULL, pic BYTEA);
             CREATE TABLE public.pg_bad_src (id INT PRIMARY KEY, label TEXT, flag BOOLEAN NOT NULL);
             INSERT INTO public.pg_bad_src VALUES (1, 'Valid A', true), (2, NULL, false);
             CREATE TABLE public.pg_pipe_master (id INT PRIMARY KEY, code VARCHAR(20) NOT NULL UNIQUE);
             CREATE TABLE public.pg_pipe_child (id INT PRIMARY KEY, master_id INT NOT NULL REFERENCES public.pg_pipe_master(id), note TEXT);",
        )
        .unwrap();
        pg.batch_execute("INSERT INTO public.pg_depts VALUES (101, 'ENG'), (102, 'FIN')").unwrap();

        let mut my = db::connect(&my_cfg, None).unwrap();
        my.query_drop("CREATE DATABASE IF NOT EXISTS xt_my").unwrap();
        my.query_drop("USE xt_my").unwrap();
        my.query_drop("DROP TABLE IF EXISTS my_from_pg").unwrap();
        my.query_drop(
            "CREATE TABLE my_from_pg (id INT PRIMARY KEY, full_name VARCHAR(80) NOT NULL, is_active TINYINT(1) NOT NULL, joined DATE, created_at DATETIME NOT NULL, salary DECIMAL(12,2) NOT NULL, pic LONGBLOB)",
        )
        .unwrap();

        // 1. MariaDB 11 -> PostgreSQL 16
        let ma_to_pg = TransferSpec {
            src_conn: ma_cfg.id.clone(),
            src_db: "xt_ma".into(),
            src_table: "ma_emp".into(),
            joins: vec![SourceJoin {
                kind: "LEFT".into(),
                table: "ma_dept".into(),
                alias: "d".into(),
                on: vec![JoinOn { left: "dept_id".into(), right: "id".into() }],
                loose: false,
            }],
            tgt_conn: pg_cfg.id.clone(),
            tgt_db: "public".into(),
            tgt_table: "pg_emp".into(),
            where_clause: String::new(),
            write_mode: "INSERT".into(),
            truncate_first: false,
            confirm_overwrite: false,
            atomic: true,
            batch_size: 100,
            limit: 0,
            confirm_skip: false,
            mappings: vec![
                Mapping { target: "id".into(), mode: "column".into(), sources: vec!["id".into()], ..Default::default() },
                Mapping {
                    target: "full_name".into(),
                    mode: "concat".into(),
                    sources: vec!["first_name".into(), "last_name".into()],
                    separator: " ".into(),
                    ..Default::default()
                },
                Mapping {
                    target: "dept_id".into(),
                    mode: "lookup".into(),
                    sources: vec!["d.kode".into()],
                    lookup: vec![LookupStep {
                        side: "tgt".into(),
                        table: "pg_depts".into(),
                        match_cols: vec!["code".into()],
                        result_col: "id".into(),
                    }],
                    ..Default::default()
                },
                Mapping {
                    target: "is_active".into(),
                    mode: "column".into(),
                    sources: vec!["active_txt".into()],
                    transforms: vec!["bool_to_01".into()],
                    ..Default::default()
                },
                Mapping {
                    target: "joined".into(),
                    mode: "column".into(),
                    sources: vec!["joined".into()],
                    transforms: vec!["zero_date_null".into()],
                    ..Default::default()
                },
                Mapping { target: "created_ts".into(), mode: "column".into(), sources: vec!["created_at".into()], ..Default::default() },
                Mapping { target: "saldo".into(), mode: "column".into(), sources: vec!["salary".into()], ..Default::default() },
                Mapping { target: "pic".into(), mode: "column".into(), sources: vec!["pic".into()], ..Default::default() },
            ],
        };
        let pf1 = transfer::preflight(&ma_to_pg, true).unwrap();
        assert!(pf1.can_run, "{:?}", pf1.issues);
        let r1 = transfer::execute(&ma_to_pg, "transfer", &|_| {});
        assert_eq!(r1.verdict, "TERVERIFIKASI", "{:?}", r1);

        // Uji UPSERT & INSERT_IGNORE + distinct_values pada PostgreSQL
        let mut ma_to_pg_ig = ma_to_pg.clone();
        ma_to_pg_ig.write_mode = "INSERT_IGNORE".into();
        let r1_ig = transfer::execute(&ma_to_pg_ig, "transfer", &|_| {});
        assert_eq!(r1_ig.rows_skipped, 2);
        let mut ma_to_pg_up = ma_to_pg.clone();
        ma_to_pg_up.write_mode = "UPSERT".into();
        let r1_up = transfer::execute(&ma_to_pg_up, "transfer", &|_| {});
        assert!(r1_up.error.is_none(), "{:?}", r1_up);
        assert_eq!(r1_up.verdict, "JUMLAH_SAJA");
        let dv_pg = transfer::distinct_values(&pg_cfg.id, "public", "pg_emp", "full_name", 10).unwrap();
        assert_eq!(dv_pg.values.len(), 2);

        // 2. PostgreSQL 16 -> MySQL 8.0 (boolean, numeric(12,2), timestamptz, bytea)
        let pg_to_my = TransferSpec {
            src_conn: pg_cfg.id.clone(),
            src_db: "public".into(),
            src_table: "pg_emp".into(),
            joins: vec![],
            tgt_conn: my_cfg.id.clone(),
            tgt_db: "xt_my".into(),
            tgt_table: "my_from_pg".into(),
            where_clause: String::new(),
            write_mode: "INSERT".into(),
            truncate_first: false,
            confirm_overwrite: false,
            atomic: true,
            batch_size: 100,
            limit: 0,
            confirm_skip: false,
            mappings: vec![
                Mapping { target: "id".into(), mode: "column".into(), sources: vec!["id".into()], ..Default::default() },
                Mapping { target: "full_name".into(), mode: "column".into(), sources: vec!["full_name".into()], ..Default::default() },
                Mapping { target: "is_active".into(), mode: "column".into(), sources: vec!["is_active".into()], ..Default::default() },
                Mapping { target: "joined".into(), mode: "column".into(), sources: vec!["joined".into()], ..Default::default() },
                Mapping { target: "created_at".into(), mode: "column".into(), sources: vec!["created_ts".into()], ..Default::default() },
                Mapping { target: "salary".into(), mode: "column".into(), sources: vec!["saldo".into()], ..Default::default() },
                Mapping { target: "pic".into(), mode: "column".into(), sources: vec!["pic".into()], ..Default::default() },
            ],
        };
        let r2 = transfer::execute(&pg_to_my, "transfer", &|_| {});
        assert_eq!(r2.verdict, "TERVERIFIKASI", "{:?}", r2);

        // 3. PostgreSQL 16 -> SQLite (dengan skip_bad + export_skipped CSV)
        let pg_to_sq = TransferSpec {
            src_conn: pg_cfg.id.clone(),
            src_db: "public".into(),
            src_table: "pg_bad_src".into(),
            joins: vec![],
            tgt_conn: sq_cfg.id.clone(),
            tgt_db: "main".into(),
            tgt_table: "sq_from_pg".into(),
            where_clause: String::new(),
            write_mode: "INSERT".into(),
            truncate_first: false,
            confirm_overwrite: false,
            atomic: true,
            batch_size: 100,
            limit: 0,
            confirm_skip: true,
            mappings: vec![
                Mapping { target: "id".into(), mode: "column".into(), sources: vec!["id".into()], ..Default::default() },
                Mapping {
                    target: "label".into(),
                    mode: "column".into(),
                    sources: vec!["label".into()],
                    skip_bad: true,
                    ..Default::default()
                },
                Mapping { target: "flag".into(), mode: "column".into(), sources: vec!["flag".into()], ..Default::default() },
            ],
        };
        let skip_csv = dir.join("pg_to_sq_skipped.csv");
        let sk_pg = export_skipped(&pg_to_sq, &pg_cfg, &sq_cfg, skip_csv.to_str().unwrap(), true).unwrap();
        assert_eq!(sk_pg["rows"], 1);
        assert!(fs::read_to_string(&skip_csv).unwrap().contains("label"));
        let r3 = transfer::execute(&pg_to_sq, "transfer", &|_| {});
        assert_eq!(r3.verdict, "TERVERIFIKASI", "{:?}", r3);
        assert_eq!(r3.rows_excluded, 1);
        assert_eq!(r3.rows_written, 1);

        // 4. SQLite -> MariaDB 11
        ma.query_drop("DROP TABLE IF EXISTS xt_ma.ma_from_sq").unwrap();
        ma.query_drop("CREATE TABLE xt_ma.ma_from_sq (id INT PRIMARY KEY, label VARCHAR(80) NOT NULL, flag TINYINT(1) NOT NULL)").unwrap();
        let sq_to_ma = TransferSpec {
            src_conn: sq_cfg.id.clone(),
            src_db: "main".into(),
            src_table: "sq_from_pg".into(),
            joins: vec![],
            tgt_conn: ma_cfg.id.clone(),
            tgt_db: "xt_ma".into(),
            tgt_table: "ma_from_sq".into(),
            where_clause: String::new(),
            write_mode: "INSERT".into(),
            truncate_first: false,
            confirm_overwrite: false,
            atomic: true,
            batch_size: 100,
            limit: 0,
            confirm_skip: false,
            mappings: vec![
                Mapping { target: "id".into(), mode: "column".into(), sources: vec!["id".into()], ..Default::default() },
                Mapping { target: "label".into(), mode: "column".into(), sources: vec!["label".into()], ..Default::default() },
                Mapping { target: "flag".into(), mode: "column".into(), sources: vec!["flag".into()], ..Default::default() },
            ],
        };
        let r4 = transfer::execute(&sq_to_ma, "transfer", &|_| {});
        assert_eq!(r4.verdict, "TERVERIFIKASI", "{:?}", r4);

        // 5. Batch Pipeline lintas-engine 2 langkah (MariaDB -> PostgreSQL master lalu child dengan lookup)
        let m1 = transfer::saved_save(transfer::SavedMapping {
            name: "IT_PIPE_MASTER".into(),
            src_conn: ma_cfg.id.clone(),
            src_db: "xt_ma".into(),
            src_table: "ma_dept".into(),
            tgt_conn: pg_cfg.id.clone(),
            tgt_db: "public".into(),
            tgt_table: "pg_pipe_master".into(),
            write_mode: "INSERT".into(),
            mappings: vec![
                Mapping { target: "id".into(), mode: "column".into(), sources: vec!["id".into()], ..Default::default() },
                Mapping { target: "code".into(), mode: "column".into(), sources: vec!["kode".into()], ..Default::default() },
            ],
            ..Default::default()
        })
        .unwrap();
        let m2 = transfer::saved_save(transfer::SavedMapping {
            name: "IT_PIPE_CHILD".into(),
            src_conn: ma_cfg.id.clone(),
            src_db: "xt_ma".into(),
            src_table: "ma_emp".into(),
            joins: vec![SourceJoin {
                kind: "LEFT".into(),
                table: "ma_dept".into(),
                alias: "d".into(),
                on: vec![JoinOn { left: "dept_id".into(), right: "id".into() }],
                loose: false,
            }],
            tgt_conn: pg_cfg.id.clone(),
            tgt_db: "public".into(),
            tgt_table: "pg_pipe_child".into(),
            write_mode: "INSERT".into(),
            mappings: vec![
                Mapping { target: "id".into(), mode: "column".into(), sources: vec!["id".into()], ..Default::default() },
                Mapping {
                    target: "master_id".into(),
                    mode: "lookup".into(),
                    sources: vec!["d.kode".into()],
                    lookup: vec![LookupStep {
                        side: "tgt".into(),
                        table: "pg_pipe_master".into(),
                        match_cols: vec!["code".into()],
                        result_col: "id".into(),
                    }],
                    ..Default::default()
                },
                Mapping { target: "note".into(), mode: "column".into(), sources: vec!["first_name".into()], ..Default::default() },
            ],
            ..Default::default()
        })
        .unwrap();
        let pipe_rep = crate::pipeline::run(
            &crate::pipeline::PipelineRunSpec {
                id: String::new(),
                name: "IT_CROSS_PIPE".into(),
                stop_on_error: true,
                steps: vec![
                    crate::pipeline::PipelineStep { mapping_id: m1.id.clone(), enabled: true },
                    crate::pipeline::PipelineStep { mapping_id: m2.id.clone(), enabled: true },
                ],
                confirm_overwrite: false,
                confirm_skip: false,
            },
            "pipeline",
            &|_| {},
        )
        .unwrap();
        assert!(pipe_rep.ok, "{:?}", pipe_rep);
        assert_eq!(pipe_rep.succeeded, 2);

        let _ = transfer::saved_delete(&m1.id);
        let _ = transfer::saved_delete(&m2.id);
        TEST_CONNS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|x| !["it_xt_ma", "it_xt_my", "it_xt_pg", "it_xt_sq"].contains(&x.id.as_str()));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn it_six_way_migration_matrix() {
        let Ok(pg_hp) = std::env::var("ADS_PG") else { return };
        let Ok(ma_hp) = std::env::var("ADS_MARIADB") else { return };
        let Ok(my_hp) = std::env::var("ADS_MYSQL") else { return };
        let pw = std::env::var("ADS_PW").unwrap_or_else(|_| "testpw".into());
        let pg_db = std::env::var("ADS_PG_DB").unwrap_or_else(|_| "appdb".into());
        let split = |s: &str, def_p: u16| -> (String, u16) {
            match s.split_once(':') {
                Some((h, p)) => (h.to_string(), p.parse().unwrap_or(def_p)),
                None => (s.to_string(), def_p),
            }
        };
        let (pgh, pgp) = split(&pg_hp, 5432);
        let (mah, map) = split(&ma_hp, 3306);
        let (myh, myp) = split(&my_hp, 3306);

        let ma_cfg = ConnConfig {
            id: "it_6w_ma".into(),
            name: "Sim MariaDB 11".into(),
            engine: "mariadb".into(),
            host: mah,
            port: map,
            user: "root".into(),
            pass: pw.clone(),
            tls_mode: "off".into(),
            ..Default::default()
        };
        let my_cfg = ConnConfig {
            id: "it_6w_my".into(),
            name: "Sim MySQL 8.4".into(),
            engine: "mysql".into(),
            host: myh,
            port: myp,
            user: "root".into(),
            pass: pw.clone(),
            tls_mode: "off".into(),
            ..Default::default()
        };
        let pg_cfg = ConnConfig {
            id: "it_6w_pg".into(),
            name: "Sim PostgreSQL 17".into(),
            engine: "postgres".into(),
            host: pgh,
            port: pgp,
            user: "postgres".into(),
            pass: pw,
            default_db: pg_db,
            tls_mode: "off".into(),
            ..Default::default()
        };
        {
            let mut reg = TEST_CONNS.lock().unwrap_or_else(|e| e.into_inner());
            reg.retain(|x| !["it_6w_ma", "it_6w_my", "it_6w_pg"].contains(&x.id.as_str()));
            reg.extend([ma_cfg.clone(), my_cfg.clone(), pg_cfg.clone()]);
        }

        // Dataset awal di MariaDB 11 (UTF-8 emoji, JSON text, DECIMAL, TINYINT(1), zero-date, LONGBLOB, FK)
        let mut ma = db::connect(&ma_cfg, None).unwrap();
        ma.query_drop("SET SESSION sql_mode = ''").unwrap();
        ma.query_drop("DROP DATABASE IF EXISTS sim_ma").unwrap();
        ma.query_drop("DROP DATABASE IF EXISTS sim_ma_back").unwrap();
        ma.query_drop("CREATE DATABASE sim_ma CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci").unwrap();
        ma.query_drop("USE sim_ma").unwrap();
        ma.query_drop("CREATE TABLE sim_depts (id INT PRIMARY KEY, code VARCHAR(16) NOT NULL, title VARCHAR(64) NOT NULL) ENGINE=InnoDB")
            .unwrap();
        ma.query_drop("INSERT INTO sim_depts VALUES (1, 'ENG', 'Engineering'), (2, 'FIN', 'Finance & Ops')").unwrap();
        ma.query_drop(
            "CREATE TABLE sim_items (
                id INT PRIMARY KEY,
                dept_id INT NOT NULL,
                name VARCHAR(80) NOT NULL,
                meta_json TEXT NULL,
                amount DECIMAL(12,2) NOT NULL,
                active TINYINT(1) NOT NULL,
                joined DATE NULL,
                created_at DATETIME NOT NULL,
                payload LONGBLOB NULL,
                KEY idx_dept (dept_id),
                CONSTRAINT fk_sim_items_dept FOREIGN KEY (dept_id) REFERENCES sim_depts(id)
            ) ENGINE=InnoDB",
        )
        .unwrap();
        ma.query_drop(
            "INSERT INTO sim_items VALUES
             (1, 1, 'Café ☕ Node-1', '{\"ok\":true,\"tags\":[\"a\",\"b\"]}', 1250.50, 1, '2025-01-10', '2025-01-15 10:20:30', X'CAFEBABE'),
             (2, 2, 'Row Zero Date & NULL', NULL, 0.00, 0, '0000-00-00', '2025-02-20 08:00:00', NULL)",
        )
        .unwrap();
        ma.query_drop("CREATE DATABASE sim_ma_back CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci").unwrap();
        ma.query_drop("CREATE TABLE sim_ma_back.sim_from_pg (id INT PRIMARY KEY, dept_id INT NOT NULL, name VARCHAR(80) NOT NULL, meta_json TEXT NULL, amount DECIMAL(12,2) NOT NULL, active TINYINT(1) NOT NULL, joined DATE NULL, created_at DATETIME NOT NULL, payload LONGBLOB NULL)").unwrap();
        ma.query_drop("CREATE TABLE sim_ma_back.sim_items_tr (id INT PRIMARY KEY, dept_id INT NOT NULL, name VARCHAR(80) NOT NULL, meta_json TEXT NULL, amount DECIMAL(12,2) NOT NULL, active TINYINT(1) NOT NULL, joined DATE NULL, created_at DATETIME NOT NULL, payload LONGBLOB NULL)").unwrap();

        let mut my = db::connect(&my_cfg, None).unwrap();
        my.query_drop("DROP DATABASE IF EXISTS sim_my").unwrap();
        my.query_drop("CREATE DATABASE sim_my CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci").unwrap();
        my.query_drop("CREATE TABLE sim_my.sim_items_tr (id INT PRIMARY KEY, dept_id INT NOT NULL, name VARCHAR(80) NOT NULL, meta_json TEXT NULL, amount DECIMAL(12,2) NOT NULL, active TINYINT(1) NOT NULL, joined DATE NULL, created_at DATETIME NOT NULL, payload LONGBLOB NULL)").unwrap();
        my.query_drop("CREATE TABLE sim_my.sim_from_pg (id INT PRIMARY KEY, dept_id INT NOT NULL, name VARCHAR(80) NOT NULL, meta_json TEXT NULL, amount DECIMAL(12,2) NOT NULL, active TINYINT(1) NOT NULL, joined DATE NULL, created_at DATETIME NOT NULL, payload LONGBLOB NULL)").unwrap();

        let mut pg = driver::pg::connect(&pg_cfg).unwrap();
        pg.batch_execute(
            "DROP TABLE IF EXISTS public.sim_pg_from_ma, public.sim_pg_from_my;
             CREATE TABLE public.sim_pg_from_ma (id INT PRIMARY KEY, dept_id INT NOT NULL, name VARCHAR(80) NOT NULL, meta_json TEXT NULL, amount NUMERIC(12,2) NOT NULL, active BOOLEAN NOT NULL, joined DATE NULL, created_at TIMESTAMPTZ NOT NULL, payload BYTEA NULL);
             CREATE TABLE public.sim_pg_from_my (id INT PRIMARY KEY, dept_id INT NOT NULL, name VARCHAR(80) NOT NULL, meta_json TEXT NULL, amount NUMERIC(12,2) NOT NULL, active BOOLEAN NOT NULL, joined DATE NULL, created_at TIMESTAMPTZ NOT NULL, payload BYTEA NULL);",
        )
        .unwrap();

        let col_maps = |fix_zero: bool| -> Vec<Mapping> {
            ["id", "dept_id", "name", "meta_json", "amount", "active", "joined", "created_at", "payload"]
                .iter()
                .map(|c| Mapping {
                    target: (*c).into(),
                    mode: "column".into(),
                    sources: vec![(*c).into()],
                    transforms: if fix_zero && *c == "joined" { vec!["zero_date_null".into()] } else { vec![] },
                    ..Default::default()
                })
                .collect()
        };
        let mk_spec = |src_conn: &str,
                       src_db: &str,
                       src_table: &str,
                       tgt_conn: &str,
                       tgt_db: &str,
                       tgt_table: &str,
                       fix_zero: bool|
         -> TransferSpec {
            TransferSpec {
                src_conn: src_conn.into(),
                src_db: src_db.into(),
                src_table: src_table.into(),
                joins: vec![],
                tgt_conn: tgt_conn.into(),
                tgt_db: tgt_db.into(),
                tgt_table: tgt_table.into(),
                where_clause: String::new(),
                write_mode: "INSERT".into(),
                truncate_first: false,
                confirm_overwrite: false,
                atomic: true,
                batch_size: 100,
                limit: 0,
                confirm_skip: false,
                mappings: col_maps(fix_zero),
            }
        };

        let mut summary: Vec<(&str, String)> = Vec::new();

        // 1. MariaDB 11 -> PostgreSQL 17 (Transfer + Preflight + UPSERT/INSERT_IGNORE)
        let s1 = mk_spec(&ma_cfg.id, "sim_ma", "sim_items", &pg_cfg.id, "public", "sim_pg_from_ma", true);
        let pf1 = transfer::preflight(&s1, true).unwrap();
        assert!(pf1.can_run, "MA->PG preflight failed: {:?}", pf1.issues);
        let r1 = transfer::execute(&s1, "transfer", &|_| {});
        assert_eq!(r1.verdict, "TERVERIFIKASI", "MA->PG failed: {r1:?}");
        assert_eq!(r1.rows_written, 2);
        let mut s1_ig = s1.clone();
        s1_ig.write_mode = "INSERT_IGNORE".into();
        let r1_ig = transfer::execute(&s1_ig, "transfer", &|_| {});
        assert_eq!(r1_ig.rows_skipped, 2);
        let mut s1_up = s1.clone();
        s1_up.write_mode = "UPSERT".into();
        let r1_up = transfer::execute(&s1_up, "transfer", &|_| {});
        assert!(r1_up.error.is_none(), "MA->PG UPSERT failed: {r1_up:?}");
        summary.push((
            "1. MariaDB 11 -> PostgreSQL 17 (Transfer + UPSERT/IGNORE)",
            format!("OK · {} baris · {}", r1.rows_written, r1.verdict),
        ));

        // 2. PostgreSQL 17 -> MariaDB 11 (Transfer)
        let s2 = mk_spec(&pg_cfg.id, "public", "sim_pg_from_ma", &ma_cfg.id, "sim_ma_back", "sim_from_pg", false);
        let pf2 = transfer::preflight(&s2, true).unwrap();
        assert!(pf2.can_run, "PG->MA preflight failed: {:?}", pf2.issues);
        let r2 = transfer::execute(&s2, "transfer", &|_| {});
        assert_eq!(r2.verdict, "TERVERIFIKASI", "PG->MA failed: {r2:?}");
        assert_eq!(r2.rows_written, 2);
        summary.push(("2. PostgreSQL 17 -> MariaDB 11 (Transfer)", format!("OK · {} baris · {}", r2.rows_written, r2.verdict)));

        // 3. MariaDB 11 -> MySQL 8.4 (Audit + Clone + Schema Diff + Transfer)
        let audit_ma_my = crate::audit::run(&ma_cfg.id, &["sim_ma".into()], Some(&my_cfg.id)).unwrap();
        assert_eq!(audit_ma_my.databases.len(), 1);
        let clone_ma_my = crate::clone::run(
            &crate::clone::CloneSpec {
                copy_owner: false,
                copy_large_objects: false,
                src_conn: ma_cfg.id.clone(),
                src_db: "sim_ma".into(),
                tgt_conn: my_cfg.id.clone(),
                tgt_db: "sim_my".into(),
                tables: vec!["sim_depts".into(), "sim_items".into()],
                convert_innodb: true,
                fix_zero_dates: true,
                row_format_dynamic: true,
                to_utf8mb4: true,
                existing: "drop".into(),
                confirm_drop: true,
                copy_objects: false,
            },
            "clone",
            &|_| {},
        );
        assert!(clone_ma_my.ok, "MA->MY clone failed: {clone_ma_my:?}");
        assert_eq!(clone_ma_my.foreign_keys.len(), 1);
        assert_eq!(clone_ma_my.foreign_keys[0].status, "ok");
        let diff_ma_my = crate::diff::compare(
            &crate::diff::DiffReq {
                src_conn: ma_cfg.id.clone(),
                src_db: "sim_ma".into(),
                tgt_conn: my_cfg.id.clone(),
                tgt_db: "sim_my".into(),
                ignore_collation: true,
                ignore_engine: true,
                ..Default::default()
            },
            &|_| {},
        )
        .unwrap();
        let s3 = mk_spec(&ma_cfg.id, "sim_ma", "sim_items", &my_cfg.id, "sim_my", "sim_items_tr", true);
        let r3 = transfer::execute(&s3, "transfer", &|_| {});
        assert_eq!(r3.verdict, "TERVERIFIKASI", "MA->MY transfer failed: {r3:?}");
        summary.push((
            "3. MariaDB 11 -> MySQL 8.4 (Audit + Clone+FK + Diff + Transfer)",
            format!(
                "OK · clone={} · fk={} · diff={} · tr={}",
                clone_ma_my.tables.len(),
                clone_ma_my.foreign_keys[0].status,
                diff_ma_my.tables.len(),
                r3.verdict
            ),
        ));

        // 4. MySQL 8.4 -> MariaDB 11 (Clone + Transfer)
        let clone_my_ma = crate::clone::run(
            &crate::clone::CloneSpec {
                copy_owner: false,
                copy_large_objects: false,
                src_conn: my_cfg.id.clone(),
                src_db: "sim_my".into(),
                tgt_conn: ma_cfg.id.clone(),
                tgt_db: "sim_ma_back".into(),
                tables: vec!["sim_depts".into(), "sim_items".into()],
                convert_innodb: true,
                fix_zero_dates: true,
                row_format_dynamic: true,
                to_utf8mb4: true,
                existing: "drop".into(),
                confirm_drop: true,
                copy_objects: false,
            },
            "clone",
            &|_| {},
        );
        assert!(clone_my_ma.ok, "MY->MA clone failed: {clone_my_ma:?}");
        assert_eq!(clone_my_ma.foreign_keys.len(), 1);
        assert_eq!(clone_my_ma.foreign_keys[0].status, "ok");
        let s4 = mk_spec(&my_cfg.id, "sim_my", "sim_items", &ma_cfg.id, "sim_ma_back", "sim_items_tr", false);
        let r4 = transfer::execute(&s4, "transfer", &|_| {});
        assert_eq!(r4.verdict, "TERVERIFIKASI", "MY->MA transfer failed: {r4:?}");
        summary.push((
            "4. MySQL 8.4 -> MariaDB 11 (Clone+FK + Transfer)",
            format!("OK · clone={} · fk={} · tr={}", clone_my_ma.tables.len(), clone_my_ma.foreign_keys[0].status, r4.verdict),
        ));

        // 5. MySQL 8.4 -> PostgreSQL 17 (Transfer)
        let s5 = mk_spec(&my_cfg.id, "sim_my", "sim_items", &pg_cfg.id, "public", "sim_pg_from_my", false);
        let pf5 = transfer::preflight(&s5, true).unwrap();
        assert!(pf5.can_run, "MY->PG preflight failed: {:?}", pf5.issues);
        let r5 = transfer::execute(&s5, "transfer", &|_| {});
        assert_eq!(r5.verdict, "TERVERIFIKASI", "MY->PG failed: {r5:?}");
        assert_eq!(r5.rows_written, 2);
        summary.push(("5. MySQL 8.4 -> PostgreSQL 17 (Transfer)", format!("OK · {} baris · {}", r5.rows_written, r5.verdict)));

        // 6. PostgreSQL 17 -> MySQL 8.4 (Transfer)
        let s6 = mk_spec(&pg_cfg.id, "public", "sim_pg_from_my", &my_cfg.id, "sim_my", "sim_from_pg", false);
        let pf6 = transfer::preflight(&s6, true).unwrap();
        assert!(pf6.can_run, "PG->MY preflight failed: {:?}", pf6.issues);
        let r6 = transfer::execute(&s6, "transfer", &|_| {});
        assert_eq!(r6.verdict, "TERVERIFIKASI", "PG->MY failed: {r6:?}");
        assert_eq!(r6.rows_written, 2);
        summary.push(("6. PostgreSQL 17 -> MySQL 8.4 (Transfer)", format!("OK · {} baris · {}", r6.rows_written, r6.verdict)));

        println!("\n=== SIMULASI MIGRASI 6 ARAH (MariaDB 11 <-> PostgreSQL 17 <-> MySQL 8.4) ===");
        for (dir, status) in &summary {
            println!("  {dir}: {status}");
        }

        // Bersihkan objek uji
        let _ = ma.query_drop("SET SESSION foreign_key_checks = 0");
        let _ = ma.query_drop("DROP DATABASE IF EXISTS sim_ma");
        let _ = ma.query_drop("DROP DATABASE IF EXISTS sim_ma_back");
        let _ = my.query_drop("SET SESSION foreign_key_checks = 0");
        let _ = my.query_drop("DROP DATABASE IF EXISTS sim_my");
        let _ = pg.batch_execute("DROP TABLE IF EXISTS public.sim_pg_from_ma, public.sim_pg_from_my;");
        TEST_CONNS.lock().unwrap_or_else(|e| e.into_inner()).retain(|x| !["it_6w_ma", "it_6w_my", "it_6w_pg"].contains(&x.id.as_str()));
    }

    #[test]
    fn it_benchmark_6way_matrix() {
        use std::time::Instant;
        if std::env::var("ADS_BENCH").ok().as_deref() != Some("1") {
            return;
        }
        let Ok(pg_hp) = std::env::var("ADS_PG") else { return };
        let Ok(ma_hp) = std::env::var("ADS_MARIADB") else { return };
        let Ok(my_hp) = std::env::var("ADS_MYSQL") else { return };
        let pw = std::env::var("ADS_PW").unwrap_or_else(|_| "testpw".into());
        let pg_db = std::env::var("ADS_PG_DB").unwrap_or_else(|_| "appdb".into());
        let rows: u64 = std::env::var("ADS_BENCH_ROWS").ok().and_then(|s| s.parse().ok()).unwrap_or(10_000).clamp(100, 100_000);
        let bench_batch: usize = std::env::var("ADS_BENCH_BATCH").ok().and_then(|s| s.parse().ok()).unwrap_or(500).clamp(1, 5000);
        let skip_clone = std::env::var("ADS_BENCH_SKIP_CLONE").ok().as_deref() == Some("1");
        let split = |s: &str, def_p: u16| -> (String, u16) {
            match s.split_once(':') {
                Some((h, p)) => (h.to_string(), p.parse().unwrap_or(def_p)),
                None => (s.to_string(), def_p),
            }
        };
        let (pgh, pgp) = split(&pg_hp, 5432);
        let (mah, map) = split(&ma_hp, 3306);
        let (myh, myp) = split(&my_hp, 3306);

        let ma_cfg = ConnConfig {
            id: "it_bm_ma".into(),
            name: "Bench MariaDB".into(),
            engine: "mariadb".into(),
            host: mah,
            port: map,
            user: "root".into(),
            pass: pw.clone(),
            tls_mode: "off".into(),
            ..Default::default()
        };
        let my_cfg = ConnConfig {
            id: "it_bm_my".into(),
            name: "Bench MySQL".into(),
            engine: "mysql".into(),
            host: myh,
            port: myp,
            user: "root".into(),
            pass: pw.clone(),
            tls_mode: "off".into(),
            ..Default::default()
        };
        let pg_cfg = ConnConfig {
            id: "it_bm_pg".into(),
            name: "Bench PostgreSQL".into(),
            engine: "postgres".into(),
            host: pgh,
            port: pgp,
            user: "postgres".into(),
            pass: pw,
            default_db: pg_db,
            tls_mode: "off".into(),
            ..Default::default()
        };
        {
            let mut reg = TEST_CONNS.lock().unwrap_or_else(|e| e.into_inner());
            reg.retain(|x| !["it_bm_ma", "it_bm_my", "it_bm_pg"].contains(&x.id.as_str()));
            reg.extend([ma_cfg.clone(), my_cfg.clone(), pg_cfg.clone()]);
        }

        let ma_info = driver::server_info(&ma_cfg).unwrap();
        let my_info = driver::server_info(&my_cfg).unwrap();
        let pg_info = driver::server_info(&pg_cfg).unwrap();

        let ddl_mysql_tbl = "(
            id INT PRIMARY KEY,
            customer_code VARCHAR(24) NOT NULL,
            customer_name VARCHAR(80) NOT NULL,
            amount DECIMAL(12,2) NOT NULL,
            is_paid TINYINT(1) NOT NULL,
            order_date DATE NOT NULL,
            created_at DATETIME NOT NULL,
            payload TEXT NOT NULL
        ) ENGINE=InnoDB CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci";

        let mut ma = db::connect(&ma_cfg, None).unwrap();
        ma.query_drop("DROP DATABASE IF EXISTS bench_ma").unwrap();
        ma.query_drop("DROP DATABASE IF EXISTS bench_ma_clone").unwrap();
        ma.query_drop("DROP DATABASE IF EXISTS bench_ma_back").unwrap();
        ma.query_drop("CREATE DATABASE bench_ma CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci").unwrap();
        ma.query_drop(format!("CREATE TABLE bench_ma.bench_orders {ddl_mysql_tbl}")).unwrap();
        ma.exec_drop(
            "INSERT INTO bench_ma.bench_orders (id, customer_code, customer_name, amount, is_paid, order_date, created_at, payload)
             SELECT
               n,
               CONCAT('CUST-', LPAD(n, 6, '0')),
               CONCAT('Pelanggan Café ☕ #', n),
               ROUND((n % 10000) + ((n % 100) / 100.0), 2),
               n % 2,
               DATE_ADD('2024-01-01', INTERVAL (n % 365) DAY),
               DATE_ADD('2025-01-01 08:00:00', INTERVAL n SECOND),
               CONCAT('{\"order\":', n, ',\"tier\":\"', IF(n % 3 = 0, 'gold', 'std'), '\",\"note\":\"benchmark payload row ', n, ' with utf8\"}')
             FROM (
               SELECT (a.d + b.d*10 + c.d*100 + d.d*1000 + e.d*10000) + 1 AS n
               FROM (SELECT 0 d UNION ALL SELECT 1 UNION ALL SELECT 2 UNION ALL SELECT 3 UNION ALL SELECT 4 UNION ALL SELECT 5 UNION ALL SELECT 6 UNION ALL SELECT 7 UNION ALL SELECT 8 UNION ALL SELECT 9) a
               CROSS JOIN (SELECT 0 d UNION ALL SELECT 1 UNION ALL SELECT 2 UNION ALL SELECT 3 UNION ALL SELECT 4 UNION ALL SELECT 5 UNION ALL SELECT 6 UNION ALL SELECT 7 UNION ALL SELECT 8 UNION ALL SELECT 9) b
               CROSS JOIN (SELECT 0 d UNION ALL SELECT 1 UNION ALL SELECT 2 UNION ALL SELECT 3 UNION ALL SELECT 4 UNION ALL SELECT 5 UNION ALL SELECT 6 UNION ALL SELECT 7 UNION ALL SELECT 8 UNION ALL SELECT 9) c
               CROSS JOIN (SELECT 0 d UNION ALL SELECT 1 UNION ALL SELECT 2 UNION ALL SELECT 3 UNION ALL SELECT 4 UNION ALL SELECT 5 UNION ALL SELECT 6 UNION ALL SELECT 7 UNION ALL SELECT 8 UNION ALL SELECT 9) d
               CROSS JOIN (SELECT 0 d UNION ALL SELECT 1 UNION ALL SELECT 2 UNION ALL SELECT 3 UNION ALL SELECT 4 UNION ALL SELECT 5 UNION ALL SELECT 6 UNION ALL SELECT 7 UNION ALL SELECT 8 UNION ALL SELECT 9) e
             ) seq
             WHERE n <= ?",
            (rows,),
        )
        .unwrap();

        ma.query_drop("CREATE DATABASE bench_ma_clone CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci").unwrap();
        ma.query_drop("CREATE DATABASE bench_ma_back CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci").unwrap();
        ma.query_drop(format!("CREATE TABLE bench_ma_back.bench_orders_tr {ddl_mysql_tbl}")).unwrap();
        ma.query_drop(format!("CREATE TABLE bench_ma_back.bench_from_pg {ddl_mysql_tbl}")).unwrap();

        let mut my = db::connect(&my_cfg, None).unwrap();
        my.query_drop("DROP DATABASE IF EXISTS bench_my").unwrap();
        my.query_drop("CREATE DATABASE bench_my CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci").unwrap();
        my.query_drop(format!("CREATE TABLE bench_my.bench_orders_tr {ddl_mysql_tbl}")).unwrap();
        my.query_drop(format!("CREATE TABLE bench_my.bench_from_pg {ddl_mysql_tbl}")).unwrap();

        let mut pg = driver::pg::connect(&pg_cfg).unwrap();
        let ddl_pg_cols = "(
            id INT PRIMARY KEY,
            customer_code VARCHAR(24) NOT NULL,
            customer_name VARCHAR(80) NOT NULL,
            amount NUMERIC(12,2) NOT NULL,
            is_paid BOOLEAN NOT NULL,
            order_date DATE NOT NULL,
            created_at TIMESTAMPTZ NOT NULL,
            payload TEXT NOT NULL
        )";
        pg.batch_execute(&format!(
            "DROP TABLE IF EXISTS public.bench_pg_from_ma, public.bench_pg_from_my;
             CREATE TABLE public.bench_pg_from_ma {ddl_pg_cols};
             CREATE TABLE public.bench_pg_from_my {ddl_pg_cols};"
        ))
        .unwrap();

        let maps: Vec<Mapping> = ["id", "customer_code", "customer_name", "amount", "is_paid", "order_date", "created_at", "payload"]
            .iter()
            .map(|c| Mapping { target: (*c).into(), mode: "column".into(), sources: vec![(*c).into()], ..Default::default() })
            .collect();
        let mk_spec = |src_conn: &str, src_db: &str, src_table: &str, tgt_conn: &str, tgt_db: &str, tgt_table: &str| TransferSpec {
            src_conn: src_conn.into(),
            src_db: src_db.into(),
            src_table: src_table.into(),
            joins: vec![],
            tgt_conn: tgt_conn.into(),
            tgt_db: tgt_db.into(),
            tgt_table: tgt_table.into(),
            where_clause: String::new(),
            write_mode: "INSERT".into(),
            truncate_first: false,
            confirm_overwrite: false,
            atomic: true,
            batch_size: bench_batch,
            limit: 0,
            confirm_skip: false,
            mappings: maps.clone(),
        };

        struct BenchRow {
            scenario: &'static str,
            mode: &'static str,
            rows: u64,
            secs: f64,
            verdict: String,
        }
        let mut results: Vec<BenchRow> = Vec::new();

        // 1 & 2. Clone DDL + Data (bisa dilewati saat diagnosa ukuran batch dengan ADS_BENCH_SKIP_CLONE=1)
        if skip_clone {
            my.query_drop(format!("CREATE TABLE bench_my.bench_orders {ddl_mysql_tbl}")).unwrap();
            let seed_my = mk_spec(&ma_cfg.id, "bench_ma", "bench_orders", &my_cfg.id, "bench_my", "bench_orders");
            let r_seed = transfer::execute(&seed_my, "bench_seed_my", &|_| {});
            assert_eq!(r_seed.verdict, "TERVERIFIKASI", "seed bench_my failed: {r_seed:?}");
        } else {
            let t0 = Instant::now();
            let c1 = crate::clone::run(
                &crate::clone::CloneSpec {
                    copy_owner: false,
                    copy_large_objects: false,
                    src_conn: ma_cfg.id.clone(),
                    src_db: "bench_ma".into(),
                    tgt_conn: my_cfg.id.clone(),
                    tgt_db: "bench_my".into(),
                    tables: vec!["bench_orders".into()],
                    convert_innodb: true,
                    fix_zero_dates: true,
                    row_format_dynamic: true,
                    to_utf8mb4: true,
                    existing: "drop".into(),
                    confirm_drop: true,
                    copy_objects: false,
                },
                "bench_clone",
                &|_| {},
            );
            let d1 = t0.elapsed().as_secs_f64();
            assert!(c1.ok && c1.tables.len() == 1 && c1.tables[0].rows == rows && c1.tables[0].verdict == "TERVERIFIKASI", "{c1:?}");
            results.push(BenchRow {
                scenario: "MariaDB 11 -> MySQL 8.4",
                mode: "Clone DDL + Data",
                rows,
                secs: d1,
                verdict: c1.tables[0].verdict.clone(),
            });

            let t0 = Instant::now();
            let c2 = crate::clone::run(
                &crate::clone::CloneSpec {
                    copy_owner: false,
                    copy_large_objects: false,
                    src_conn: my_cfg.id.clone(),
                    src_db: "bench_my".into(),
                    tgt_conn: ma_cfg.id.clone(),
                    tgt_db: "bench_ma_clone".into(),
                    tables: vec!["bench_orders".into()],
                    convert_innodb: true,
                    fix_zero_dates: true,
                    row_format_dynamic: true,
                    to_utf8mb4: true,
                    existing: "drop".into(),
                    confirm_drop: true,
                    copy_objects: false,
                },
                "bench_clone",
                &|_| {},
            );
            let d2 = t0.elapsed().as_secs_f64();
            assert!(c2.ok && c2.tables.len() == 1 && c2.tables[0].rows == rows && c2.tables[0].verdict == "TERVERIFIKASI", "{c2:?}");
            results.push(BenchRow {
                scenario: "MySQL 8.4 -> MariaDB 11",
                mode: "Clone DDL + Data",
                rows,
                secs: d2,
                verdict: c2.tables[0].verdict.clone(),
            });
        }

        let xfers = [
            (
                "MariaDB 11 -> MySQL 8.4",
                "Direct Transfer",
                mk_spec(&ma_cfg.id, "bench_ma", "bench_orders", &my_cfg.id, "bench_my", "bench_orders_tr"),
            ),
            (
                "MySQL 8.4 -> MariaDB 11",
                "Direct Transfer",
                mk_spec(&my_cfg.id, "bench_my", "bench_orders", &ma_cfg.id, "bench_ma_back", "bench_orders_tr"),
            ),
            (
                "MariaDB 11 -> PostgreSQL 17",
                "Cross-Engine",
                mk_spec(&ma_cfg.id, "bench_ma", "bench_orders", &pg_cfg.id, "public", "bench_pg_from_ma"),
            ),
            (
                "PostgreSQL 17 -> MariaDB 11",
                "Cross-Engine",
                mk_spec(&pg_cfg.id, "public", "bench_pg_from_ma", &ma_cfg.id, "bench_ma_back", "bench_from_pg"),
            ),
            (
                "MySQL 8.4 -> PostgreSQL 17",
                "Cross-Engine",
                mk_spec(&my_cfg.id, "bench_my", "bench_orders", &pg_cfg.id, "public", "bench_pg_from_my"),
            ),
            (
                "PostgreSQL 17 -> MySQL 8.4",
                "Cross-Engine",
                mk_spec(&pg_cfg.id, "public", "bench_pg_from_my", &my_cfg.id, "bench_my", "bench_from_pg"),
            ),
        ];
        for (scenario, mode, spec) in xfers {
            let t0 = Instant::now();
            let rep = transfer::execute(&spec, "bench_transfer", &|_| {});
            let secs = t0.elapsed().as_secs_f64();
            assert_eq!(rep.verdict, "TERVERIFIKASI", "{scenario} ({mode}) failed: {rep:?}");
            assert_eq!(rep.rows_written, rows, "{scenario} row mismatch");
            results.push(BenchRow { scenario, mode, rows, secs, verdict: rep.verdict });
        }

        println!("\n### TautDB Benchmark ({rows} rows · atomic tx + full CRC32 checksum verification)");
        println!("- MariaDB: `{}` | MySQL: `{}` | PostgreSQL: `{}`", ma_info.version, my_info.version, pg_info.version);
        println!("| Direction | Mode | Rows | Duration | Throughput | Verdict |");
        println!("| :--- | :--- | ---: | ---: | ---: | :--- |");
        for r in &results {
            let rps = (r.rows as f64 / r.secs.max(0.001)).round() as u64;
            println!("| {} | {} | {} | {:.2} s | {} rows/s | {} |", r.scenario, r.mode, r.rows, r.secs, rps, r.verdict);
        }

        let _ = ma.query_drop("DROP DATABASE IF EXISTS bench_ma");
        let _ = ma.query_drop("DROP DATABASE IF EXISTS bench_ma_clone");
        let _ = ma.query_drop("DROP DATABASE IF EXISTS bench_ma_back");
        let _ = my.query_drop("DROP DATABASE IF EXISTS bench_my");
        let _ = pg.batch_execute("DROP TABLE IF EXISTS public.bench_pg_from_ma, public.bench_pg_from_my;");
        TEST_CONNS.lock().unwrap_or_else(|e| e.into_inner()).retain(|x| !["it_bm_ma", "it_bm_my", "it_bm_pg"].contains(&x.id.as_str()));
    }
}
