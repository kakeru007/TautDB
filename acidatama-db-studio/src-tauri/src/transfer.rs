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
pub(crate) struct Running(Vec<u32>);
impl Running {
    pub(crate) fn new(items: &[(&store::ConnConfig, u32)]) -> Self {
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

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Mapping {
    /// Kolom tujuan.
    pub target: String,
    /// "column" | "concat" | "constant" | "null" | "lookup" | "valuemap" | "firstfilled"
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub sources: Vec<String>,
    #[serde(default)]
    pub separator: String,
    #[serde(default)]
    pub constant: String,
    /// Diterapkan berurutan: trim, null_if_empty, zero_date_null, upper, lower, strip_html, digits_only
    #[serde(default)]
    pub transforms: Vec<String>,
    /// Mode "lookup": 1–2 langkah pencarian; langkah di database tujuan hanya boleh terakhir.
    #[serde(default)]
    pub lookup: Vec<LookupStep>,
    /// "loose" (default: abaikan spasi tepi & huruf besar/kecil) | "exact"
    #[serde(default)]
    pub match_mode: String,
    /// Lookup: "error" (default: blokir transfer) | "null" (kolom tujuan harus NULL-able).
    /// Ganti nilai: sama, ditambah "keep" (nilai yang tidak terdaftar dibiarkan apa adanya).
    #[serde(default)]
    pub on_missing: String,
    /// Mode "valuemap" (ganti nilai): daftar nilai asal → nilai tujuan, mis. kode agama → 'islam'.
    #[serde(default)]
    pub value_map: Vec<ValueMapEntry>,
    /// Mode "firstfilled": bila lebih dari satu kolom asal terisi — "error" (default: blokir) | "first" (pakai yang pertama).
    #[serde(default)]
    pub on_conflict: String,
    /// Mode "firstfilled": kolom yang diakui untuk kombinasi kolom yang terisi bersamaan.
    #[serde(default)]
    pub conflict_rules: Vec<ConflictRule>,
    /// Bila hasil pemetaan lebih panjang dari kolom tujuan: "" / "error" (default: blokir) | "null" (isi NULL; kolom
    /// tujuan harus NULL-able). Nilai tidak pernah dipotong.
    #[serde(default)]
    pub on_overflow: String,
    /// Mode "lookup" & "valuemap": nilai asal kosong (teks kosong/spasi) diperlakukan sebagai NULL, bukan "tidak ketemu".
    #[serde(default)]
    pub empty_as_null: bool,
}

/// Bila tepat kolom-kolom `cols` terisi bersamaan, akui nilai dari `pick`.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ConflictRule {
    pub cols: Vec<String>,
    pub pick: String,
}

/// Satu baris pemetaan nilai. `to` = None berarti NULL.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ValueMapEntry {
    pub from: String,
    #[serde(default)]
    pub to: Option<String>,
}

/// Satu langkah lookup: cari baris di `table` yang `match_cols`-nya sama dengan nilai masuk, ambil `result_col`.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct LookupStep {
    /// "src" (database asal) | "tgt" (database tujuan)
    pub side: String,
    pub table: String,
    /// Langkah pertama: sebanyak kolom asal (kunci gabungan); langkah kedua: tepat 1.
    pub match_cols: Vec<String>,
    pub result_col: String,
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
    /// Langkah lookup di database asal (sudah berupa LEFT JOIN di `Prepared.from`) — untuk pemeriksaan.
    pub src_steps: Vec<SrcStep>,
    /// Langkah lookup terakhir di database tujuan: nilai sumber (kunci) diterjemahkan lewat kamus.
    pub tgt_lookup: Option<TgtLookup>,
    pub null_missing: bool,
    /// Mode ganti nilai: bahan pemeriksaan nilai asal yang belum terdaftar.
    pub vmap: Option<VMap>,
    /// Mode "kolom terisi pertama": bahan pemeriksaan baris dengan lebih dari satu kolom terisi.
    pub ff: Option<FirstFilled>,
    /// "Lebih panjang → NULL": (ekspresi sebelum dibungkus, kapasitas) untuk menghitung & menampilkan baris yang di-NULL-kan.
    pub overflow_null: Option<(String, u64)>,
}

pub struct FirstFilled {
    pub cols: Vec<String>,
    /// Kondisi "kolom terisi" per kolom asal (urutan = prioritas).
    pub filled: Vec<String>,
    /// "error" | "first"
    pub on_conflict: String,
    /// Kombinasi kolom terisi ("tgk,tgp") → kolom yang diakui.
    pub rules: HashMap<String, String>,
}

/// Bahan pemeriksaan "ganti nilai": nilai asal yang kuncinya tidak ada di `known` belum terpetakan.
pub struct VMap {
    pub src: String,
    pub key: String,
    pub known: Vec<String>,
    pub label: String,
    /// "error" | "null" | "keep"
    pub on_missing: String,
}

impl ColPlan {
    /// Ekspresi kunci lookup (tujuan) selalu biner; kolom biasa mengikuti kelas sumber.
    fn src_is_bin(&self) -> bool {
        self.tgt_lookup.is_some() || self.src_class == "bin"
    }
}

pub struct SrcStep {
    pub alias: String,
    /// Kondisi "semua nilai masuk tidak NULL" (baris dengan masukan NULL bukan "tidak ketemu").
    pub inputs_not_null: String,
    /// Nilai masuk untuk contoh di pesan temuan.
    pub inputs_display: String,
    pub label: String,
}

pub struct TgtLookup {
    /// Ekspresi kunci di sumber (sebelum nilai yang tidak ketemu di-NULL-kan).
    pub key_src: String,
    pub dict_sql: String,
    /// Derived table `(SELECT result AS __id, key AS __k FROM …)` untuk verifikasi balik.
    pub reverse_sql: String,
    pub label: String,
    pub dict: HashMap<Vec<u8>, Value>,
    pub ambiguous: HashSet<Vec<u8>>,
}

pub struct Prepared {
    /// Kunci primer tabel asal (untuk menampilkan contoh baris).
    pub pk: Vec<String>,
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
            "digits_only" => {
                class = "str".into();
                format!("REGEXP_REPLACE({e}, '[^0-9]', '')")
            }
            other => return Err(format!("Transformasi '{other}' tidak dikenal.")),
        };
    }
    Ok((e, class))
}

// --------------------------------------------------------------------------
// Kolom terisi pertama (mis. tgl_resign / tgl_pensiun / tgl_phk → exit_type + exit_date)
// --------------------------------------------------------------------------

/// Kolom dianggap "terisi" bila bukan NULL, bukan string kosong/spasi, dan bukan tanggal nol (0000-00-00).
pub fn filled_cond(c: &str) -> String {
    format!("({c} IS NOT NULL AND TRIM(CAST({c} AS CHAR)) <> '' AND CAST({c} AS CHAR) NOT LIKE '0000-00-00%')")
}

/// `CASE WHEN <kolom1 terisi> THEN … WHEN <kolom2 terisi> THEN … END`. Tanpa `value_map` hasilnya nilai kolom yang
/// terisi; dengan `value_map` (kolom asal → label) hasilnya label kolom yang terisi, mis. 'resigned'.
/// `conflict_rules` menentukan kolom yang diakui untuk kombinasi tertentu (mis. tgk+tgp terisi → akui tgp);
/// cabangnya diletakkan paling depan dan hanya cocok bila PERSIS kolom-kolom itu yang terisi.
pub fn firstfilled_sql(m: &Mapping, src: &HashMap<String, ColInfo>) -> Result<(String, String, FirstFilled), String> {
    let col = &m.target;
    if !matches!(m.on_conflict.as_str(), "" | "error" | "first") {
        return Err(format!("Kolom tujuan '{col}': pilihan bila lebih dari satu kolom terisi '{}' tidak dikenal.", m.on_conflict));
    }
    if m.sources.len() < 2 {
        return Err(format!("Kolom tujuan '{col}': pilih minimal 2 kolom asal (urutan = prioritas)."));
    }
    if !m.transforms.is_empty() {
        return Err(format!("Kolom tujuan '{col}': transformasi tidak bisa dipakai bersama pilih-kolom-terisi."));
    }
    let mut seen = HashSet::new();
    let mut classes = HashSet::new();
    for s in &m.sources {
        if !seen.insert(s.as_str()) {
            return Err(format!("Kolom tujuan '{col}': kolom asal '{s}' dipilih lebih dari sekali."));
        }
        let c = src.get(s).ok_or_else(|| format!("Kolom asal '{s}' tidak ada (dipetakan ke '{col}')."))?;
        if !matches!(c.class.as_str(), "str" | "num" | "date") {
            return Err(format!(
                "Kolom tujuan '{col}': kolom asal '{s}' bertipe {} tidak didukung (teks, angka, atau tanggal).",
                c.col_type
            ));
        }
        classes.insert(c.class.clone());
    }
    let filled: Vec<String> = m.sources.iter().map(|s| filled_cond(&q(s))).collect();
    let labels = !m.value_map.is_empty();
    if labels {
        for e in &m.value_map {
            if !m.sources.contains(&e.from) {
                return Err(format!("Kolom tujuan '{col}': label untuk kolom '{}' yang bukan kolom asal.", e.from));
            }
            if e.to.as_deref().unwrap_or("").is_empty() {
                return Err(format!("Kolom tujuan '{col}': label untuk kolom '{}' belum diisi.", e.from));
            }
        }
        if let Some(s) = m.sources.iter().find(|s| m.value_map.iter().filter(|e| &e.from == *s).count() != 1) {
            return Err(format!("Kolom tujuan '{col}': kolom '{s}' harus punya tepat satu label."));
        }
    }
    let then = |s: &str| -> String {
        if labels {
            lit(m.value_map.iter().find(|e| e.from == s).and_then(|e| e.to.as_deref()).unwrap_or(""))
        } else {
            q(s)
        }
    };
    // Aturan bentrok: kunci = nama kolom terisi, urut sesuai urutan kolom asal, dipisah koma.
    let mut rules = HashMap::new();
    let mut rule_arms = String::new();
    for r in &m.conflict_rules {
        if r.cols.len() < 2 || r.cols.iter().any(|c| !m.sources.contains(c)) {
            return Err(format!("Kolom tujuan '{col}': aturan bentrok harus berisi minimal 2 kolom asal ({}).", r.cols.join("+")));
        }
        if !r.cols.contains(&r.pick) {
            return Err(format!("Kolom tujuan '{col}': kolom yang diakui '{}' bukan bagian dari {}.", r.pick, r.cols.join("+")));
        }
        let key = m.sources.iter().filter(|s| r.cols.contains(s)).cloned().collect::<Vec<_>>().join(",");
        if rules.insert(key.clone(), r.pick.clone()).is_some() {
            return Err(format!("Kolom tujuan '{col}': aturan untuk {key} ditulis lebih dari sekali."));
        }
        let cond = m
            .sources
            .iter()
            .zip(&filled)
            .map(|(s, f)| if r.cols.contains(s) { f.clone() } else { format!("NOT {f}") })
            .collect::<Vec<_>>()
            .join(" AND ");
        rule_arms.push_str(&format!(" WHEN {cond} THEN {}", then(&r.pick)));
    }
    let arms: String = m.sources.iter().zip(&filled).map(|(s, f)| format!(" WHEN {f} THEN {}", then(s))).collect();
    let class = if labels || classes.len() != 1 { "str".to_string() } else { classes.into_iter().next().unwrap_or_default() };
    let on_conflict = if m.on_conflict.is_empty() { "error" } else { m.on_conflict.as_str() };
    Ok((
        format!("CASE{rule_arms}{arms} END"),
        class,
        FirstFilled { cols: m.sources.clone(), filled, on_conflict: on_conflict.into(), rules },
    ))
}

/// Satu kombinasi kolom yang terisi bersamaan (untuk UI: pilih kolom yang diakui).
#[derive(Debug, Clone, Serialize)]
pub struct FfConflict {
    pub target: String,
    /// Semua kolom asal pemetaan, sesuai urutan.
    pub sources: Vec<String>,
    /// Kolom yang terisi bersamaan.
    pub cols: Vec<String>,
    pub rows: u64,
    /// Contoh baris: kunci primer + nilai kolom yang terisi.
    pub examples: Vec<String>,
    /// Kolom yang diakui (dari aturan, atau kolom pertama bila "Pakai yang pertama"); None = belum diputuskan.
    pub pick: Option<String>,
}

/// Dalam snapshot sumber: kelompokkan baris yang punya lebih dari satu kolom terisi per kombinasi kolom.
pub fn check_firstfilled(src: &mut Conn, p: &Prepared, issues: &mut Vec<Issue>, tgt_table: &str) -> Result<Vec<FfConflict>, String> {
    const MAX_EXAMPLES: usize = 20;
    let mut out = Vec::new();
    for pl in &p.plans {
        let Some(ff) = &pl.ff else { continue };
        let obj = format!("{tgt_table}.{}", pl.target.name);
        let many = ff.filled.iter().map(|f| format!("({f})")).collect::<Vec<_>>().join(" + ");
        let combo = format!(
            "CONCAT_WS(',', {})",
            ff.cols.iter().zip(&ff.filled).map(|(c, f)| format!("IF({f}, {}, NULL)", lit(c))).collect::<Vec<_>>().join(", ")
        );
        let mut disp: Vec<String> = p.pk.iter().map(|k| format!("CONCAT({}, CAST({} AS CHAR))", lit(&format!("{k}=")), q(k))).collect();
        disp.extend(
            ff.cols
                .iter()
                .zip(&ff.filled)
                .map(|(c, f)| format!("IF({f}, CONCAT({}, CAST({} AS CHAR)), NULL)", lit(&format!("{c}=")), q(c))),
        );
        // `from` bisa sudah memuat WHERE filter pengguna: saring di luar derived table.
        let inner = format!("SELECT {combo} AS combo, {many} AS n, CONCAT_WS(', ', {}) AS d FROM {}", disp.join(", "), p.from);
        let groups: Vec<(String, u64)> = src
            .query(format!("SELECT x.combo, COUNT(*) FROM ({inner}) x WHERE x.n > 1 GROUP BY x.combo ORDER BY COUNT(*) DESC, x.combo"))
            .map_err(|e| format!("Pemeriksaan kolom terisi '{}' gagal: {e}", pl.target.name))?;
        for (key, rows) in groups {
            let examples: Vec<String> = src
                .query(format!("SELECT x.d FROM ({inner}) x WHERE x.n > 1 AND x.combo = {} LIMIT {MAX_EXAMPLES}", lit(&key)))
                .map_err(|e| format!("Pemeriksaan kolom terisi '{}' gagal: {e}", pl.target.name))?;
            let cols: Vec<String> = key.split(',').map(String::from).collect();
            let shown = cols.join(" + ");
            let ex = examples.iter().take(5).map(|e| format!("[{e}]")).collect::<Vec<_>>().join(", ");
            let more = if rows as usize > examples.len().min(5) { " …" } else { "" };
            let pick = ff.rules.get(&key).cloned();
            let msg = format!("{rows} baris terisi bersamaan di {shown}. Contoh: {ex}{more}");
            let pick = match (&pick, ff.on_conflict.as_str()) {
                (Some(c), _) => {
                    issues.push(Issue::new("info", "kolom-terisi", &obj, format!("{msg} → diakui {c}.")));
                    pick
                }
                (None, "first") => {
                    issues.push(Issue::new("warn", "kolom-terisi", &obj, format!("{msg} → dipakai {} (pertama pada urutan).", cols[0])));
                    Some(cols[0].clone())
                }
                _ => {
                    issues.push(Issue::new(
                        "error",
                        "kolom-terisi",
                        &obj,
                        format!("{msg}. Pilih kolom yang diakui, atau \"Pakai yang pertama\"."),
                    ));
                    None
                }
            };
            out.push(FfConflict { target: pl.target.name.clone(), sources: ff.cols.clone(), cols, rows, examples, pick });
        }
    }
    Ok(out)
}

// --------------------------------------------------------------------------
// Ganti nilai (kode lama → nilai baru tanpa tabel acuan, mis. kode agama → 'islam')
// --------------------------------------------------------------------------

/// Susun `CASE` pengganti nilai. Pencocokan memakai normalisasi yang sama dengan lookup, dihitung server.
pub fn valuemap_sql(m: &Mapping, src: &HashMap<String, ColInfo>) -> Result<(String, VMap), String> {
    let col = &m.target;
    if !matches!(m.match_mode.as_str(), "" | "loose" | "exact") {
        return Err(format!("Kolom tujuan '{col}': mode pencocokan '{}' tidak dikenal.", m.match_mode));
    }
    if !matches!(m.on_missing.as_str(), "" | "error" | "null" | "keep") {
        return Err(format!("Kolom tujuan '{col}': pilihan untuk nilai tak terdaftar '{}' tidak dikenal.", m.on_missing));
    }
    if m.sources.len() != 1 {
        return Err(format!("Kolom tujuan '{col}': ganti nilai butuh tepat 1 kolom asal."));
    }
    if !m.transforms.is_empty() {
        return Err(format!("Kolom tujuan '{col}': transformasi tidak bisa dipakai bersama ganti nilai."));
    }
    if m.value_map.is_empty() {
        return Err(format!("Kolom tujuan '{col}': isi minimal satu pasangan nilai asal → nilai tujuan."));
    }
    let c = src.get(&m.sources[0]).ok_or_else(|| format!("Kolom asal '{}' tidak ada (dipetakan ke '{col}').", m.sources[0]))?;
    if !matches!(c.class.as_str(), "str" | "num") {
        return Err(format!(
            "Kolom tujuan '{col}': ganti nilai hanya untuk kolom asal teks atau angka (kolom '{}' bertipe {}).",
            c.name, c.col_type
        ));
    }
    let loose = m.match_mode != "exact";
    let norm_rust = |s: &str| if loose { s.trim().to_lowercase() } else { s.to_string() };
    let mut seen = HashSet::new();
    for e in &m.value_map {
        if !seen.insert(norm_rust(&e.from)) {
            return Err(format!("Kolom tujuan '{col}': nilai asal '{}' terdaftar lebih dari sekali.", e.from));
        }
    }
    // Nilai kosong/spasi → NULL: tidak perlu didaftarkan dan tidak dihitung "belum terdaftar".
    let src_q = if m.empty_as_null { format!("IF(TRIM(CAST({c} AS CHAR)) = '', NULL, {c})", c = q(&c.name)) } else { q(&c.name) };
    let key = lookup_norm(&src_q, loose);
    let known: Vec<String> = m.value_map.iter().map(|e| lookup_norm(&lit(&e.from), loose)).collect();
    let arms: String = m
        .value_map
        .iter()
        .zip(&known)
        .map(|(e, k)| format!(" WHEN {k} THEN {}", e.to.as_deref().map(lit).unwrap_or_else(|| "NULL".into())))
        .collect();
    let on_missing = if m.on_missing.is_empty() { "error" } else { m.on_missing.as_str() };
    let otherwise = if on_missing == "keep" { format!("CAST({src_q} AS CHAR)") } else { "NULL".to_string() };
    let label = format!("{}.{}", c.name, m.value_map.len());
    Ok((format!("CASE {key}{arms} ELSE {otherwise} END"), VMap { src: src_q, key, known, label, on_missing: on_missing.into() }))
}

/// Dalam snapshot sumber: laporkan nilai asal yang belum terdaftar di pemetaan (beserta contoh & jumlah baris).
pub fn check_valuemaps(src: &mut Conn, p: &Prepared, issues: &mut Vec<Issue>, tgt_table: &str) -> Result<(), String> {
    for pl in &p.plans {
        let Some(vm) = &pl.vmap else { continue };
        let obj = format!("{tgt_table}.{}", pl.target.name);
        let cond = format!("x.k IS NOT NULL AND x.k NOT IN ({})", vm.known.join(", "));
        let inner = format!("SELECT {} AS d, {} AS k FROM {}", vm.src, vm.key, p.from);
        let (rows, kinds): (Option<u64>, Option<u64>) = src
            .query_first(format!("SELECT COUNT(*), COUNT(DISTINCT x.k) FROM ({inner}) x WHERE {cond}"))
            .map_err(|e| format!("Pemeriksaan ganti nilai '{}' gagal: {e}", pl.target.name))?
            .map(|(a, b): (Option<u64>, Option<u64>)| (a, b))
            .unwrap_or((None, None));
        let (rows, kinds) = (rows.unwrap_or(0), kinds.unwrap_or(0));
        if rows == 0 {
            continue;
        }
        let ex: Vec<(Option<String>, u64)> = src
            .query(format!("SELECT x.d, COUNT(*) c FROM ({inner}) x WHERE {cond} GROUP BY x.d ORDER BY c DESC, x.d LIMIT 5"))
            .map_err(|e| format!("Pemeriksaan ganti nilai '{}' gagal: {e}", pl.target.name))?;
        let shown = ex
            .iter()
            .map(|(v, c)| format!("{} ({c} baris)", show_key(v.clone().unwrap_or_default().as_bytes())))
            .collect::<Vec<_>>()
            .join(", ");
        let msg = format!("{kinds} nilai asal belum terdaftar di pemetaan ({rows} baris). Contoh: {shown}");
        match vm.on_missing.as_str() {
            "keep" => issues.push(Issue::new("warn", "ganti-nilai", &obj, format!("{msg} → dibiarkan apa adanya."))),
            "null" => issues.push(Issue::new("warn", "ganti-nilai", &obj, format!("{msg} → diisi NULL."))),
            _ => issues.push(Issue::new("error", "ganti-nilai", &obj, msg)),
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
pub struct DistinctValue {
    pub value: Option<String>,
    pub count: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct DistinctValues {
    pub values: Vec<DistinctValue>,
    /// true bila ada lebih banyak nilai berbeda daripada `limit`.
    pub truncated: bool,
}

/// Nilai berbeda sebuah kolom beserta jumlah barisnya (untuk mengisi tabel "ganti nilai"). Hanya membaca.
pub fn distinct_values(conn_id: &str, db_name: &str, table: &str, column: &str, limit: usize) -> Result<DistinctValues, String> {
    let limit = limit.clamp(1, 1000);
    let mut conn = db::pooled(&store::get(conn_id)?)?;
    if !db::columns(&mut conn, db_name, table)?.iter().any(|c| c.name == column) {
        return Err(format!("Kolom '{column}' tidak ada di {db_name}.{table}."));
    }
    let rows: Vec<Row> = conn
        .query(format!(
            // Dikelompokkan per byte (bukan per collation) agar 'K' dan 'k ' tampil terpisah; MIN() = nilai grup yang identik.
            "SELECT MIN(CAST({c} AS CHAR)) AS v, COUNT(*) AS n FROM {t} GROUP BY CAST({c} AS BINARY) ORDER BY n DESC, v LIMIT {}",
            limit + 1,
            c = q(column),
            t = fq(db_name, table)
        ))
        .map_err(db::err)?;
    let mut values: Vec<DistinctValue> =
        rows.iter().map(|r| DistinctValue { value: r.as_ref(0).and_then(db::vs), count: r.as_ref(1).map(db::vu).unwrap_or(0) }).collect();
    let truncated = values.len() > limit;
    values.truncate(limit);
    Ok(DistinctValues { values, truncated })
}

// --------------------------------------------------------------------------
// Lookup (kunci lama → id/nilai lain)
// --------------------------------------------------------------------------

/// Normalisasi nilai pencocokan, dihitung server agar sumber, kamus, dan verifikasi memakai byte yang sama.
/// Hasil biner: dibandingkan byte demi byte (tanpa aturan collation/spasi akhir).
pub fn lookup_norm(e: &str, loose: bool) -> String {
    if loose {
        format!("CAST(LOWER(TRIM(CONVERT({e} USING utf8mb4) COLLATE utf8mb4_general_ci)) AS BINARY)")
    } else {
        format!("CAST(CONVERT({e} USING utf8mb4) AS BINARY)")
    }
}

/// Kunci pencocokan dari satu atau beberapa ekspresi (kunci gabungan dipisah byte 0x1F; NULL bila ada bagian NULL).
pub fn lookup_key(exprs: &[String], loose: bool) -> String {
    match exprs {
        [one] => lookup_norm(one, loose),
        many => format!(
            "IF({}, NULL, CONCAT({}))",
            many.iter().map(|e| format!("{e} IS NULL")).collect::<Vec<_>>().join(" OR "),
            many.iter().map(|e| lookup_norm(e, loose)).collect::<Vec<_>>().join(", 0x1F, ")
        ),
    }
}

fn not_null(exprs: &[String]) -> String {
    exprs.iter().map(|e| format!("{e} IS NOT NULL")).collect::<Vec<_>>().join(" AND ")
}

/// SQL hasil penyusunan satu pemetaan lookup.
pub struct LookupSql {
    /// Ekspresi kolom di SELECT sumber: kunci biner (berakhir di tujuan) atau nilai hasil (berakhir di asal).
    pub expr: String,
    pub joins: String,
    pub src_steps: Vec<SrcStep>,
    pub tgt: Option<TgtLookup>,
}

/// Susun SQL lookup (tanpa koneksi). `n` = penghitung alias agar tiap langkah punya alias unik.
pub fn lookup_sql(m: &Mapping, n: &mut usize, src_db: &str, tgt_db: &str) -> Result<LookupSql, String> {
    let col = &m.target;
    let loose = m.match_mode != "exact";
    if !matches!(m.match_mode.as_str(), "" | "loose" | "exact") {
        return Err(format!("Kolom tujuan '{col}': mode pencocokan '{}' tidak dikenal.", m.match_mode));
    }
    if !matches!(m.on_missing.as_str(), "" | "error" | "null") {
        return Err(format!("Kolom tujuan '{col}': pilihan bila tidak ketemu '{}' tidak dikenal.", m.on_missing));
    }
    if m.lookup.is_empty() || m.lookup.len() > 2 {
        return Err(format!("Kolom tujuan '{col}': lookup butuh 1 atau 2 langkah."));
    }
    if m.sources.is_empty() {
        return Err(format!("Kolom tujuan '{col}': pilih kolom asal untuk lookup."));
    }
    if !m.transforms.is_empty() {
        return Err(format!("Kolom tujuan '{col}': transformasi tidak bisa dipakai bersama lookup (gunakan pencocokan longgar)."));
    }
    // Nilai kosong/spasi → NULL (kunci NULL = tidak dicari, bukan "tidak ketemu").
    let mut inputs: Vec<String> = m
        .sources
        .iter()
        .map(|s| if m.empty_as_null { format!("IF(TRIM(CAST({c} AS CHAR)) = '', NULL, {c})", c = q(s)) } else { q(s) })
        .collect();
    let mut uniq = HashSet::new();
    if let Some(d) = m.sources.iter().find(|s| !uniq.insert(s.as_str())) {
        return Err(format!("Kolom tujuan '{col}': kolom asal '{d}' dipilih lebih dari sekali untuk kunci lookup."));
    }
    for (i, st) in m.lookup.iter().enumerate() {
        let mut u = HashSet::new();
        if let Some(d) = st.match_cols.iter().find(|c| !c.is_empty() && !u.insert(c.as_str())) {
            return Err(format!(
                "Kolom tujuan '{col}', langkah {}: kolom pencocok '{d}' dipilih lebih dari sekali ({}). Pilih kolom yang berbeda untuk tiap bagian kunci.",
                i + 1,
                st.match_cols.join("+")
            ));
        }
    }
    let mut out = LookupSql { expr: String::new(), joins: String::new(), src_steps: vec![], tgt: None };
    for (i, st) in m.lookup.iter().enumerate() {
        let want = if i == 0 { m.sources.len() } else { 1 };
        if st.table.is_empty() || st.result_col.is_empty() || st.match_cols.len() != want || st.match_cols.iter().any(String::is_empty) {
            return Err(format!("Kolom tujuan '{col}', langkah {}: lengkapi tabel, {want} kolom pencocok, dan kolom hasil.", i + 1));
        }
        let mcols: Vec<String> = st.match_cols.iter().map(|c| q(c)).collect();
        let result = q(&st.result_col);
        match st.side.as_str() {
            "src" => {
                let alias = q(&format!("__lk{}", *n));
                *n += 1;
                out.joins.push_str(&format!(
                    " LEFT JOIN (SELECT {k} AS `__k`, MIN({result}) AS `__r`, COUNT(DISTINCT {result}) AS `__n` FROM {t} WHERE {nn} GROUP BY `__k`) AS {alias} ON {alias}.`__k` = {kin}",
                    k = lookup_key(&mcols, loose),
                    t = fq(src_db, &st.table),
                    nn = not_null(&mcols),
                    kin = lookup_key(&inputs, loose),
                ));
                out.src_steps.push(SrcStep {
                    alias: alias.clone(),
                    inputs_not_null: not_null(&inputs),
                    inputs_display: format!("CONCAT_WS(' | ', {})", inputs.join(", ")),
                    label: format!("{src_db}.{}.{}", st.table, st.match_cols.join("+")),
                });
                inputs = vec![format!("{alias}.`__r`")];
            }
            "tgt" => {
                if i + 1 != m.lookup.len() {
                    return Err(format!("Kolom tujuan '{col}': langkah di database tujuan harus menjadi langkah terakhir."));
                }
                let t = fq(tgt_db, &st.table);
                let k = lookup_key(&mcols, loose);
                out.tgt = Some(TgtLookup {
                    key_src: lookup_key(&inputs, loose),
                    dict_sql: format!("SELECT {k}, {result} FROM {t} WHERE {}", not_null(&mcols)),
                    reverse_sql: format!("(SELECT {result} AS `__id`, {k} AS `__k` FROM {t})"),
                    label: format!("{tgt_db}.{}.{}", st.table, st.match_cols.join("+")),
                    dict: HashMap::new(),
                    ambiguous: HashSet::new(),
                });
            }
            other => return Err(format!("Kolom tujuan '{col}', langkah {}: sisi '{other}' tidak dikenal (src/tgt).", i + 1)),
        }
    }
    out.expr = match &out.tgt {
        Some(t) => t.key_src.clone(),
        None => inputs.remove(0),
    };
    Ok(out)
}

/// Literal biner untuk daftar IN (aman untuk byte apa pun).
fn hex_lit(b: &[u8]) -> String {
    if b.is_empty() {
        return "''".into();
    }
    let mut s = String::with_capacity(b.len() * 2 + 3);
    s.push_str("X'");
    for x in b {
        s.push_str(&format!("{x:02X}"));
    }
    s.push('\'');
    s
}

fn show_key(b: &[u8]) -> String {
    let s = String::from_utf8_lossy(b).replace('\u{1F}', " | ");
    if s.chars().count() > 60 {
        format!("'{}…'", s.chars().take(60).collect::<String>())
    } else {
        format!("'{s}'")
    }
}

/// Ganti kunci lookup dengan hasil kamus. `lenient` (pratinjau): kunci tak dikenal → NULL.
fn translate(plans: &[ColPlan], mut vals: Vec<Value>, lenient: bool) -> Result<Vec<Value>, String> {
    for (i, pl) in plans.iter().enumerate() {
        let Some(lk) = &pl.tgt_lookup else { continue };
        let Some(v) = vals.get_mut(i) else { continue };
        let found = match v {
            Value::NULL => continue,
            Value::Bytes(b) => lk.dict.get(b.as_slice()).cloned(),
            _ => None,
        };
        match found {
            Some(x) => *v = x,
            None if lenient || pl.null_missing => *v = Value::NULL,
            None => {
                let shown = if let Value::Bytes(b) = v { show_key(b) } else { format!("{v:?}") };
                return Err(format!("Nilai lookup {shown} untuk kolom '{}' tidak ditemukan di {}.", pl.target.name, lk.label));
            }
        }
    }
    Ok(vals)
}

fn select_sql(plans: &[ColPlan], from: &str) -> String {
    format!("SELECT {} FROM {from}", plans.iter().map(|p| format!("{} AS {}", p.expr, q(&p.target.name))).collect::<Vec<_>>().join(", "))
}

/// Kolom punya index UNIQUE/PRIMARY satu kolom (syarat verifikasi balik lookup).
fn single_unique(conn: &mut Conn, db_name: &str, table: &str, col: &str) -> Result<bool, String> {
    let n: Option<u64> = conn
        .exec_first(
            "SELECT COUNT(*) FROM (SELECT INDEX_NAME FROM information_schema.STATISTICS WHERE TABLE_SCHEMA=? AND TABLE_NAME=? AND NON_UNIQUE=0 \
             GROUP BY INDEX_NAME HAVING COUNT(*)=1 AND MAX(COLUMN_NAME)=?) u",
            (db_name, table, col),
        )
        .map_err(db::err)?;
    Ok(n.unwrap_or(0) > 0)
}

/// Validasi tabel/kolom lookup terhadap server, isi kamus tujuan. Mengembalikan kelas nilai hasil.
fn prepare_lookup(m: &Mapping, ls: &mut LookupSql, spec: &TransferSpec, src: &mut Conn, tgt: &mut Conn) -> Result<String, String> {
    let mut class = String::new();
    for (i, st) in m.lookup.iter().enumerate() {
        let (conn, db_name) = if st.side == "tgt" { (&mut *tgt, &spec.tgt_db) } else { (&mut *src, &spec.src_db) };
        let cols = db::columns(conn, db_name, &st.table)?;
        if cols.is_empty() {
            return Err(format!("Kolom tujuan '{}', langkah {}: tabel {db_name}.{} tidak ada.", m.target, i + 1, st.table));
        }
        for c in st.match_cols.iter().chain(std::iter::once(&st.result_col)) {
            if !cols.iter().any(|x| &x.name == c) {
                return Err(format!("Kolom tujuan '{}', langkah {}: kolom '{c}' tidak ada di {db_name}.{}.", m.target, i + 1, st.table));
            }
        }
        class = cols.iter().find(|x| x.name == st.result_col).map(|x| x.class.clone()).unwrap_or_default();
        if st.side == "tgt" && !single_unique(conn, db_name, &st.table, &st.result_col)? {
            return Err(format!(
                "Kolom tujuan '{}': kolom hasil {}.{} harus PRIMARY KEY atau UNIQUE (satu kolom) agar hasil lookup bisa diverifikasi.",
                m.target, st.table, st.result_col
            ));
        }
    }
    if let Some(lk) = &mut ls.tgt {
        let rows: Vec<Row> = tgt.query(&lk.dict_sql).map_err(|e| format!("Gagal membaca tabel lookup {}: {e}", lk.label))?;
        for row in rows {
            let mut v = row.unwrap();
            let (Some(res), Some(Value::Bytes(key))) = (v.pop(), v.pop()) else { continue };
            match lk.dict.get(&key) {
                Some(prev) if *prev != res => {
                    lk.ambiguous.insert(key);
                }
                Some(_) => {}
                None => {
                    lk.dict.insert(key, res);
                }
            }
        }
    }
    Ok(class)
}

/// Dalam snapshot sumber: cari nilai yang tidak ketemu / cocok ke lebih dari satu baris.
/// Mode "isi NULL": kunci yang tidak ketemu di-NULL-kan di SQL sumber agar checksum tetap sebanding.
pub fn resolve_lookups(src: &mut Conn, p: &mut Prepared, issues: &mut Vec<Issue>, tgt_table: &str) -> Result<(), String> {
    const MAX_NULL_LIST: usize = 20_000;
    let from = p.from.clone();
    let mut changed = false;
    for pl in &mut p.plans {
        let obj = format!("{tgt_table}.{}", pl.target.name);
        let examples = |src: &mut Conn, cond: &str, display: &str| -> String {
            // `from` bisa sudah memuat WHERE filter pengguna: saring di luar derived table.
            let v: Vec<Option<String>> = src
                .query(format!("SELECT DISTINCT x.d FROM (SELECT {display} AS d, ({cond}) AS c FROM {from}) x WHERE x.c LIMIT 5"))
                .unwrap_or_default();
            v.into_iter().map(|x| show_key(x.unwrap_or_default().as_bytes())).collect::<Vec<_>>().join(", ")
        };
        for st in &pl.src_steps {
            let missing_cond = format!("{} AND {}.`__k` IS NULL", st.inputs_not_null, st.alias);
            let amb_cond = format!("{}.`__n` > 1", st.alias);
            let row: Option<(Option<u64>, Option<u64>)> = src
                .query_first(format!("SELECT SUM({missing_cond}), SUM({amb_cond}) FROM {from}"))
                .map_err(|e| format!("Pemeriksaan lookup {} gagal: {e}", st.label))?;
            let (missing, amb) = row.map(|(a, b)| (a.unwrap_or(0), b.unwrap_or(0))).unwrap_or((0, 0));
            if amb > 0 {
                issues.push(Issue::new(
                    "error",
                    "lookup",
                    &obj,
                    format!(
                        "{amb} baris cocok dengan lebih dari satu nilai di {} — lookup ambigu. Contoh: {}",
                        st.label,
                        examples(src, &amb_cond, &st.inputs_display)
                    ),
                ));
            }
            if missing > 0 {
                let ex = examples(src, &missing_cond, &st.inputs_display);
                if pl.null_missing {
                    issues.push(Issue::new(
                        "warn",
                        "lookup",
                        &obj,
                        format!("{missing} baris tidak ketemu di {} → diisi NULL. Contoh: {ex}", st.label),
                    ));
                } else {
                    issues.push(Issue::new("error", "lookup", &obj, format!("{missing} baris tidak ketemu di {}. Contoh: {ex}", st.label)));
                }
            }
        }
        let Some(lk) = &pl.tgt_lookup else { continue };
        let (mut missing, mut amb) = (Vec::new(), Vec::new());
        let result = src
            .exec_iter(format!("SELECT DISTINCT {} FROM {from}", lk.key_src), ())
            .map_err(|e| format!("Pemeriksaan lookup {} gagal: {e}", lk.label))?;
        for row in result {
            let row = row.map_err(|e| format!("Pemeriksaan lookup {} gagal: {e}", lk.label))?;
            if let Some(Value::Bytes(b)) = row.unwrap().pop() {
                if lk.ambiguous.contains(&b) {
                    amb.push(b);
                } else if !lk.dict.contains_key(&b) {
                    missing.push(b);
                }
            }
        }
        let ex = |v: &[Vec<u8>]| v.iter().take(5).map(|b| show_key(b)).collect::<Vec<_>>().join(", ");
        if !amb.is_empty() {
            issues.push(Issue::new(
                "error",
                "lookup",
                &obj,
                format!("{} nilai cocok dengan lebih dari satu baris di {} — lookup ambigu. Contoh: {}", amb.len(), lk.label, ex(&amb)),
            ));
        }
        if !missing.is_empty() {
            if !pl.null_missing {
                issues.push(Issue::new(
                    "error",
                    "lookup",
                    &obj,
                    format!("{} nilai berbeda tidak ditemukan di {}. Contoh: {}", missing.len(), lk.label, ex(&missing)),
                ));
            } else if missing.len() > MAX_NULL_LIST {
                issues.push(Issue::new(
                    "error",
                    "lookup",
                    &obj,
                    format!(
                        "{} nilai berbeda tidak ditemukan di {} (lebih dari {MAX_NULL_LIST}) — periksa pencocokan.",
                        missing.len(),
                        lk.label
                    ),
                ));
            } else {
                issues.push(Issue::new(
                    "warn",
                    "lookup",
                    &obj,
                    format!("{} nilai berbeda tidak ditemukan di {} → diisi NULL. Contoh: {}", missing.len(), lk.label, ex(&missing)),
                ));
                let list = missing.iter().map(|b| hex_lit(b)).collect::<Vec<_>>().join(", ");
                pl.expr = format!("IF({k} IN ({list}), NULL, {k})", k = lk.key_src);
                changed = true;
            }
        }
    }
    if changed {
        p.select_sql = select_sql(&p.plans, &p.from);
    }
    Ok(())
}

/// Ekspresi teks untuk checksum. Kelas tujuan menentukan representasi agar kedua sisi sebanding.
pub(crate) fn cs_expr(e: &str, src_is_bin: bool, tgt_class: &str) -> String {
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

pub(crate) fn checksum_select(items: &[String]) -> String {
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
    let mut joins = String::new();
    let mut lk_n = 0usize;
    for m in active {
        let tc = tgt_map.get(&m.target).ok_or_else(|| format!("Kolom tujuan '{}' tidak ada di {}.", m.target, spec.tgt_table))?;
        if !seen.insert(m.target.clone()) {
            return Err(format!("Kolom tujuan '{}' dipetakan lebih dari sekali.", m.target));
        }
        if tc.is_generated() {
            return Err(format!("Kolom tujuan '{}' adalah generated column, tidak bisa diisi.", m.target));
        }
        let mut lookup = None;
        let mut vmap = None;
        let mut ff = None;
        let (expr, src_class) = if m.mode == "firstfilled" {
            let (e, class, f) = firstfilled_sql(m, &src_map)?;
            ff = Some(f);
            (e, class)
        } else if m.mode == "valuemap" {
            if m.on_missing == "null" && !tc.nullable {
                return Err(format!(
                    "Kolom tujuan '{}' NOT NULL: pilihan 'isi NULL' untuk nilai tak terdaftar tidak bisa dipakai.",
                    m.target
                ));
            }
            if !tc.nullable && m.value_map.iter().any(|e| e.to.is_none()) {
                return Err(format!("Kolom tujuan '{}' NOT NULL: ada nilai asal yang dipetakan ke NULL.", m.target));
            }
            let (e, vm) = valuemap_sql(m, &src_map)?;
            vmap = Some(vm);
            (e, "str".to_string())
        } else if m.mode == "lookup" {
            for s in &m.sources {
                if !src_map.contains_key(s) {
                    return Err(format!("Kolom asal '{s}' tidak ada (dipetakan ke '{}').", m.target));
                }
            }
            if m.on_missing == "null" && !tc.nullable {
                return Err(format!("Kolom tujuan '{}' NOT NULL: pilihan 'isi NULL bila tidak ketemu' tidak bisa dipakai.", m.target));
            }
            let mut ls = lookup_sql(m, &mut lk_n, &spec.src_db, &spec.tgt_db)?;
            let class = prepare_lookup(m, &mut ls, spec, src, tgt)?;
            joins.push_str(&ls.joins);
            let expr = std::mem::take(&mut ls.expr);
            lookup = Some(ls);
            (expr, class)
        } else {
            build_expr(m, &src_map)?
        };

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
        let (src_steps, tgt_lookup) = match lookup {
            Some(ls) => (ls.src_steps, ls.tgt),
            None => (vec![], None),
        };
        if !matches!(m.on_overflow.as_str(), "" | "error" | "null") {
            return Err(format!("Kolom tujuan '{}': pilihan bila lebih panjang '{}' tidak dikenal.", m.target, m.on_overflow));
        }
        let mut expr = expr;
        let mut overflow_null = None;
        if m.on_overflow == "null" {
            let cap = match (tc.max_len, tc.class.as_str()) {
                (Some(c), "str" | "bin") => c,
                _ => {
                    return Err(format!(
                        "Kolom tujuan '{}' ({}) tidak berbatas panjang teks: opsi 'lebih panjang → NULL' tidak berlaku.",
                        m.target, tc.col_type
                    ))
                }
            };
            if !tc.nullable {
                return Err(format!("Kolom tujuan '{}' NOT NULL: opsi 'lebih panjang → NULL' tidak bisa dipakai.", m.target));
            }
            if tgt_lookup.is_some() {
                return Err(format!(
                    "Kolom tujuan '{}': opsi 'lebih panjang → NULL' tidak berlaku untuk lookup ke database tujuan.",
                    m.target
                ));
            }
            overflow_null = Some((expr.clone(), cap));
            expr = overflow_wrap(&expr, cap);
        }
        plans.push(ColPlan {
            target: tc.clone(),
            expr,
            src_class,
            src_steps,
            tgt_lookup,
            null_missing: m.mode == "lookup" && m.on_missing == "null",
            vmap,
            ff,
            overflow_null,
        });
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
        format!("(SELECT * FROM {base}{w} ORDER BY {order} LIMIT {}) AS s{joins}", spec.limit)
    } else {
        format!("{base} AS s{joins}{w}")
    };
    let select_sql = select_sql(&plans, &from);

    Ok(Prepared { pk, plans, issues, from, select_sql, src_engine, tgt_engine })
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

/// Bungkus ekspresi: nilai yang lebih panjang dari `cap` karakter menjadi NULL (panjang dihitung seperti di analisis).
pub fn overflow_wrap(e: &str, cap: u64) -> String {
    format!("IF(CHAR_LENGTH(CAST(({e}) AS CHAR)) > {cap}, NULL, ({e}))")
}

fn overflow_cond(e: &str, cap: u64) -> String {
    format!("CHAR_LENGTH(CAST(({e}) AS CHAR)) > {cap}")
}

/// Contoh baris yang melanggar `cond` (kondisi atas ekspresi kolom): kunci primer + nilai hasil pemetaan.
/// Hanya dipanggil bila sudah ada error, jadi satu query tambahan murah. Gagal membaca contoh tidak menggagalkan analisis.
fn error_examples(src: &mut Conn, p: &Prepared, target: &str, expr: &str, cond: &str, with_len: bool) -> String {
    const MAX: usize = 5;
    let mut parts: Vec<String> = p.pk.iter().map(|k| format!("CONCAT({}, CAST({} AS CHAR))", lit(&format!("{k}=")), q(k))).collect();
    let val = format!("CAST(({expr}) AS CHAR)");
    let len = if with_len { format!(", ' (', CHAR_LENGTH({val}), ' karakter)'") } else { String::new() };
    parts.push(format!("CONCAT({}, {val}{len})", lit(&format!("{target}="))));
    let sql = format!("SELECT CONCAT_WS(', ', {}) FROM {} WHERE {cond} LIMIT {MAX}", parts.join(", "), p.from);
    let rows: Vec<Option<String>> = src.query(sql).unwrap_or_default();
    if rows.is_empty() {
        return String::new();
    }
    format!(" Contoh: {}.", rows.into_iter().map(|r| format!("[{}]", r.unwrap_or_default())).collect::<Vec<_>>().join(", "))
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
    let cs: Vec<String> = p.plans.iter().map(|pl| cs_expr(&format!("({})", pl.expr), pl.src_is_bin(), &pl.target.class)).collect();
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
            let ex = error_examples(src, p, &tc.name, &pl.expr, &format!("({}) IS NULL", pl.expr), false);
            issues.push(Issue::new(
                "error",
                "null",
                &obj,
                format!("{nulls} baris bernilai NULL, kolom tujuan NOT NULL.{ex} Beri transformasi/default atau ubah kolom tujuan."),
            ));
        }
        // Kolom lookup ke tujuan: yang dibaca di sumber adalah kunci, bukan nilai akhir (hasilnya dari kamus).
        if pl.tgt_lookup.is_some() {
            continue;
        }
        if let Some((orig, cap)) = &pl.overflow_null {
            let cond = overflow_cond(orig, *cap);
            let n: Option<u64> = src.query_first(format!("SELECT COUNT(*) FROM {} WHERE {cond}", p.from)).unwrap_or(None);
            if n.unwrap_or(0) > 0 {
                let ex = error_examples(src, p, &tc.name, orig, &cond, true);
                issues.push(Issue::new(
                    "warn",
                    "panjang",
                    &obj,
                    format!(
                        "{} baris lebih panjang dari {} ({cap}) → diisi NULL (tidak dipotong).{ex} Perbaiki baris ini di sumber lalu migrasikan ulang kolomnya.",
                        n.unwrap_or(0),
                        tc.col_type
                    ),
                ));
            }
        }
        if let Some(cap) = tc.max_len {
            if maxlen > cap && matches!(tc.class.as_str(), "str" | "bin") {
                let cond = format!("CHAR_LENGTH(CAST(({}) AS CHAR)) > {cap}", pl.expr);
                let n: Option<u64> = src.query_first(format!("SELECT COUNT(*) FROM {} WHERE {cond}", p.from)).unwrap_or(None);
                let ex = error_examples(src, p, &tc.name, &pl.expr, &cond, true);
                issues.push(Issue::new(
                    "error",
                    "panjang",
                    &obj,
                    format!(
                        "Data terpanjang {maxlen} karakter > kapasitas {} ({cap}); {} baris melebihi.{ex} Data akan terpotong — perbaiki datanya (atau tambah transformasi), jangan sekadar memperbesar kolom tujuan.",
                        tc.col_type,
                        n.unwrap_or(0)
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
    /// Kombinasi kolom yang terisi bersamaan (mode "pilih kolom terisi pertama"), hanya pada validasi penuh.
    pub ff_conflicts: Vec<FfConflict>,
}

pub fn preflight(spec: &TransferSpec, deep: bool) -> Result<Preflight, String> {
    let sc = store::get(&spec.src_conn)?;
    let tc = store::get(&spec.tgt_conn)?;
    let mut src = db::connect(&sc, Some(&spec.src_db))?;
    let mut tgt = db::connect(&tc, Some(&spec.tgt_db))?;
    let _running = Running::new(&[(&sc, src.connection_id()), (&tc, tgt.connection_id())]);
    let mut p = prepare(spec, &mut src, &mut tgt)?;
    let mut issues = p.issues.clone();
    let has_lookup = p.plans.iter().any(|pl| pl.tgt_lookup.is_some() || !pl.src_steps.is_empty() || pl.vmap.is_some() || pl.ff.is_some());

    begin_snapshot(&mut src)?;
    let mut ff_conflicts = Vec::new();
    if deep {
        resolve_lookups(&mut src, &mut p, &mut issues, &spec.tgt_table)?;
        check_valuemaps(&mut src, &p, &mut issues, &spec.tgt_table)?;
        ff_conflicts = check_firstfilled(&mut src, &p, &mut issues, &spec.tgt_table)?;
    }
    let rows: Vec<Row> = src.query(format!("{} LIMIT 10", p.select_sql)).map_err(|e| format!("Query sumber gagal: {e}"))?;
    let sample_rows = rows
        .into_iter()
        .map(|r| translate(&p.plans, r.unwrap(), true).map(|v| v.iter().map(db::vs).collect()))
        .collect::<Result<Vec<Vec<Option<String>>>, String>>()?;
    let source_rows = if deep { Some(analyze(&mut src, &p, &mut issues, &spec.tgt_table)?.total) } else { None };
    if has_lookup && !deep {
        issues.push(Issue::new(
            "info",
            "lookup",
            &spec.tgt_table,
            "Nilai lookup/ganti nilai yang tidak ketemu atau tidak terdaftar baru diperiksa saat Validasi Penuh. Di contoh lookup, nilai tak ketemu tampil NULL.",
        ));
    }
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
        sample_rows,
        source_rows,
        target_rows,
        deep,
        src_engine: p.src_engine.clone(),
        tgt_engine: p.tgt_engine.clone(),
        issues,
        ff_conflicts,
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
    let mut p = prepare(spec, &mut src, &mut tgt)?;
    rep.issues = p.issues.clone();

    emit("analisis", 0, 0, "Menganalisis isi data sumber (snapshot konsisten)...".into());
    begin_snapshot(&mut src)?;
    resolve_lookups(&mut src, &mut p, &mut rep.issues, &spec.tgt_table)?;
    check_valuemaps(&mut src, &p, &mut rep.issues, &spec.tgt_table)?;
    check_firstfilled(&mut src, &p, &mut rep.issues, &spec.tgt_table)?;
    rep.select_sql = p.select_sql.clone();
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
            let vals = match translate(&p.plans, row.unwrap(), false) {
                Ok(v) => v,
                Err(e) => {
                    stream_err = Some(e);
                    break;
                }
            };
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

    // Kolom hasil lookup ke tujuan diverifikasi balik: id di tujuan → kunci pencocoknya, dibandingkan
    // dengan kunci yang dibaca di sumber (termasuk di checksum per baris, sehingga id tertukar terdeteksi).
    let mut joins = String::new();
    let cs: Vec<String> = p
        .plans
        .iter()
        .enumerate()
        .map(|(i, pl)| match &pl.tgt_lookup {
            Some(lk) => {
                let a = q(&format!("__lv{i}"));
                joins.push_str(&format!(" LEFT JOIN {} AS {a} ON {a}.`__id` = `t`.{}", lk.reverse_sql, q(&pl.target.name)));
                cs_expr(&format!("{a}.`__k`"), true, &pl.target.class)
            }
            None => cs_expr(&format!("`t`.{}", q(&pl.target.name)), pl.target.class == "bin", &pl.target.class),
        })
        .collect();
    let sql = format!("SELECT COUNT(*), {} FROM {} AS `t`{joins}", checksum_select(&cs), fq(&spec.tgt_db, &spec.tgt_table));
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

// --------------------------------------------------------------------------
// Pemetaan tersimpan (disimpan lokal di folder aplikasi: mappings.json)
// --------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SavedMapping {
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub src_conn: String,
    #[serde(default)]
    pub src_db: String,
    #[serde(default)]
    pub src_table: String,
    #[serde(default)]
    pub tgt_conn: String,
    #[serde(default)]
    pub tgt_db: String,
    #[serde(default)]
    pub tgt_table: String,
    #[serde(default)]
    pub where_clause: String,
    #[serde(default)]
    pub write_mode: String,
    #[serde(default)]
    pub truncate_first: bool,
    #[serde(default = "yes")]
    pub atomic: bool,
    #[serde(default = "default_batch")]
    pub batch_size: usize,
    #[serde(default)]
    pub limit: u64,
    #[serde(default)]
    pub mappings: Vec<Mapping>,
    #[serde(default)]
    pub updated: String,
}

fn mappings_file() -> std::path::PathBuf {
    store::app_dir().join("mappings.json")
}

pub fn saved_list() -> Vec<SavedMapping> {
    let mut v: Vec<SavedMapping> =
        std::fs::read_to_string(mappings_file()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    v.sort_by_key(|a| a.name.to_lowercase());
    v
}

pub fn saved_save(mut m: SavedMapping) -> Result<SavedMapping, String> {
    m.name = m.name.trim().to_string();
    if m.name.is_empty() {
        return Err("Nama pemetaan wajib diisi.".into());
    }
    m.mappings.retain(|x| !x.target.trim().is_empty() && !x.mode.trim().is_empty());
    if m.mappings.is_empty() {
        return Err("Belum ada kolom yang dipetakan.".into());
    }
    let mut all = saved_list();
    if m.id.is_empty() {
        m.id = store::new_id("map");
    }
    if all.iter().any(|x| x.id != m.id && x.name.eq_ignore_ascii_case(&m.name)) {
        return Err(format!("Sudah ada pemetaan bernama '{}'.", m.name));
    }
    m.updated = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    match all.iter_mut().find(|x| x.id == m.id) {
        Some(slot) => *slot = m.clone(),
        None => all.push(m.clone()),
    }
    let json = serde_json::to_string_pretty(&all).map_err(|e| e.to_string())?;
    store::write_private(&mappings_file(), &json)?;
    Ok(m)
}

/// Ganti nama pemetaan tersimpan tanpa menyentuh isinya (kolom, opsi, koneksi). Nama dibersihkan dari spasi tepi,
/// tidak boleh kosong, dan tidak boleh sama (tanpa peka huruf besar/kecil) dengan pemetaan lain.
pub fn saved_rename(id: &str, name: &str) -> Result<SavedMapping, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Nama pemetaan wajib diisi.".into());
    }
    if name.chars().count() > 120 {
        return Err("Nama pemetaan maksimal 120 karakter.".into());
    }
    let mut all = saved_list();
    if all.iter().any(|x| x.id != id && x.name.eq_ignore_ascii_case(name)) {
        return Err(format!("Sudah ada pemetaan bernama '{name}'."));
    }
    let slot = all.iter_mut().find(|x| x.id == id).ok_or("Pemetaan tidak ditemukan (mungkin sudah dihapus).")?;
    slot.name = name.to_string();
    slot.updated = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let renamed = slot.clone();
    let json = serde_json::to_string_pretty(&all).map_err(|e| e.to_string())?;
    store::write_private(&mappings_file(), &json)?;
    Ok(renamed)
}

pub fn saved_delete(id: &str) -> Result<(), String> {
    let mut all = saved_list();
    if !all.iter().any(|x| x.id == id) {
        return Err("Pemetaan tidak ditemukan (mungkin sudah dihapus).".into());
    }
    all.retain(|x| x.id != id);
    let json = serde_json::to_string_pretty(&all).map_err(|e| e.to_string())?;
    store::write_private(&mappings_file(), &json)
}

/// Penanda format file ekspor pemetaan.
const MAPPING_FILE_FORMAT: &str = "acidatama-db-studio/mappings";

#[derive(Debug, Serialize, Deserialize)]
struct MappingFile {
    format: String,
    #[serde(default)]
    version: u32,
    #[serde(default)]
    exported: String,
    #[serde(default)]
    mappings: Vec<SavedMapping>,
}

/// Tulis pemetaan tersimpan (berdasarkan ID; kosong = semua) ke file JSON. Mengembalikan path & jumlahnya.
pub fn saved_export(ids: &[String], path: &str) -> Result<serde_json::Value, String> {
    let path = path.trim();
    if path.is_empty() {
        return Err("Path file ekspor wajib diisi.".into());
    }
    let mut p = std::path::PathBuf::from(path);
    if p.extension().is_none() {
        p.set_extension("json");
    }
    // ID koneksi ikut disimpan; di Mac lain ID yang tidak dikenal diabaikan dan koneksi aktif yang dipakai.
    let picked: Vec<SavedMapping> = saved_list().into_iter().filter(|x| ids.is_empty() || ids.contains(&x.id)).collect();
    if picked.is_empty() {
        return Err("Tidak ada pemetaan tersimpan yang dipilih untuk diekspor.".into());
    }
    let file = MappingFile {
        format: MAPPING_FILE_FORMAT.into(),
        version: 1,
        exported: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        mappings: picked,
    };
    let json = serde_json::to_string_pretty(&file).map_err(|e| e.to_string())?;
    std::fs::write(&p, json).map_err(|e| format!("Gagal menulis {}: {e}", p.display()))?;
    Ok(serde_json::json!({ "path": p.to_string_lossy(), "count": file.mappings.len() }))
}

/// Baca file pemetaan (hasil ekspor, array, atau satu objek) lalu tambahkan ke daftar tersimpan.
/// Setiap pemetaan mendapat ID baru; nama yang sudah dipakai diberi akhiran " (impor)", " (impor 2)", ….
pub fn saved_import(path: &str) -> Result<serde_json::Value, String> {
    let path = path.trim();
    if path.is_empty() {
        return Err("Pilih file pemetaan yang akan diimpor.".into());
    }
    let text = std::fs::read_to_string(path).map_err(|e| format!("Gagal membaca {path}: {e}"))?;
    let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| format!("File bukan JSON yang valid: {e}"))?;
    let items: Vec<SavedMapping> = if v.get("format").is_some() {
        let f: MappingFile = serde_json::from_value(v).map_err(|e| format!("Format file pemetaan tidak dikenali: {e}"))?;
        if f.format != MAPPING_FILE_FORMAT {
            return Err(format!("Format file '{}' bukan file pemetaan ACIDATAMA DB STUDIO.", f.format));
        }
        f.mappings
    } else if v.is_array() {
        serde_json::from_value(v).map_err(|e| format!("Format file pemetaan tidak dikenali: {e}"))?
    } else {
        vec![serde_json::from_value(v).map_err(|e| format!("Format file pemetaan tidak dikenali: {e}"))?]
    };
    let mut all = saved_list();
    let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let (mut added, mut renamed, mut skipped) = (Vec::new(), 0usize, 0usize);
    for mut m in items {
        m.name = m.name.trim().to_string();
        m.mappings.retain(|x| !x.target.trim().is_empty() && !x.mode.trim().is_empty());
        if m.name.is_empty() || m.mappings.is_empty() {
            skipped += 1;
            continue;
        }
        let taken = |n: &str, all: &[SavedMapping]| all.iter().any(|x| x.name.eq_ignore_ascii_case(n));
        if taken(&m.name, &all) {
            let base = m.name.clone();
            let mut i = 1;
            m.name = format!("{base} (impor)");
            while taken(&m.name, &all) {
                i += 1;
                m.name = format!("{base} (impor {i})");
            }
            renamed += 1;
        }
        m.id = store::new_id("map");
        m.updated = now.clone();
        added.push(m.name.clone());
        all.push(m);
    }
    if added.is_empty() {
        return Err("Tidak ada pemetaan valid di file ini (butuh nama dan minimal satu kolom dipetakan).".into());
    }
    let json = serde_json::to_string_pretty(&all).map_err(|e| e.to_string())?;
    store::write_private(&mappings_file(), &json)?;
    Ok(serde_json::json!({ "added": added, "renamed": renamed, "skipped": skipped }))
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
            ..Default::default()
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
        let map = Mapping { target: "x".into(), mode: "column".into(), sources: vec!["nope".into()], ..Default::default() };
        assert!(build_expr(&map, &m).is_err());
    }

    fn step(side: &str, table: &str, m: &[&str], r: &str) -> LookupStep {
        LookupStep { side: side.into(), table: table.into(), match_cols: m.iter().map(|s| s.to_string()).collect(), result_col: r.into() }
    }

    fn lk(sources: &[&str], steps: Vec<LookupStep>) -> Mapping {
        Mapping {
            target: "kota_id".into(),
            mode: "lookup".into(),
            sources: sources.iter().map(|s| s.to_string()).collect(),
            lookup: steps,
            ..Default::default()
        }
    }

    #[test]
    fn lookup_norm_and_key() {
        assert_eq!(lookup_norm("`a`", true), "CAST(LOWER(TRIM(CONVERT(`a` USING utf8mb4) COLLATE utf8mb4_general_ci)) AS BINARY)");
        assert_eq!(lookup_norm("`a`", false), "CAST(CONVERT(`a` USING utf8mb4) AS BINARY)");
        let k = lookup_key(&["`a`".into(), "`b`".into()], false);
        assert_eq!(
            k,
            "IF(`a` IS NULL OR `b` IS NULL, NULL, CONCAT(CAST(CONVERT(`a` USING utf8mb4) AS BINARY), 0x1F, CAST(CONVERT(`b` USING utf8mb4) AS BINARY)))"
        );
        assert_eq!(hex_lit(b"Ab"), "X'4162'");
        assert_eq!(hex_lit(b""), "''");
        assert_eq!(show_key(b"a\x1Fb"), "'a | b'");
    }

    #[test]
    fn lookup_target_single_step() {
        let mut n = 0;
        let ls = lookup_sql(&lk(&["kota"], vec![step("tgt", "kotas", &["nama"], "id")]), &mut n, "legacy", "app").unwrap();
        assert!(ls.joins.is_empty() && ls.src_steps.is_empty() && n == 0);
        let t = ls.tgt.unwrap();
        assert_eq!(ls.expr, lookup_norm("`kota`", true));
        assert_eq!(t.dict_sql, format!("SELECT {}, `id` FROM `app`.`kotas` WHERE `nama` IS NOT NULL", lookup_norm("`nama`", true)));
        assert_eq!(t.reverse_sql, format!("(SELECT `id` AS `__id`, {} AS `__k` FROM `app`.`kotas`)", lookup_norm("`nama`", true)));
    }

    #[test]
    fn lookup_chain_source_then_target() {
        let mut n = 3;
        let mut m =
            lk(&["kota_id_lama"], vec![step("src", "kota_lama", &["id_lama"], "keterangan"), step("tgt", "kotas", &["nama"], "id")]);
        m.match_mode = "exact".into();
        let ls = lookup_sql(&m, &mut n, "legacy", "app").unwrap();
        assert_eq!(n, 4);
        assert!(ls.joins.starts_with(" LEFT JOIN (SELECT CAST(CONVERT(`id_lama` USING utf8mb4) AS BINARY) AS `__k`, MIN(`keterangan`) AS `__r`, COUNT(DISTINCT `keterangan`) AS `__n` FROM `legacy`.`kota_lama` WHERE `id_lama` IS NOT NULL GROUP BY `__k`) AS `__lk3` ON `__lk3`.`__k` = CAST(CONVERT(`kota_id_lama` USING utf8mb4) AS BINARY)"), "{}", ls.joins);
        // Langkah tujuan memakai hasil langkah asal sebagai kunci.
        assert_eq!(ls.expr, "CAST(CONVERT(`__lk3`.`__r` USING utf8mb4) AS BINARY)");
        assert_eq!(ls.src_steps[0].inputs_not_null, "`kota_id_lama` IS NOT NULL");

        // Rantai yang berakhir di asal: nilai hasil langsung dipakai.
        let ls = lookup_sql(&lk(&["kode"], vec![step("src", "kota", &["kode"], "keterangan")]), &mut n, "legacy", "app").unwrap();
        assert!(ls.tgt.is_none());
        assert_eq!(ls.expr, "`__lk4`.`__r`");
    }

    #[test]
    fn lookup_rules_rejected() {
        let mut n = 0;
        let bad = |m: Mapping, n: &mut usize| lookup_sql(&m, n, "s", "t").err().unwrap_or_default();
        assert!(bad(lk(&["a"], vec![]), &mut n).contains("1 atau 2 langkah"));
        let three = vec![step("src", "x", &["a"], "b"), step("src", "y", &["b"], "c"), step("tgt", "z", &["c"], "id")];
        assert!(bad(lk(&["a"], three), &mut n).contains("1 atau 2 langkah"));
        let tgt_first = vec![step("tgt", "x", &["a"], "b"), step("src", "y", &["b"], "c")];
        assert!(bad(lk(&["a"], tgt_first), &mut n).contains("langkah terakhir"));
        assert!(bad(lk(&["a", "b"], vec![step("tgt", "x", &["a"], "id")]), &mut n).contains("2 kolom pencocok"));
        let second_multi = vec![step("src", "x", &["a"], "b"), step("tgt", "y", &["b", "c"], "id")];
        assert!(bad(lk(&["a"], second_multi), &mut n).contains("1 kolom pencocok"));
        assert!(bad(lk(&["a"], vec![step("lain", "x", &["a"], "id")]), &mut n).contains("sisi"));
        let mut tf = lk(&["a"], vec![step("tgt", "x", &["a"], "id")]);
        tf.transforms = vec!["trim".into()];
        assert!(bad(tf, &mut n).contains("transformasi"));
        let mut mm = lk(&["a"], vec![step("tgt", "x", &["a"], "id")]);
        mm.on_missing = "abaikan".into();
        assert!(bad(mm, &mut n).contains("tidak ketemu"));
    }

    #[test]
    fn translate_uses_dictionary() {
        let mut t = lookup_sql(&lk(&["kota"], vec![step("tgt", "kotas", &["nama"], "id")]), &mut 0, "s", "t").unwrap().tgt.unwrap();
        t.dict.insert(b"jakarta".to_vec(), Value::Bytes(b"1".to_vec()));
        let mk = |null_missing: bool, t: TgtLookup| ColPlan {
            target: col("kota_id", "num"),
            expr: String::new(),
            src_class: "num".into(),
            src_steps: vec![],
            tgt_lookup: Some(t),
            null_missing,
            vmap: None,
            ff: None,
            overflow_null: None,
        };
        let plans = vec![ColPlan { tgt_lookup: None, ..mk(false, t) }, {
            let mut t2 = lookup_sql(&lk(&["kota"], vec![step("tgt", "kotas", &["nama"], "id")]), &mut 0, "s", "t").unwrap().tgt.unwrap();
            t2.dict.insert(b"jakarta".to_vec(), Value::Bytes(b"1".to_vec()));
            mk(false, t2)
        }];
        let row = |k: &[u8]| vec![Value::Bytes(b"x".to_vec()), Value::Bytes(k.to_vec())];
        assert_eq!(translate(&plans, row(b"jakarta"), false).unwrap()[1], Value::Bytes(b"1".to_vec()));
        assert_eq!(translate(&plans, row(b"jakarta"), false).unwrap()[0], Value::Bytes(b"x".to_vec()), "kolom biasa tidak diubah");
        assert!(translate(&plans, row(b"bandung"), false).unwrap_err().contains("'bandung'"));
        assert_eq!(translate(&plans, row(b"bandung"), true).unwrap()[1], Value::NULL, "pratinjau: tidak ketemu → NULL");
        assert_eq!(translate(&plans, vec![Value::NULL, Value::NULL], false).unwrap()[1], Value::NULL);
    }
    fn vm(sources: &[&str], pairs: &[(&str, Option<&str>)]) -> Mapping {
        Mapping {
            target: "religion".into(),
            mode: "valuemap".into(),
            sources: sources.iter().map(|s| s.to_string()).collect(),
            value_map: pairs.iter().map(|(f, t)| ValueMapEntry { from: f.to_string(), to: t.map(String::from) }).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn valuemap_case_expression() {
        let mut src = HashMap::new();
        src.insert("agama".to_string(), col("agama", "str"));
        src.insert("foto".to_string(), col("foto", "bin"));
        let (e, v) = valuemap_sql(&vm(&["agama"], &[("1", Some("islam")), ("2", Some("kristen")), ("9", None)]), &src).unwrap();
        let n = |lit_: &str| lookup_norm(lit_, true);
        assert_eq!(
            e,
            format!(
                "CASE {} WHEN {} THEN 'islam' WHEN {} THEN 'kristen' WHEN {} THEN NULL ELSE NULL END",
                n("`agama`"),
                n("'1'"),
                n("'2'"),
                n("'9'")
            )
        );
        assert_eq!((v.on_missing.as_str(), v.known.len()), ("error", 3));

        // "keep": nilai tak terdaftar dibiarkan apa adanya; "exact" tanpa normalisasi huruf.
        let mut m = vm(&["agama"], &[("I", Some("islam"))]);
        m.on_missing = "keep".into();
        m.match_mode = "exact".into();
        let (e, _) = valuemap_sql(&m, &src).unwrap();
        assert_eq!(
            e,
            format!(
                "CASE {} WHEN {} THEN 'islam' ELSE CAST(`agama` AS CHAR) END",
                lookup_norm("`agama`", false),
                lookup_norm("'I'", false)
            )
        );

        // Tanda kutip di nilai tujuan di-escape.
        let (e, _) = valuemap_sql(&vm(&["agama"], &[("x", Some("o'brien"))]), &src).unwrap();
        assert!(e.contains("THEN 'o''brien'"), "{e}");
    }

    #[test]
    fn valuemap_rules_rejected() {
        let mut src = HashMap::new();
        src.insert("agama".to_string(), col("agama", "str"));
        src.insert("foto".to_string(), col("foto", "bin"));
        let bad = |m: Mapping| valuemap_sql(&m, &src).err().unwrap_or_default();
        assert!(bad(vm(&["agama", "foto"], &[("1", Some("a"))])).contains("tepat 1 kolom asal"));
        assert!(bad(vm(&[], &[("1", Some("a"))])).contains("tepat 1 kolom asal"));
        assert!(bad(vm(&["agama"], &[])).contains("minimal satu pasangan"));
        assert!(bad(vm(&["nope"], &[("1", Some("a"))])).contains("tidak ada"));
        assert!(bad(vm(&["foto"], &[("1", Some("a"))])).contains("teks atau angka"));
        // 'A ' dan 'a' sama bila spasi tepi & huruf diabaikan.
        assert!(bad(vm(&["agama"], &[("A ", Some("x")), ("a", Some("y"))])).contains("lebih dari sekali"));
        let mut exact = vm(&["agama"], &[("A ", Some("x")), ("a", Some("y"))]);
        exact.match_mode = "exact".into();
        assert!(valuemap_sql(&exact, &src).is_ok(), "mode persis membedakan");
        let mut tf = vm(&["agama"], &[("1", Some("a"))]);
        tf.transforms = vec!["trim".into()];
        assert!(bad(tf).contains("transformasi"));
        let mut om = vm(&["agama"], &[("1", Some("a"))]);
        om.on_missing = "abaikan".into();
        assert!(bad(om).contains("tidak dikenal"));
    }
    fn ff(sources: &[&str], labels: &[(&str, &str)]) -> Mapping {
        Mapping {
            target: "exit_type".into(),
            mode: "firstfilled".into(),
            sources: sources.iter().map(|s| s.to_string()).collect(),
            value_map: labels.iter().map(|(f, t)| ValueMapEntry { from: f.to_string(), to: Some(t.to_string()) }).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn firstfilled_expression_value_and_label() {
        let mut src = HashMap::new();
        for c in ["tgk", "tgp", "tph"] {
            src.insert(c.to_string(), col(c, "date"));
        }
        src.insert("ket".to_string(), col("ket", "str"));
        let f = |c: &str| filled_cond(&format!("`{c}`"));
        assert_eq!(f("tgk"), "(`tgk` IS NOT NULL AND TRIM(CAST(`tgk` AS CHAR)) <> '' AND CAST(`tgk` AS CHAR) NOT LIKE '0000-00-00%')");

        // Nilai kolom yang terisi (exit_date): kelas mengikuti kolom asal bila seragam.
        let (e, class, info) = firstfilled_sql(&ff(&["tgk", "tgp", "tph"], &[]), &src).unwrap();
        assert_eq!(e, format!("CASE WHEN {} THEN `tgk` WHEN {} THEN `tgp` WHEN {} THEN `tph` END", f("tgk"), f("tgp"), f("tph")));
        assert_eq!((class.as_str(), info.on_conflict.as_str(), info.filled.len()), ("date", "error", 3));

        // Label kolom yang terisi (exit_type).
        let labels = [("tgk", "resigned"), ("tgp", "retired"), ("tph", "terminated")];
        let (e, class, _) = firstfilled_sql(&ff(&["tgk", "tgp", "tph"], &labels), &src).unwrap();
        assert_eq!(
            e,
            format!("CASE WHEN {} THEN 'resigned' WHEN {} THEN 'retired' WHEN {} THEN 'terminated' END", f("tgk"), f("tgp"), f("tph"))
        );
        assert_eq!(class, "str");
        // Kelas campuran → str.
        assert_eq!(firstfilled_sql(&ff(&["tgk", "ket"], &[]), &src).unwrap().1, "str");
    }

    #[test]
    fn firstfilled_rules_rejected() {
        let mut src = HashMap::new();
        for c in ["tgk", "tgp"] {
            src.insert(c.to_string(), col(c, "date"));
        }
        src.insert("foto".to_string(), col("foto", "bin"));
        let bad = |m: Mapping| firstfilled_sql(&m, &src).err().unwrap_or_default();
        assert!(bad(ff(&["tgk"], &[])).contains("minimal 2 kolom"));
        assert!(bad(ff(&["tgk", "tgk"], &[])).contains("lebih dari sekali"));
        assert!(bad(ff(&["tgk", "nope"], &[])).contains("tidak ada"));
        assert!(bad(ff(&["tgk", "foto"], &[])).contains("tidak didukung"));
        assert!(bad(ff(&["tgk", "tgp"], &[("tgk", "a")])).contains("tepat satu label"));
        assert!(bad(ff(&["tgk", "tgp"], &[("tgk", "a"), ("tgp", "")])).contains("belum diisi"));
        assert!(bad(ff(&["tgk", "tgp"], &[("tgk", "a"), ("tgp", "b"), ("zzz", "c")])).contains("bukan kolom asal"));
        let mut tf = ff(&["tgk", "tgp"], &[]);
        tf.transforms = vec!["trim".into()];
        assert!(bad(tf).contains("transformasi"));
        let mut oc = ff(&["tgk", "tgp"], &[]);
        oc.on_conflict = "terserah".into();
        assert!(bad(oc).contains("tidak dikenal"));
    }
    #[test]
    fn firstfilled_conflict_rules() {
        let mut src = HashMap::new();
        for c in ["tgk", "tgp", "tph"] {
            src.insert(c.to_string(), col(c, "date"));
        }
        let f = |c: &str| filled_cond(&format!("`{c}`"));
        let mut m = ff(&["tgk", "tgp", "tph"], &[("tgk", "resigned"), ("tgp", "retired"), ("tph", "terminated")]);
        // Kolom aturan ditulis dalam urutan apa pun; kuncinya mengikuti urutan kolom asal.
        m.conflict_rules = vec![ConflictRule { cols: vec!["tgp".into(), "tgk".into()], pick: "tgp".into() }];
        let (e, _, info) = firstfilled_sql(&m, &src).unwrap();
        assert!(
            e.starts_with(&format!(
                "CASE WHEN {} AND {} AND NOT {} THEN 'retired' WHEN {} THEN 'resigned'",
                f("tgk"),
                f("tgp"),
                f("tph"),
                f("tgk")
            )),
            "{e}"
        );
        assert_eq!(info.rules.get("tgk,tgp").map(String::as_str), Some("tgp"));

        let bad = |rules: Vec<ConflictRule>| {
            let mut m = ff(&["tgk", "tgp", "tph"], &[]);
            m.conflict_rules = rules;
            firstfilled_sql(&m, &src).err().unwrap_or_default()
        };
        let r = |cols: &[&str], pick: &str| ConflictRule { cols: cols.iter().map(|s| s.to_string()).collect(), pick: pick.into() };
        assert!(bad(vec![r(&["tgk"], "tgk")]).contains("minimal 2"));
        assert!(bad(vec![r(&["tgk", "zzz"], "tgk")]).contains("minimal 2"));
        assert!(bad(vec![r(&["tgk", "tgp"], "tph")]).contains("bukan bagian"));
        assert!(bad(vec![r(&["tgk", "tgp"], "tgk"), r(&["tgp", "tgk"], "tgp")]).contains("lebih dari sekali"));
    }

    #[test]
    fn lookup_empty_as_null() {
        let mut m = lk(&["kota"], vec![step("tgt", "kotas", &["nama"], "id")]);
        m.empty_as_null = true;
        let ls = lookup_sql(&m, &mut 0, "s", "t").unwrap();
        assert_eq!(ls.expr, lookup_norm("IF(TRIM(CAST(`kota` AS CHAR)) = '', NULL, `kota`)", true));
    }

    #[test]
    fn valuemap_empty_digits_and_duplicate_keys() {
        let mut src = HashMap::new();
        src.insert("agama".to_string(), col("agama", "str"));
        let mut m = vm(&["agama"], &[("I", Some("islam"))]);
        m.empty_as_null = true;
        let (e, v) = valuemap_sql(&m, &src).unwrap();
        let eff = "IF(TRIM(CAST(`agama` AS CHAR)) = '', NULL, `agama`)";
        assert!(e.starts_with(&format!("CASE {} WHEN", lookup_norm(eff, true))), "{e}");
        assert_eq!(v.src, eff);

        let mut s2 = HashMap::new();
        s2.insert("ktp".to_string(), col("ktp", "str"));
        let t = Mapping {
            target: "ktp_number".into(),
            mode: "column".into(),
            sources: vec!["ktp".into()],
            transforms: vec!["digits_only".into()],
            ..Default::default()
        };
        assert_eq!(build_expr(&t, &s2).unwrap().0, "REGEXP_REPLACE(`ktp`, '[^0-9]', '')");

        let dup = lk(&["a", "b"], vec![step("tgt", "departments", &["code", "code"], "id")]);
        assert!(lookup_sql(&dup, &mut 0, "s", "t").err().unwrap_or_default().contains("'code' dipilih lebih dari sekali"));
        let dup_src = lk(&["a", "a"], vec![step("tgt", "departments", &["x", "y"], "id")]);
        assert!(lookup_sql(&dup_src, &mut 0, "s", "t").err().unwrap_or_default().contains("kolom asal 'a'"));
    }

    #[test]
    fn overflow_null_wrap() {
        assert_eq!(overflow_wrap("`ktp`", 16), "IF(CHAR_LENGTH(CAST((`ktp`) AS CHAR)) > 16, NULL, (`ktp`))");
        assert_eq!(overflow_cond("`ktp`", 16), "CHAR_LENGTH(CAST((`ktp`) AS CHAR)) > 16");
    }

    #[test]
    fn saved_mappings_crud_and_validation() {
        let _ = std::fs::remove_file(mappings_file());
        assert!(saved_save(SavedMapping::default()).unwrap_err().contains("Nama pemetaan wajib"));
        assert!(saved_save(SavedMapping { name: "Kosong".into(), ..Default::default() }).unwrap_err().contains("Belum ada kolom"));
        let m1 = saved_save(SavedMapping {
            name: "  Pelanggan -> Customer  ".into(),
            src_db: "legacy".into(),
            src_table: "pelanggan".into(),
            tgt_db: "app".into(),
            tgt_table: "customer".into(),
            where_clause: "saldo > 0".into(),
            write_mode: "UPSERT".into(),
            mappings: vec![
                Mapping {
                    target: "full_name".into(),
                    mode: "concat".into(),
                    sources: vec!["nama_depan".into(), "nama_belakang".into()],
                    separator: " ".into(),
                    ..Default::default()
                },
                Mapping { target: "unmapped".into(), mode: String::new(), ..Default::default() },
            ],
            ..Default::default()
        })
        .unwrap();
        assert_eq!(m1.name, "Pelanggan -> Customer");
        assert!(!m1.id.is_empty());
        assert_eq!(m1.mappings.len(), 1, "kolom tanpa mode dibersihkan");

        // Nama duplikat (tidak peka huruf besar/kecil) ditolak untuk ID berbeda.
        let dup = saved_save(SavedMapping { name: "pelanggan -> customer".into(), mappings: m1.mappings.clone(), ..Default::default() });
        assert!(dup.unwrap_err().contains("Sudah ada pemetaan"));

        // Ganti nama: isi tidak berubah; nama dipangkas; kosong, bentrok (tak peka huruf), dan ID asing ditolak.
        let mk = |name: &str| SavedMapping { name: name.into(), mappings: m1.mappings.clone(), ..Default::default() };
        let other = saved_save(mk("Pemetaan Lain")).unwrap();
        let r = saved_rename(&m1.id, "  Nama Baru  ").unwrap();
        assert_eq!((r.id.as_str(), r.name.as_str()), (m1.id.as_str(), "Nama Baru"));
        assert_eq!(saved_list().iter().find(|x| x.id == m1.id).unwrap().mappings.len(), m1.mappings.len());
        assert!(saved_rename(&m1.id, "   ").unwrap_err().contains("wajib diisi"));
        assert!(saved_rename(&m1.id, "pemetaan LAIN").unwrap_err().contains("Sudah ada pemetaan"));
        assert!(saved_rename(&m1.id, &"x".repeat(121)).unwrap_err().contains("maksimal 120"));
        assert!(saved_rename("tidak-ada", "Apa Saja").unwrap_err().contains("tidak ditemukan"));
        assert!(saved_rename(&m1.id, "Nama Baru").is_ok(), "nama sendiri boleh disimpan ulang");
        assert!(saved_delete("tidak-ada").unwrap_err().contains("tidak ditemukan"));
        saved_delete(&other.id).unwrap();
        saved_rename(&m1.id, &m1.name).unwrap();

        // Update dengan ID yang sama berhasil.
        let mut upd = m1.clone();
        upd.where_clause = "saldo >= 100".into();
        let m1b = saved_save(upd).unwrap();
        assert_eq!(m1b.id, m1.id);
        let list = saved_list();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].where_clause, "saldo >= 100");

        // Ekspor → impor: ID baru, nama bentrok diberi akhiran, isi kolom sama.
        let dir = std::env::temp_dir().join(format!("ads-map-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("pemetaan");
        let ex = saved_export(&[], file.to_str().unwrap()).unwrap();
        assert_eq!(ex["count"], 1);
        let json_path = ex["path"].as_str().unwrap().to_string();
        assert!(json_path.ends_with("pemetaan.json"), "ekstensi .json ditambahkan");
        assert!(saved_export(&["tidak-ada".into()], file.to_str().unwrap()).is_err());
        let im = saved_import(&json_path).unwrap();
        assert_eq!(im["renamed"], 1);
        assert_eq!(im["added"][0], "Pelanggan -> Customer (impor)");
        let im2 = saved_import(&json_path).unwrap();
        assert_eq!(im2["added"][0], "Pelanggan -> Customer (impor 2)");
        let list = saved_list();
        assert_eq!(list.len(), 3);
        let ids: std::collections::HashSet<_> = list.iter().map(|x| x.id.clone()).collect();
        assert_eq!(ids.len(), 3, "setiap impor mendapat ID baru");
        assert!(list.iter().all(|x| x.mappings.len() == 1 && x.where_clause == "saldo >= 100"));

        // Satu objek (tanpa pembungkus) juga diterima; file tanpa pemetaan valid ditolak; format asing ditolak.
        let single = dir.join("satu.json");
        std::fs::write(&single, serde_json::to_string(&list[0]).unwrap().replace(&list[0].name, "Tunggal")).unwrap();
        assert_eq!(saved_import(single.to_str().unwrap()).unwrap()["added"][0], "Tunggal");
        std::fs::write(&single, r#"[{"name":"Kosong","mappings":[]}]"#).unwrap();
        assert!(saved_import(single.to_str().unwrap()).unwrap_err().contains("Tidak ada pemetaan valid"));
        std::fs::write(&single, r#"{"format":"lain","mappings":[]}"#).unwrap();
        assert!(saved_import(single.to_str().unwrap()).unwrap_err().contains("bukan file pemetaan"));
        assert!(saved_import(dir.join("tidak-ada.json").to_str().unwrap()).is_err());
        let _ = std::fs::remove_dir_all(&dir);
        for x in saved_list() {
            if x.id != m1.id {
                saved_delete(&x.id).unwrap();
            }
        }

        saved_delete(&m1.id).unwrap();
        assert!(saved_list().is_empty());
    }
}
