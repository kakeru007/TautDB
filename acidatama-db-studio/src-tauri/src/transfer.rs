//! Transfer data tabel -> tabel dengan pemetaan kolom (1:1, gabung multi-kolom, konstanta, transformasi),
//! validasi sebelum eksekusi, transaksi, dan verifikasi checksum setelah eksekusi.
//!
//! Alur jaminan keamanan data:
//! 1. Validasi struktur: kolom wajib di tujuan terpetakan, kolom ada, tipe kompatibel.
//! 2. Analisis isi data sumber (dalam snapshot konsisten READ ONLY): NULL ke kolom NOT NULL,
//!    panjang data melebihi kapasitas kolom tujuan, tanggal '0000-00-00', teks non-angka ke kolom angka.
//!    Ada temuan level "error" => transfer tidak dijalankan.
//! 3. Penulisan: sesi tujuan strict mode + foreign_key_checks=1, dalam 1 transaksi (mode atomik):
//!    gagal di baris mana pun => ROLLBACK total, tabel tujuan kembali seperti semula.
//! 4. Verifikasi: jumlah baris + checksum CRC32 per kolom + checksum per baris (seluruh kolom)
//!    dihitung di sumber (snapshot yang sama) dan di tujuan, lalu dibandingkan.

use crate::db::{self, fq, lit, q, ColInfo};
use crate::store;
use mysql::prelude::*;
use mysql::{Conn, Params, Row, Value};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

pub static CANCEL: AtomicBool = AtomicBool::new(false);

/// Mendaftarkan koneksi ke daftar "query berjalan" selama scope hidup (untuk KILL QUERY saat dibatalkan).
struct Running(Vec<u32>);
impl Running {
    fn new(items: &[(&store::ConnConfig, u32)]) -> Self {
        for (c, id) in items {
            db::register_running(c, *id);
        }
        Running(items.iter().map(|(_, id)| *id).collect())
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        for id in &self.0 {
            db::unregister_running(*id);
        }
    }
}

fn yes() -> bool {
    true
}
fn default_batch() -> usize {
    1000
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Mapping {
    /// Kolom tujuan.
    pub target: String,
    /// "column" | "concat" | "constant" | "null"
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub sources: Vec<String>,
    #[serde(default)]
    pub separator: String,
    #[serde(default)]
    pub constant: String,
    /// Diterapkan berurutan: trim, null_if_empty, zero_date_null, upper, lower, strip_html
    #[serde(default)]
    pub transforms: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferSpec {
    pub src_conn: String,
    pub src_db: String,
    pub src_table: String,
    pub tgt_conn: String,
    pub tgt_db: String,
    pub tgt_table: String,
    #[serde(default)]
    pub where_clause: String,
    /// "INSERT" | "INSERT_IGNORE" | "UPSERT"
    #[serde(default)]
    pub write_mode: String,
    #[serde(default)]
    pub truncate_first: bool,
    /// Wajib true bila truncate_first = true (konfirmasi eksplisit dari pengguna).
    #[serde(default)]
    pub confirm_overwrite: bool,
    #[serde(default = "yes")]
    pub atomic: bool,
    #[serde(default = "default_batch")]
    pub batch_size: usize,
    #[serde(default)]
    pub limit: u64,
    pub mappings: Vec<Mapping>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Issue {
    /// "error" | "warn" | "info"
    pub level: String,
    pub category: String,
    pub object: String,
    pub message: String,
}

impl Issue {
    pub fn new(level: &str, category: &str, object: &str, message: impl Into<String>) -> Self {
        Issue { level: level.into(), category: category.into(), object: object.into(), message: message.into() }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Progress {
    pub job: String,
    pub stage: String,
    pub done: u64,
    pub total: u64,
    pub message: String,
}

pub struct ColPlan {
    pub target: ColInfo,
    pub expr: String,
    pub src_class: String,
}

pub struct Prepared {
    pub plans: Vec<ColPlan>,
    pub issues: Vec<Issue>,
    pub from: String,
    pub select_sql: String,
    pub src_engine: String,
    pub tgt_engine: String,
}

// --------------------------------------------------------------------------
// Ekspresi sumber
// --------------------------------------------------------------------------

fn build_expr(m: &Mapping, src: &HashMap<String, ColInfo>) -> Result<(String, String), String> {
    let need = |name: &str| -> Result<&ColInfo, String> {
        src.get(name).ok_or_else(|| format!("Kolom asal '{name}' tidak ada (dipetakan ke '{}').", m.target))
    };
    let (mut e, mut class) = match m.mode.as_str() {
        "column" | "" => {
            let name = m.sources.first().ok_or_else(|| format!("Kolom tujuan '{}': pilih 1 kolom asal.", m.target))?;
            let c = need(name)?;
            (q(&c.name), c.class.clone())
        }
        "concat" => {
            if m.sources.is_empty() {
                return Err(format!("Kolom tujuan '{}': pilih minimal 1 kolom asal untuk digabung.", m.target));
            }
            let parts: Result<Vec<String>, String> = m.sources.iter().map(|s| need(s).map(|c| q(&c.name))).collect();
            (format!("CONCAT_WS({}, {})", lit(&m.separator), parts?.join(", ")), "str".to_string())
        }
        "constant" => (lit(&m.constant), "str".to_string()),
        "null" => ("NULL".to_string(), "null".to_string()),
        other => return Err(format!("Mode pemetaan '{other}' tidak dikenal.")),
    };
    for t in &m.transforms {
        e = match t.as_str() {
            "trim" => {
                class = "str".into();
                format!("TRIM({e})")
            }
            "null_if_empty" => format!("NULLIF({e}, '')"),
            "zero_date_null" => format!("IF(CAST({e} AS CHAR) LIKE '0000-00-00%', NULL, {e})"),
            "upper" => {
                class = "str".into();
                format!("UPPER({e})")
            }
            "lower" => {
                class = "str".into();
                format!("LOWER({e})")
            }
            "strip_html" => {
                class = "str".into();
                format!("REGEXP_REPLACE({e}, '<[^>]*>', '')")
            }
            other => return Err(format!("Transformasi '{other}' tidak dikenal.")),
        };
    }
    Ok((e, class))
}

/// Ekspresi teks untuk checksum. Kelas tujuan menentukan representasi agar kedua sisi sebanding.
fn cs_expr(e: &str, src_is_bin: bool, tgt_class: &str) -> String {
    if tgt_class == "bin" {
        if src_is_bin {
            format!("HEX({e})")
        } else {
            format!("HEX(CONVERT({e} USING utf8mb4))")
        }
    } else {
        format!("CONVERT({e} USING utf8mb4)")
    }
}

fn checksum_select(items: &[String]) -> String {
    let mut parts: Vec<String> = items.iter().map(|c| format!("SUM(CRC32(IFNULL({c}, CHAR(0))))")).collect();
    let row = items.iter().map(|c| format!("IFNULL({c}, CHAR(0))")).collect::<Vec<_>>().join(", ");
    parts.push(format!("SUM(CRC32(CONCAT_WS(CHAR(31), {row})))"));
    parts.join(", ")
}

// --------------------------------------------------------------------------
// Persiapan & validasi struktur
// --------------------------------------------------------------------------

pub fn prepare(spec: &TransferSpec, src: &mut Conn, tgt: &mut Conn) -> Result<Prepared, String> {
    let mut issues = Vec::new();
    let t = |s: &str| format!("{}.{}", spec.tgt_table, s);

    if spec.src_conn == spec.tgt_conn && spec.src_db == spec.tgt_db && spec.src_table == spec.tgt_table {
        return Err("Tabel asal dan tabel tujuan tidak boleh sama.".into());
    }
    if spec.where_clause.contains(';') {
        return Err("Filter WHERE tidak boleh mengandung ';'.".into());
    }
    if !matches!(spec.write_mode.as_str(), "INSERT" | "INSERT_IGNORE" | "UPSERT") {
        return Err(format!("Mode tulis '{}' tidak dikenal.", spec.write_mode));
    }
    if spec.truncate_first && !spec.confirm_overwrite {
        return Err("Pengosongan tabel tujuan butuh konfirmasi eksplisit.".into());
    }

    let src_cols = db::columns(src, &spec.src_db, &spec.src_table)?;
    let tgt_cols = db::columns(tgt, &spec.tgt_db, &spec.tgt_table)?;
    let src_map: HashMap<String, ColInfo> = src_cols.iter().map(|c| (c.name.clone(), c.clone())).collect();
    let tgt_map: HashMap<String, ColInfo> = tgt_cols.iter().map(|c| (c.name.clone(), c.clone())).collect();

    let active: Vec<&Mapping> = spec.mappings.iter().filter(|m| m.mode != "skip").collect();
    if active.is_empty() {
        return Err("Belum ada kolom yang dipetakan.".into());
    }

    let mut seen = HashSet::new();
    let mut plans = Vec::new();
    for m in active {
        let tc = tgt_map.get(&m.target).ok_or_else(|| format!("Kolom tujuan '{}' tidak ada di {}.", m.target, spec.tgt_table))?;
        if !seen.insert(m.target.clone()) {
            return Err(format!("Kolom tujuan '{}' dipetakan lebih dari sekali.", m.target));
        }
        if tc.is_generated() {
            return Err(format!("Kolom tujuan '{}' adalah generated column, tidak bisa diisi.", m.target));
        }
        let (expr, src_class) = build_expr(m, &src_map)?;

        // Kompatibilitas tipe
        let obj = t(&m.target);
        match (src_class.as_str(), tc.class.as_str()) {
            ("null", _) if !tc.nullable => issues.push(Issue::new("error", "tipe", &obj, "Diisi NULL padahal kolom tujuan NOT NULL.")),
            (a, b) if a == b || a == "null" => {}
            ("str", "num") => issues.push(Issue::new(
                "warn",
                "tipe",
                &obj,
                format!("Teks -> angka ({}). Isi data akan dicek apakah semuanya angka valid.", tc.col_type),
            )),
            ("str", "date") => issues.push(Issue::new(
                "warn",
                "tipe",
                &obj,
                format!("Teks -> tanggal ({}). Nilai yang bukan format tanggal akan ditolak server (strict mode).", tc.col_type),
            )),
            ("bin", "str") => issues.push(Issue::new("warn", "tipe", &obj, "Biner -> teks: byte yang bukan UTF-8 valid akan ditolak.")),
            ("str", "json") | ("json", "str") => {}
            (a, b) => issues.push(Issue::new("info", "tipe", &obj, format!("Konversi tipe {a} -> {b} ({}).", tc.col_type))),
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
                            format!("Kapasitas asal {} ({}) > tujuan {} ({}). Isi data akan dicek.", sc.col_type, sl, tc.col_type, tl),
                        ));
                    }
                }
            }
        }
        plans.push(ColPlan { target: tc.clone(), expr, src_class });
    }

    for c in &tgt_cols {
        if c.is_required() && !seen.contains(&c.name) {
            issues.push(Issue::new(
                "error",
                "wajib",
                &t(&c.name),
                format!("Kolom tujuan NOT NULL tanpa default ({}) belum dipetakan.", c.col_type),
            ));
        }
    }

    let src_engine = db::table_engine(src, &spec.src_db, &spec.src_table)?;
    let tgt_engine = db::table_engine(tgt, &spec.tgt_db, &spec.tgt_table)?;
    if !src_engine.eq_ignore_ascii_case("InnoDB") {
        issues.push(Issue::new(
            "warn",
            "engine",
            &spec.src_table,
            format!("Tabel asal ber-engine {src_engine}: tidak ada snapshot konsisten. Hentikan penulisan ke tabel asal selama transfer."),
        ));
    }
    if !tgt_engine.eq_ignore_ascii_case("InnoDB") {
        issues.push(Issue::new(
            "warn",
            "engine",
            &spec.tgt_table,
            format!("Tabel tujuan ber-engine {tgt_engine}: tidak transaksional, ROLLBACK tidak mungkin bila gagal di tengah."),
        ));
    }
    if spec.write_mode == "UPSERT" && !tgt_cols.iter().any(|c| c.key == "PRI" || c.key == "UNI") {
        issues.push(Issue::new(
            "warn",
            "kunci",
            &spec.tgt_table,
            "Mode UPSERT tapi tabel tujuan tidak punya PRIMARY/UNIQUE key: semua baris akan menjadi INSERT.",
        ));
    }
    if spec.write_mode == "INSERT_IGNORE" {
        issues.push(Issue::new(
            "warn",
            "mode",
            &spec.tgt_table,
            "INSERT IGNORE melewati baris duplikat; jumlah baris yang dilewati dicatat di laporan.",
        ));
    }

    let pk = db::primary_key(src, &spec.src_db, &spec.src_table)?;
    let base = fq(&spec.src_db, &spec.src_table);
    let w = if spec.where_clause.trim().is_empty() { String::new() } else { format!(" WHERE ({})", spec.where_clause.trim()) };
    let from = if spec.limit > 0 {
        let order = if pk.is_empty() { "1".to_string() } else { pk.iter().map(|c| q(c)).collect::<Vec<_>>().join(", ") };
        format!("(SELECT * FROM {base}{w} ORDER BY {order} LIMIT {}) AS s", spec.limit)
    } else {
        format!("{base} AS s{w}")
    };
    let select_sql = format!(
        "SELECT {} FROM {from}",
        plans.iter().map(|p| format!("{} AS {}", p.expr, q(&p.target.name))).collect::<Vec<_>>().join(", ")
    );

    Ok(Prepared { plans, issues, from, select_sql, src_engine, tgt_engine })
}

// --------------------------------------------------------------------------
// Analisis isi data sumber (1 kali full scan: statistik + checksum)
// --------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Default)]
pub struct Analysis {
    pub total: u64,
    pub checksums: Vec<String>,
    pub row_checksum: String,
}

pub fn begin_snapshot(src: &mut Conn) -> Result<(), String> {
    let _ = src.query_drop("SET SESSION TRANSACTION ISOLATION LEVEL REPEATABLE READ");
    if src.query_drop("START TRANSACTION WITH CONSISTENT SNAPSHOT, READ ONLY").is_err() {
        src.query_drop("START TRANSACTION WITH CONSISTENT SNAPSHOT").map_err(db::err)?;
    }
    Ok(())
}

pub fn analyze(src: &mut Conn, p: &Prepared, issues: &mut Vec<Issue>, tgt_table: &str) -> Result<Analysis, String> {
    let mut sel = vec!["COUNT(*)".to_string()];
    for pl in &p.plans {
        let e = &pl.expr;
        sel.push(format!("SUM(({e}) IS NULL)"));
        sel.push(format!("IFNULL(MAX(CHAR_LENGTH(CAST(({e}) AS CHAR))), 0)"));
        sel.push(format!("SUM(IFNULL(CAST(({e}) AS CHAR) LIKE '0000-00-00%', 0))"));
        sel.push(format!(
            "SUM(({e}) IS NOT NULL AND CAST(({e}) AS CHAR) NOT REGEXP '^[[:space:]]*-?[0-9]+([.][0-9]+)?([eE][-+]?[0-9]+)?[[:space:]]*$')"
        ));
    }
    let cs: Vec<String> = p.plans.iter().map(|pl| cs_expr(&format!("({})", pl.expr), pl.src_class == "bin", &pl.target.class)).collect();
    sel.push(checksum_select(&cs));
    let sql = format!("SELECT {} FROM {}", sel.join(", "), p.from);
    let row: Row = src.query_first(sql).map_err(db::err)?.ok_or("Analisis tidak mengembalikan hasil")?;
    let v = |i: usize| row.as_ref(i).and_then(db::vs);
    let u = |i: usize| row.as_ref(i).map(db::vu).unwrap_or(0);

    let total = u(0);
    for (k, pl) in p.plans.iter().enumerate() {
        let base = 1 + k * 4;
        let (nulls, maxlen, zeros, nonnum) = (u(base), u(base + 1), u(base + 2), u(base + 3));
        let tc = &pl.target;
        let obj = format!("{tgt_table}.{}", tc.name);
        if nulls > 0 && !tc.nullable {
            issues.push(Issue::new(
                "error",
                "null",
                &obj,
                format!("{nulls} baris bernilai NULL, kolom tujuan NOT NULL. Beri transformasi/default atau ubah kolom tujuan."),
            ));
        }
        if let Some(cap) = tc.max_len {
            if maxlen > cap && matches!(tc.class.as_str(), "str" | "bin") {
                issues.push(Issue::new(
                    "error",
                    "panjang",
                    &obj,
                    format!(
                        "Data terpanjang {maxlen} karakter > kapasitas {} ({cap}). Data akan terpotong — perbesar kolom tujuan.",
                        tc.col_type
                    ),
                ));
            }
        }
        if zeros > 0 && tc.class == "date" {
            issues.push(Issue::new(
                "error",
                "tanggal",
                &obj,
                format!(
                    "{zeros} baris bertanggal '0000-00-00'. Tambahkan transformasi 'Tanggal 0000 -> NULL' (kolom tujuan harus NULL-able)."
                ),
            ));
        }
        if nonnum > 0 && tc.class == "num" && pl.src_class != "num" {
            issues.push(Issue::new("error", "angka", &obj, format!("{nonnum} baris bukan angka valid untuk kolom {}.", tc.col_type)));
        }
    }
    let base = 1 + p.plans.len() * 4;
    Ok(Analysis {
        total,
        checksums: (0..p.plans.len()).map(|i| v(base + i).unwrap_or_default()).collect(),
        row_checksum: v(base + p.plans.len()).unwrap_or_default(),
    })
}

// --------------------------------------------------------------------------
// Preview (dry-run)
// --------------------------------------------------------------------------

#[derive(Serialize)]
pub struct Preflight {
    pub issues: Vec<Issue>,
    pub can_run: bool,
    pub select_sql: String,
    pub sample_columns: Vec<String>,
    pub sample_rows: Vec<Vec<Option<String>>>,
    pub source_rows: Option<u64>,
    pub target_rows: u64,
    pub deep: bool,
    pub src_engine: String,
    pub tgt_engine: String,
}

pub fn preflight(spec: &TransferSpec, deep: bool) -> Result<Preflight, String> {
    let sc = store::get(&spec.src_conn)?;
    let tc = store::get(&spec.tgt_conn)?;
    let mut src = db::connect(&sc, Some(&spec.src_db))?;
    let mut tgt = db::connect(&tc, Some(&spec.tgt_db))?;
    let _running = Running::new(&[(&sc, src.connection_id()), (&tc, tgt.connection_id())]);
    let p = prepare(spec, &mut src, &mut tgt)?;
    let mut issues = p.issues.clone();

    begin_snapshot(&mut src)?;
    let rows: Vec<Row> = src.query(format!("{} LIMIT 10", p.select_sql)).map_err(|e| format!("Query sumber gagal: {e}"))?;
    let source_rows = if deep { Some(analyze(&mut src, &p, &mut issues, &spec.tgt_table)?.total) } else { None };
    let _ = src.query_drop("ROLLBACK");
    let target_rows = db::count_rows(&mut tgt, &spec.tgt_db, &spec.tgt_table)?;
    if target_rows > 0 && !spec.truncate_first {
        issues.push(Issue::new(
            "info", "tujuan", &spec.tgt_table,
            format!("Tabel tujuan sudah berisi {target_rows} baris; data baru ditambahkan. Checksum kolom hanya bisa diverifikasi penuh bila tabel tujuan kosong."),
        ));
    }
    if !deep {
        issues.push(Issue::new(
            "info",
            "analisis",
            &spec.src_table,
            "Analisis isi data (NULL, panjang, tanggal 0000, angka) belum dijalankan. Analisis tetap otomatis dijalankan sebelum transfer.",
        ));
    }
    let can_run = !issues.iter().any(|i| i.level == "error");
    Ok(Preflight {
        can_run,
        select_sql: p.select_sql.clone(),
        sample_columns: p.plans.iter().map(|x| x.target.name.clone()).collect(),
        sample_rows: rows.iter().map(db::row_strings).collect(),
        source_rows,
        target_rows,
        deep,
        src_engine: p.src_engine.clone(),
        tgt_engine: p.tgt_engine.clone(),
        issues,
    })
}

// --------------------------------------------------------------------------
// Eksekusi & verifikasi
// --------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct ColVerify {
    pub column: String,
    pub source: String,
    pub target: String,
    #[serde(rename = "match")]
    pub matched: bool,
    pub type_converted: bool,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct Report {
    pub id: String,
    pub kind: String,
    pub started: String,
    pub finished: String,
    pub duration_ms: u128,
    pub source: String,
    pub target: String,
    pub write_mode: String,
    pub atomic: bool,
    pub select_sql: String,
    pub rows_source: u64,
    pub rows_read: u64,
    pub rows_written: u64,
    pub rows_skipped: u64,
    pub target_before: u64,
    pub target_after: u64,
    /// "TERVERIFIKASI" | "TERVERIFIKASI_KONVERSI" | "JUMLAH_SAJA" | "TIDAK_COCOK" | "GAGAL" | "DIBATALKAN"
    pub verdict: String,
    pub verdict_detail: String,
    pub row_checksum_match: Option<bool>,
    pub columns: Vec<ColVerify>,
    pub issues: Vec<Issue>,
    pub rolled_back: bool,
    pub error: Option<String>,
    pub report_path: Option<String>,
}

pub fn execute(spec: &TransferSpec, job: &str, progress: &dyn Fn(Progress)) -> Report {
    let now = chrono::Local::now();
    let mut rep = Report {
        id: format!("{}_{}", now.format("%Y%m%d_%H%M%S"), spec.tgt_table),
        kind: "transfer".into(),
        started: now.format("%Y-%m-%d %H:%M:%S").to_string(),
        source: format!("{}.{}", spec.src_db, spec.src_table),
        target: format!("{}.{}", spec.tgt_db, spec.tgt_table),
        write_mode: spec.write_mode.clone(),
        atomic: spec.atomic,
        ..Default::default()
    };
    let t0 = Instant::now();
    if let Err(e) = run(spec, job, progress, &mut rep) {
        if rep.verdict.is_empty() {
            rep.verdict = if CANCEL.load(Ordering::SeqCst) { "DIBATALKAN" } else { "GAGAL" }.into();
        }
        rep.error = Some(e);
    }
    rep.duration_ms = t0.elapsed().as_millis();
    rep.finished = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    rep.report_path = store::save_report("transfer", &rep.id, &rep);
    rep
}

fn insert_sql(spec: &TransferSpec, cols: &[String], n: usize) -> String {
    let verb = if spec.write_mode == "INSERT_IGNORE" { "INSERT IGNORE INTO" } else { "INSERT INTO" };
    let col_list = cols.iter().map(|c| q(c)).collect::<Vec<_>>().join(", ");
    let one = format!("({})", vec!["?"; cols.len()].join(","));
    let values = vec![one; n].join(",");
    let mut sql = format!("{verb} {} ({col_list}) VALUES {values}", fq(&spec.tgt_db, &spec.tgt_table));
    if spec.write_mode == "UPSERT" {
        let upd = cols.iter().map(|c| format!("{0}=VALUES({0})", q(c))).collect::<Vec<_>>().join(", ");
        sql.push_str(" ON DUPLICATE KEY UPDATE ");
        sql.push_str(&upd);
    }
    sql
}

/// Perkiraan ukuran nilai di paket protokol (biner + overhead kecil).
fn value_size(v: &Value) -> usize {
    match v {
        Value::Bytes(b) => b.len() + 9,
        _ => 9,
    }
}

/// Anggaran byte per batch: separuh max_allowed_packet (sisa untuk overhead), maks 64 MB.
fn batch_byte_budget(max_packet: u64) -> usize {
    ((max_packet / 2).clamp(64 * 1024, 64 * 1024 * 1024)) as usize
}

fn run(spec: &TransferSpec, job: &str, progress: &dyn Fn(Progress), rep: &mut Report) -> Result<(), String> {
    let emit = |stage: &str, done: u64, total: u64, msg: String| {
        progress(Progress { job: job.into(), stage: stage.into(), done, total, message: msg })
    };
    let sc = store::get(&spec.src_conn)?;
    let tc = store::get(&spec.tgt_conn)?;
    let mut src = db::connect(&sc, Some(&spec.src_db))?;
    let mut tgt = db::connect(&tc, Some(&spec.tgt_db))?;
    let tgt_conn_id = tgt.connection_id();
    let _running = Running::new(&[(&sc, src.connection_id()), (&tc, tgt_conn_id)]);

    emit("validasi", 0, 0, "Validasi struktur & pemetaan kolom...".into());
    let p = prepare(spec, &mut src, &mut tgt)?;
    rep.select_sql = p.select_sql.clone();
    rep.issues = p.issues.clone();

    emit("analisis", 0, 0, "Menganalisis isi data sumber (snapshot konsisten)...".into());
    begin_snapshot(&mut src)?;
    let an = analyze(&mut src, &p, &mut rep.issues, &spec.tgt_table).map_err(|e| {
        if CANCEL.load(Ordering::SeqCst) {
            "Dibatalkan oleh pengguna.".to_string()
        } else {
            e
        }
    })?;
    rep.rows_source = an.total;
    if rep.issues.iter().any(|i| i.level == "error") {
        let _ = src.query_drop("ROLLBACK");
        rep.verdict = "GAGAL".into();
        return Err("Validasi data menemukan error — transfer tidak dijalankan, tidak ada data yang diubah.".into());
    }

    db::enforce_strict(&mut tgt)?;
    rep.target_before = db::count_rows(&mut tgt, &spec.tgt_db, &spec.tgt_table)?;
    let target_table = fq(&spec.tgt_db, &spec.tgt_table);

    if spec.atomic {
        tgt.query_drop("START TRANSACTION").map_err(db::err)?;
    }
    let fail = |tgt: &mut Conn, rep: &mut Report, e: String| -> Result<(), String> {
        if spec.atomic {
            let _ = tgt.query_drop("ROLLBACK");
            rep.rolled_back = true;
            Err(format!("{e}\nSeluruh perubahan di tabel tujuan sudah di-ROLLBACK."))
        } else {
            Err(format!("{e}\nMode non-atomik: {} baris yang sudah ditulis TETAP tersimpan.", rep.rows_written))
        }
    };

    if spec.truncate_first {
        emit("kosongkan", 0, an.total, format!("Mengosongkan {}...", spec.tgt_table));
        let sql = if spec.atomic { format!("DELETE FROM {target_table}") } else { format!("TRUNCATE TABLE {target_table}") };
        if let Err(e) = tgt.query_drop(sql) {
            return fail(&mut tgt, rep, format!("Gagal mengosongkan tabel tujuan: {e}"));
        }
    }

    let cols: Vec<String> = p.plans.iter().map(|x| x.target.name.clone()).collect();
    let per_batch = spec.batch_size.clamp(1, 5000).min((60000 / cols.len()).max(1));
    // Batas ukuran per batch: satu INSERT tidak boleh melebihi max_allowed_packet server tujuan
    // (tabel ber-BLOB/TEXT besar akan gagal "packet too large" bila hanya dibatasi jumlah baris).
    let max_packet: u64 = tgt.query_first("SELECT @@max_allowed_packet").ok().flatten().unwrap_or(4 * 1024 * 1024);
    let byte_budget = batch_byte_budget(max_packet);
    let full_sql = insert_sql(spec, &cols, per_batch);
    let mut buf: Vec<Value> = Vec::with_capacity(per_batch * cols.len());
    let mut buffered = 0usize;
    let mut buffered_bytes = 0usize;
    let mut stream_err: Option<String> = None;

    emit("transfer", 0, an.total, "Menulis data...".into());
    {
        let result = src.exec_iter(p.select_sql.as_str(), ());
        let mut result = match result {
            Ok(r) => r,
            Err(e) => return fail(&mut tgt, rep, format!("Gagal membaca sumber: {e}")),
        };
        let flush = |buf: &mut Vec<Value>, n: usize, rep: &mut Report, tgt: &mut Conn| -> Result<(), String> {
            let sql = if n == per_batch { full_sql.clone() } else { insert_sql(spec, &cols, n) };
            tgt.exec_drop(sql, Params::Positional(std::mem::take(buf)))
                .map_err(|e| format!("Gagal menulis batch (baris {}–{}): {e}", rep.rows_read - n as u64 + 1, rep.rows_read))?;
            let affected = tgt.affected_rows();
            rep.rows_written += if spec.write_mode == "UPSERT" { n as u64 } else { affected };
            if spec.write_mode == "INSERT_IGNORE" {
                rep.rows_skipped += n as u64 - affected.min(n as u64);
            }
            Ok(())
        };
        for row in result.by_ref() {
            if CANCEL.load(Ordering::SeqCst) {
                stream_err = Some("Dibatalkan oleh pengguna.".into());
                break;
            }
            let row = match row {
                Ok(r) => r,
                Err(e) => {
                    stream_err = Some(format!("Gagal membaca baris sumber: {e}"));
                    break;
                }
            };
            let vals = row.unwrap();
            buffered_bytes += vals.iter().map(value_size).sum::<usize>();
            buf.extend(vals);
            buffered += 1;
            rep.rows_read += 1;
            if buffered == per_batch || buffered_bytes >= byte_budget {
                if let Err(e) = flush(&mut buf, buffered, rep, &mut tgt) {
                    stream_err = Some(e);
                    break;
                }
                buffered = 0;
                buffered_bytes = 0;
                emit("transfer", rep.rows_read, an.total, format!("{} / {} baris", rep.rows_read, an.total));
            }
        }
        if stream_err.is_none() && buffered > 0 {
            if let Err(e) = flush(&mut buf, buffered, rep, &mut tgt) {
                stream_err = Some(e);
            }
        }
    }
    if let Some(e) = stream_err {
        let _ = src.query_drop("ROLLBACK");
        if CANCEL.load(Ordering::SeqCst) {
            rep.verdict = "DIBATALKAN".into();
        }
        return fail(&mut tgt, rep, e);
    }
    let _ = src.query_drop("ROLLBACK"); // akhiri snapshot read-only

    // Jangan biarkan COMMIT terpotong oleh KILL QUERY.
    db::unregister_running(tgt_conn_id);
    if CANCEL.load(Ordering::SeqCst) {
        rep.verdict = "DIBATALKAN".into();
        return fail(&mut tgt, rep, "Dibatalkan oleh pengguna.".into());
    }
    if spec.atomic {
        tgt.query_drop("COMMIT").map_err(db::err)?;
    }
    emit("verifikasi", rep.rows_read, an.total, "Verifikasi jumlah baris & checksum...".into());
    verify(spec, &p, &an, &mut tgt, rep)?;
    emit("selesai", rep.rows_read, an.total, rep.verdict.clone());
    Ok(())
}

fn verify(spec: &TransferSpec, p: &Prepared, an: &Analysis, tgt: &mut Conn, rep: &mut Report) -> Result<(), String> {
    rep.target_after = db::count_rows(tgt, &spec.tgt_db, &spec.tgt_table)?;
    let started_empty = spec.truncate_first || rep.target_before == 0;

    let read_ok = rep.rows_read == an.total;
    let expected_after = if started_empty { rep.rows_written } else { rep.target_before + rep.rows_written };
    let count_ok = read_ok
        && (spec.write_mode == "UPSERT" || rep.target_after == expected_after)
        && (spec.write_mode != "INSERT" || rep.rows_written == an.total);

    if !started_empty || spec.write_mode == "UPSERT" {
        rep.verdict = if count_ok { "JUMLAH_SAJA" } else { "TIDAK_COCOK" }.into();
        rep.verdict_detail = format!(
            "Sumber {} baris, dibaca {}, ditulis {}, dilewati {}. Tujuan {} -> {} baris. Checksum kolom tidak dibandingkan karena tabel tujuan sudah berisi data sebelumnya / mode UPSERT.",
            an.total, rep.rows_read, rep.rows_written, rep.rows_skipped, rep.target_before, rep.target_after
        );
        return Ok(());
    }

    let cs: Vec<String> = p.plans.iter().map(|pl| cs_expr(&q(&pl.target.name), pl.target.class == "bin", &pl.target.class)).collect();
    let sql = format!("SELECT COUNT(*), {} FROM {}", checksum_select(&cs), fq(&spec.tgt_db, &spec.tgt_table));
    let row: Row = tgt.query_first(sql).map_err(db::err)?.ok_or("Checksum tujuan kosong")?;
    let v = |i: usize| row.as_ref(i).and_then(db::vs).unwrap_or_default();

    let mut all_match = true;
    let mut only_converted = true;
    for (i, pl) in p.plans.iter().enumerate() {
        let target = v(1 + i);
        let matched = target == an.checksums[i];
        let converted = pl.src_class != pl.target.class && pl.src_class != "null";
        if !matched {
            all_match = false;
            if !converted {
                only_converted = false;
            }
        }
        rep.columns.push(ColVerify {
            column: pl.target.name.clone(),
            source: an.checksums[i].clone(),
            target,
            matched,
            type_converted: converted,
        });
    }
    let row_cs = v(1 + p.plans.len());
    rep.row_checksum_match = Some(row_cs == an.row_checksum);

    rep.verdict = if !count_ok {
        "TIDAK_COCOK"
    } else if all_match && row_cs == an.row_checksum {
        "TERVERIFIKASI"
    } else if only_converted {
        "TERVERIFIKASI_KONVERSI"
    } else {
        "TIDAK_COCOK"
    }
    .into();
    rep.verdict_detail = match rep.verdict.as_str() {
        "TERVERIFIKASI" => format!(
            "{} baris identik: jumlah baris, checksum {} kolom, dan checksum per baris cocok 100%.",
            rep.target_after,
            p.plans.len()
        ),
        "TERVERIFIKASI_KONVERSI" => "Jumlah baris cocok. Checksum berbeda hanya di kolom yang dikonversi tipe (format teks berubah, mis. '1.5' -> '1.50'). Periksa kolom bertanda konversi.".into(),
        _ => format!(
            "PERHATIAN: sumber {} baris, dibaca {}, ditulis {}, tujuan {} baris. Lihat kolom yang checksum-nya tidak cocok.",
            an.total, rep.rows_read, rep.rows_written, rep.target_after
        ),
    };
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(name: &str, class: &str) -> ColInfo {
        ColInfo {
            name: name.into(),
            col_type: "varchar(10)".into(),
            data_type: "varchar".into(),
            nullable: true,
            key: String::new(),
            default: None,
            extra: String::new(),
            max_len: Some(10),
            class: class.into(),
        }
    }

    #[test]
    fn expr_concat_and_transforms() {
        let mut m = HashMap::new();
        m.insert("first".to_string(), col("first", "str"));
        m.insert("last".to_string(), col("last", "str"));
        let map = Mapping {
            target: "full".into(),
            mode: "concat".into(),
            sources: vec!["first".into(), "last".into()],
            separator: " ".into(),
            constant: String::new(),
            transforms: vec!["trim".into(), "null_if_empty".into()],
        };
        let (e, c) = build_expr(&map, &m).unwrap();
        assert_eq!(e, "NULLIF(TRIM(CONCAT_WS(' ', `first`, `last`)), '')");
        assert_eq!(c, "str");
    }

    #[test]
    fn batch_budget_respects_packet() {
        assert_eq!(batch_byte_budget(16 * 1024 * 1024), 8 * 1024 * 1024);
        assert_eq!(batch_byte_budget(1024), 64 * 1024);
        assert_eq!(batch_byte_budget(1 << 30), 64 * 1024 * 1024);
        assert_eq!(value_size(&Value::Bytes(vec![0; 100])), 109);
    }

    #[test]
    fn unknown_column_rejected() {
        let m: HashMap<String, ColInfo> = HashMap::new();
        let map = Mapping {
            target: "x".into(),
            mode: "column".into(),
            sources: vec!["nope".into()],
            separator: String::new(),
            constant: String::new(),
            transforms: vec![],
        };
        assert!(build_expr(&map, &m).is_err());
    }
}
