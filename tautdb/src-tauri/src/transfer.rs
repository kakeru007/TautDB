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
    /// "column" | "concat" | "constant" | "null" | "expr" | "lookup" | "valuemap" | "firstfilled"
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub sources: Vec<String>,
    #[serde(default)]
    pub separator: String,
    #[serde(default)]
    pub constant: String,
    /// Mode "expr": ekspresi SQL kustom untuk mengisi kolom tujuan (mis. `COALESCE(NULLIF(tg2, '0000-00-00'), tgl)`).
    #[serde(default)]
    pub expr: String,
    /// Diterapkan berurutan: trim, null_if_empty, zero_date_null, upper, lower, strip_html, digits_only,
    /// mmyyyy_to_yyyymm, yyyymm_to_mmyyyy, bool_to_01, truncate_len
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
    /// Lewati (tidak migrasikan) baris sumber yang akan gagal di kolom ini: lookup tidak ketemu, nilai tak terdaftar,
    /// terlalu panjang, NULL di kolom NOT NULL, tanggal 0000, bukan angka, atau bentrok kolom terisi tanpa aturan.
    /// Eksekusi tetap butuh `TransferSpec.confirm_skip`.
    #[serde(default)]
    pub skip_bad: bool,
    /// Nilai pengganti bila hasil pemetaan bernilai NULL (atau untuk kolom tujuan tanggal: kosong / `0000-00-00`).
    #[serde(default)]
    pub if_null: Option<String>,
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

fn default_join_kind() -> String {
    "LEFT".into()
}

/// Kondisi pencocokan satu pasang kolom pada JOIN sumber.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct JoinOn {
    /// Kolom dari tabel utama (atau tabel join sebelumnya dengan format `alias.kolom`).
    pub left: String,
    /// Kolom di tabel yang di-JOIN.
    pub right: String,
}

/// Penggabungan tabel tambahan di database asal (`LEFT JOIN` / `INNER JOIN`).
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct SourceJoin {
    /// "LEFT" (default: seluruh baris tabel utama tetap terbawa) | "INNER"
    #[serde(default = "default_join_kind")]
    pub kind: String,
    pub table: String,
    pub alias: String,
    #[serde(default)]
    pub on: Vec<JoinOn>,
    /// Cocokkan tanpa peka spasi tepi & huruf besar/kecil.
    #[serde(default)]
    pub loose: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferSpec {
    pub src_conn: String,
    pub src_db: String,
    pub src_table: String,
    #[serde(default)]
    pub joins: Vec<SourceJoin>,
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
    /// Wajib true bila ada baris yang akan dilewati karena opsi `skip_bad` (konfirmasi eksplisit dari pengguna).
    #[serde(default)]
    pub confirm_skip: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Issue {
    /// "error" | "warn" | "info"
    pub level: String,
    pub category: String,
    pub object: String,
    pub message: String,
    /// Kolom tujuan terkait (untuk tombol "Ke kolom ini" & aksi perbaikan di UI).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub target: String,
    /// Jumlah baris yang terdampak, bila diketahui.
    #[serde(skip_serializing_if = "is_zero")]
    pub rows: u64,
    /// Aksi perbaikan 1 klik yang aman untuk temuan ini (diterjemahkan UI menjadi perubahan pemetaan).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub fixes: Vec<Fix>,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Fix {
    pub id: String,
    pub label: String,
}

impl Issue {
    pub fn new(level: &str, category: &str, object: &str, message: impl Into<String>) -> Self {
        Issue {
            level: level.into(),
            category: category.into(),
            object: object.into(),
            message: message.into(),
            target: String::new(),
            rows: 0,
            fixes: vec![],
        }
    }

    /// Lengkapi temuan dengan kolom tujuan, jumlah baris terdampak, dan aksi perbaikan.
    pub fn with(mut self, target: &str, rows: u64, fixes: Vec<Fix>) -> Self {
        self.target = target.into();
        self.rows = rows;
        self.fixes = fixes;
        self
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
    /// "Potong sesuai panjang kolom": (ekspresi sebelum dibungkus, kapasitas) untuk menghitung & menampilkan baris yang dipotong.
    pub overflow_trunc: Option<(String, u64)>,
    /// "Isi nilai pengganti bila NULL/kosong": (ekspresi sebelum dibungkus, nilai pengganti) untuk laporan peringatan.
    pub if_null: Option<(String, String)>,
    /// Mode pemetaan ("column", "concat", "lookup", …) — menentukan aksi perbaikan yang masuk akal.
    pub mode: String,
    /// Pencocokan persis (lookup/ganti nilai).
    pub exact: bool,
    /// Opsi "lewati baris bermasalah".
    pub skip_bad: bool,
    /// Kunci lookup tujuan yang tidak ketemu (diisi `resolve_lookups` bila `skip_bad`).
    pub skip_keys: Vec<Vec<u8>>,
    /// Ekspresi nilai asal untuk contoh baris (kolom asal, bukan kunci ternormalisasi).
    pub display: String,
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

impl FirstFilled {
    /// Jumlah kolom yang terisi pada satu baris.
    fn many(&self) -> String {
        self.filled.iter().map(|f| format!("({f})")).collect::<Vec<_>>().join(" + ")
    }

    /// Nama kolom-kolom yang terisi, dipisah koma, sesuai urutan kolom asal (kunci aturan bentrok).
    fn combo(&self) -> String {
        format!(
            "CONCAT_WS(',', {})",
            self.cols.iter().zip(&self.filled).map(|(c, f)| format!("IF({f}, {}, NULL)", lit(c))).collect::<Vec<_>>().join(", ")
        )
    }

    /// Baris dengan lebih dari satu kolom terisi yang belum punya aturan (dan tidak "pakai yang pertama").
    fn unresolved_cond(&self) -> Option<String> {
        if self.on_conflict == "first" {
            return None;
        }
        let keys: Vec<String> = self.rules.keys().map(|k| lit(k)).collect();
        Some(if keys.is_empty() {
            format!("({}) > 1", self.many())
        } else {
            format!("({}) > 1 AND {} NOT IN ({})", self.many(), self.combo(), keys.join(", "))
        })
    }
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
    /// `from` sudah memuat klausa WHERE di tingkat teratas (filter pengguna atau filter "lewati baris").
    pub has_where: bool,
    /// true bila sumber memakai JOIN (kolom tabel utama di-qualify dengan alias `s`).
    pub qualify_base: bool,
    pub has_joins: bool,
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

const FORBIDDEN_SQL_WORDS: &[&str] = &[
    "SELECT",
    "UNION",
    "WITH",
    "INSERT",
    "UPDATE",
    "DELETE",
    "DROP",
    "ALTER",
    "CREATE",
    "TRUNCATE",
    "INTO",
    "OUTFILE",
    "DUMPFILE",
    "LOAD_FILE",
    "SLEEP",
    "BENCHMARK",
    "CALL",
    "EXECUTE",
    "PREPARE",
    "DEALLOCATE",
    "GRANT",
    "REVOKE",
    "LOCK",
    "UNLOCK",
    "KILL",
    "SHUTDOWN",
    "FLUSH",
    "RESET",
    "PURGE",
    "SHOW",
    "USE",
    "HANDLER",
    "RENAME",
    "BEGIN",
    "COMMIT",
    "ROLLBACK",
    "SAVEPOINT",
    "START",
    "STOP",
    "SET",
];

/// Validasi ekspresi SQL kustom agar tetap berupa ekspresi nilai (bukan subquery/statement/komentar) dan kurung/kutip seimbang.
pub fn validate_sql_expr(expr: &str, target: &str) -> Result<String, String> {
    let s = expr.trim();
    if s.is_empty() {
        return Err(tr!("Kolom tujuan '{target}': ekspresi SQL belum diisi.", "Target column '{target}': the SQL expression is empty."));
    }
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    let mut quote: Option<char> = None;
    let mut depth = 0usize;
    while i < chars.len() {
        let c = chars[i];
        if let Some(qch) = quote {
            if qch != '`' && c == '\\' && i + 1 < chars.len() {
                i += 2;
                continue;
            }
            if c == qch {
                if i + 1 < chars.len() && chars[i + 1] == qch {
                    i += 2;
                    continue;
                }
                quote = None;
            }
            i += 1;
            continue;
        }
        match c {
            '\'' | '"' | '`' => {
                quote = Some(c);
                i += 1;
            }
            ';' => {
                return Err(tr!(
                    "Kolom tujuan '{target}': ekspresi SQL tidak boleh mengandung ';'.",
                    "Target column '{target}': the SQL expression must not contain ';'."
                ))
            }
            '#' => {
                return Err(tr!(
                    "Kolom tujuan '{target}': ekspresi SQL tidak boleh mengandung komentar SQL.",
                    "Target column '{target}': the SQL expression must not contain SQL comments."
                ))
            }
            '-' if i + 1 < chars.len() && chars[i + 1] == '-' => {
                return Err(tr!(
                    "Kolom tujuan '{target}': ekspresi SQL tidak boleh mengandung komentar SQL.",
                    "Target column '{target}': the SQL expression must not contain SQL comments."
                ));
            }
            '/' if i + 1 < chars.len() && chars[i + 1] == '*' => {
                return Err(tr!(
                    "Kolom tujuan '{target}': ekspresi SQL tidak boleh mengandung komentar SQL.",
                    "Target column '{target}': the SQL expression must not contain SQL comments."
                ));
            }
            '*' if i + 1 < chars.len() && chars[i + 1] == '/' => {
                return Err(tr!(
                    "Kolom tujuan '{target}': ekspresi SQL tidak boleh mengandung komentar SQL.",
                    "Target column '{target}': the SQL expression must not contain SQL comments."
                ));
            }
            '(' => {
                depth += 1;
                i += 1;
            }
            ')' => {
                if depth == 0 {
                    return Err(tr!(
                        "Kolom tujuan '{target}': tanda kurung ')' berlebih pada ekspresi SQL.",
                        "Target column '{target}': extra closing parenthesis ')' in the SQL expression."
                    ));
                }
                depth -= 1;
                i += 1;
            }
            c if c.is_ascii_alphabetic() || c == '_' => {
                let start = i;
                while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                    i += 1;
                }
                let word: String = chars[start..i].iter().collect::<String>().to_ascii_uppercase();
                if FORBIDDEN_SQL_WORDS.contains(&word.as_str()) {
                    return Err(tr!(
                        "Kolom tujuan '{target}': ekspresi SQL tidak boleh memakai kata kunci '{word}'.",
                        "Target column '{target}': the SQL expression must not use the keyword '{word}'."
                    ));
                }
            }
            _ => i += 1,
        }
    }
    if quote.is_some() {
        return Err(tr!(
            "Kolom tujuan '{target}': tanda kutip atau backtick pada ekspresi SQL belum ditutup.",
            "Target column '{target}': an unclosed quote or backtick in the SQL expression."
        ));
    }
    if depth != 0 {
        return Err(tr!(
            "Kolom tujuan '{target}': tanda kurung '(' dan ')' pada ekspresi SQL tidak seimbang.",
            "Target column '{target}': unbalanced '(' and ')' in the SQL expression."
        ));
    }
    Ok(s.to_string())
}

/// Format rujukan kolom SQL yang aman: `alias.kolom` → `` `alias`.`kolom` ``,
/// sedangkan kolom polos di-qualify sebagai `` `s`.`kolom` `` bila `qualify_base` aktif.
pub fn col_ref(name: &str, qualify_base: bool) -> String {
    if let Some((alias, col)) = name.split_once('.') {
        format!("{}.{}", q(alias), q(col))
    } else if qualify_base {
        format!("{}.{}", q("s"), q(name))
    } else {
        q(name)
    }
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

/// Susun klausa `LEFT JOIN` / `INNER JOIN` pada database sumber sekaligus perluas `src_map` dengan `alias.kolom`.
pub fn build_source_joins_sql(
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
            let lsql = col_ref(l, true);
            let rsql = format!("{}.{}", q(alias), q(r));
            if j.loose {
                conds.push(format!("LOWER(TRIM(CAST({lsql} AS CHAR))) = LOWER(TRIM(CAST({rsql} AS CHAR)))"));
            } else {
                conds.push(format!("{lsql} = {rsql}"));
            }
        }
        sql.push_str(&format!(" {kind} JOIN {} AS {} ON {}", fq(src_db, table), q(alias), conds.join(" AND ")));
        for c in cols {
            let mut jc = c.clone();
            let full = format!("{alias}.{}", c.name);
            jc.name = full.clone();
            src_map.insert(full, jc);
        }
    }
    Ok((sql, src_map))
}

fn build_expr_with(m: &Mapping, src: &HashMap<String, ColInfo>, qualify_base: bool) -> Result<(String, String), String> {
    let need = |name: &str| -> Result<&ColInfo, String> {
        src.get(name).ok_or_else(|| {
            tr!("Kolom asal '{name}' tidak ada (dipetakan ke '{}').", "Source column '{name}' does not exist (mapped to '{}').", m.target)
        })
    };
    let (mut e, mut class) = match m.mode.as_str() {
        "column" | "" => {
            let name = m
                .sources
                .first()
                .ok_or_else(|| tr!("Kolom tujuan '{}': pilih 1 kolom asal.", "Target column '{}': choose 1 source column.", m.target))?;
            let c = need(name)?;
            (col_ref(&c.name, qualify_base), c.class.clone())
        }
        "concat" => {
            if m.sources.is_empty() {
                return Err(tr!(
                    "Kolom tujuan '{}': pilih minimal 1 kolom asal untuk digabung.",
                    "Target column '{}': choose at least 1 source column to concatenate.",
                    m.target
                ));
            }
            let parts: Result<Vec<String>, String> = m.sources.iter().map(|s| need(s).map(|c| col_ref(&c.name, qualify_base))).collect();
            (format!("CONCAT_WS({}, {})", lit(&m.separator), parts?.join(", ")), "str".to_string())
        }
        "constant" => (lit(&m.constant), "str".to_string()),
        "null" => ("NULL".to_string(), "null".to_string()),
        "expr" => {
            let raw = validate_sql_expr(&m.expr, &m.target)?;
            (format!("({raw})"), "expr".to_string())
        }
        other => return Err(tr!("Mode pemetaan '{other}' tidak dikenal.", "Unknown mapping mode '{other}'.")),
    };
    apply_transforms(&mut e, &mut class, &m.transforms)?;
    Ok((e, class))
}

#[cfg_attr(not(test), allow(dead_code))]
fn build_expr(m: &Mapping, src: &HashMap<String, ColInfo>) -> Result<(String, String), String> {
    build_expr_with(m, src, false)
}

fn apply_transforms(e: &mut String, class: &mut String, transforms: &[String]) -> Result<(), String> {
    for t in transforms {
        *e = match t.as_str() {
            "trim" => {
                *class = "str".into();
                format!("TRIM({e})")
            }
            "null_if_empty" => format!("NULLIF({e}, '')"),
            "zero_date_null" => format!("IF(CAST({e} AS CHAR) LIKE '0000-00-00%', NULL, {e})"),
            "upper" => {
                *class = "str".into();
                format!("UPPER({e})")
            }
            "lower" => {
                *class = "str".into();
                format!("LOWER({e})")
            }
            "strip_html" => {
                *class = "str".into();
                format!("REGEXP_REPLACE({e}, '<[^>]*>', '')")
            }
            "digits_only" => {
                *class = "str".into();
                format!("REGEXP_REPLACE({e}, '[^0-9]', '')")
            }
            "mmyyyy_to_yyyymm" => {
                *class = "str".into();
                let s = format!("TRIM(CAST({e} AS CHAR))");
                format!("IF(CHAR_LENGTH({s}) = 6, CONCAT(RIGHT({s}, 4), LEFT({s}, 2)), {e})")
            }
            "yyyymm_to_mmyyyy" => {
                *class = "str".into();
                let s = format!("TRIM(CAST({e} AS CHAR))");
                format!("IF(CHAR_LENGTH({s}) = 6, CONCAT(RIGHT({s}, 2), LEFT({s}, 4)), {e})")
            }
            "bool_to_01" => {
                *class = "str".into();
                let s = format!("LOWER(TRIM(CAST(({e}) AS CHAR)))");
                format!(
                    "CASE WHEN ({e}) IS NULL THEN NULL WHEN {s} IN ('1', 'y', 'ya', 'yes', 'true', 't') THEN 1 WHEN {s} IN ('0', 'n', 'tidak', 'tdk', 'no', 'false', 'f') THEN 0 ELSE ({e}) END"
                )
            }
            // Pemotongan berdasarkan kapasitas kolom tujuan dilakukan pada tahap prepare() setelah panjang kolom diketahui.
            "truncate_len" => e.clone(),
            other => return Err(tr!("Transformasi '{other}' tidak dikenal.", "Unknown transform '{other}'.")),
        };
    }
    Ok(())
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
    firstfilled_sql_with(m, src, false)
}

pub fn firstfilled_sql_with(
    m: &Mapping,
    src: &HashMap<String, ColInfo>,
    qualify_base: bool,
) -> Result<(String, String, FirstFilled), String> {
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
    let mut seen = HashSet::new();
    let mut classes = HashSet::new();
    for s in &m.sources {
        if !seen.insert(s.as_str()) {
            return Err(tr!(
                "Kolom tujuan '{col}': kolom asal '{s}' dipilih lebih dari sekali.",
                "Target column '{col}': source column '{s}' is selected more than once."
            ));
        }
        let c = src.get(s).ok_or_else(|| {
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
    }
    let filled: Vec<String> = m.sources.iter().map(|s| filled_cond(&col_ref(s, qualify_base))).collect();
    let labels = !m.value_map.is_empty();
    if labels {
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
    }
    let then = |s: &str| -> String {
        if labels {
            lit(m.value_map.iter().find(|e| e.from == s).and_then(|e| e.to.as_deref()).unwrap_or(""))
        } else {
            col_ref(s, qualify_base)
        }
    };
    // Aturan bentrok: kunci = nama kolom terisi, urut sesuai urutan kolom asal, dipisah koma.
    let mut rules = HashMap::new();
    let mut rule_arms = String::new();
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
        let many = ff.many();
        let combo = ff.combo();
        let mut disp: Vec<String> =
            p.pk.iter().map(|k| format!("CONCAT({}, CAST({} AS CHAR))", lit(&format!("{k}=")), col_ref(k, p.qualify_base))).collect();
        disp.extend(
            ff.cols
                .iter()
                .zip(&ff.filled)
                .map(|(c, f)| format!("IF({f}, CONCAT({}, CAST({} AS CHAR)), NULL)", lit(&format!("{c}=")), col_ref(c, p.qualify_base))),
        );
        // `from` bisa sudah memuat WHERE filter pengguna: saring di luar derived table.
        let inner = format!("SELECT {combo} AS combo, {many} AS n, CONCAT_WS(', ', {}) AS d FROM {}", disp.join(", "), p.from);
        let groups: Vec<(String, u64)> = src
            .query(format!("SELECT x.combo, COUNT(*) FROM ({inner}) x WHERE x.n > 1 GROUP BY x.combo ORDER BY COUNT(*) DESC, x.combo"))
            .map_err(|e| tr!("Pemeriksaan kolom terisi '{}' gagal: {e}", "Filled-column check '{}' failed: {e}", pl.target.name))?;
        for (key, rows) in groups {
            let examples: Vec<String> = src
                .query(format!("SELECT x.d FROM ({inner}) x WHERE x.n > 1 AND x.combo = {} LIMIT {MAX_EXAMPLES}", lit(&key)))
                .map_err(|e| tr!("Pemeriksaan kolom terisi '{}' gagal: {e}", "Filled-column check '{}' failed: {e}", pl.target.name))?;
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
                            .with(&pl.target.name, rows, fixes_for("kolom-terisi", pl)),
                        );
                    }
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
    valuemap_sql_with(m, src, false)
}

pub fn valuemap_sql_with(m: &Mapping, src: &HashMap<String, ColInfo>, qualify_base: bool) -> Result<(String, VMap), String> {
    let col = &m.target;
    if !matches!(m.match_mode.as_str(), "" | "loose" | "exact") {
        return Err(tr!(
            "Kolom tujuan '{col}': mode pencocokan '{}' tidak dikenal.",
            "Target column '{col}': unknown match mode '{}'.",
            m.match_mode
        ));
    }
    if !matches!(m.on_missing.as_str(), "" | "error" | "null" | "keep") {
        return Err(tr!(
            "Kolom tujuan '{col}': pilihan untuk nilai tak terdaftar '{}' tidak dikenal.",
            "Target column '{col}': unknown option for unmapped values '{}'.",
            m.on_missing
        ));
    }
    if m.sources.len() != 1 {
        return Err(tr!(
            "Kolom tujuan '{col}': ganti nilai butuh tepat 1 kolom asal.",
            "Target column '{col}': a value map needs exactly 1 source column."
        ));
    }
    if !m.transforms.is_empty() {
        return Err(tr!(
            "Kolom tujuan '{col}': transformasi tidak bisa dipakai bersama ganti nilai.",
            "Target column '{col}': transforms cannot be combined with a value map."
        ));
    }
    if m.value_map.is_empty() {
        return Err(tr!(
            "Kolom tujuan '{col}': isi minimal satu pasangan nilai asal → nilai tujuan.",
            "Target column '{col}': add at least one source value → target value pair."
        ));
    }
    let c = src.get(&m.sources[0]).ok_or_else(|| {
        tr!("Kolom asal '{}' tidak ada (dipetakan ke '{col}').", "Source column '{}' does not exist (mapped to '{col}').", m.sources[0])
    })?;
    if !matches!(c.class.as_str(), "str" | "num") {
        return Err(tr!(
            "Kolom tujuan '{col}': ganti nilai hanya untuk kolom asal teks atau angka (kolom '{}' bertipe {}).",
            "Target column '{col}': value maps only work on text or numeric source columns (column '{}' is {}).",
            c.name,
            c.col_type
        ));
    }
    let loose = m.match_mode != "exact";
    let norm_rust = |s: &str| if loose { s.trim().to_lowercase() } else { s.to_string() };
    let mut seen = HashSet::new();
    for e in &m.value_map {
        if !seen.insert(norm_rust(&e.from)) {
            return Err(tr!(
                "Kolom tujuan '{col}': nilai asal '{}' terdaftar lebih dari sekali.",
                "Target column '{col}': source value '{}' is listed more than once.",
                e.from
            ));
        }
    }
    // Nilai kosong/spasi → NULL: tidak perlu didaftarkan dan tidak dihitung "belum terdaftar".
    let raw_col = col_ref(&c.name, qualify_base);
    let src_q = if m.empty_as_null { format!("IF(TRIM(CAST({raw_col} AS CHAR)) = '', NULL, {raw_col})") } else { raw_col };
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
        if pl.skip_bad && vm.on_missing == "error" {
            continue; // baris dengan nilai tak terdaftar dilewati — dilaporkan oleh apply_skips
        }
        let obj = format!("{tgt_table}.{}", pl.target.name);
        let cond = format!("x.k IS NOT NULL AND x.k NOT IN ({})", vm.known.join(", "));
        let inner = format!("SELECT {} AS d, {} AS k FROM {}", vm.src, vm.key, p.from);
        let (rows, kinds): (Option<u64>, Option<u64>) = src
            .query_first(format!("SELECT COUNT(*), COUNT(DISTINCT x.k) FROM ({inner}) x WHERE {cond}"))
            .map_err(|e| tr!("Pemeriksaan ganti nilai '{}' gagal: {e}", "Value map check '{}' failed: {e}", pl.target.name))?
            .map(|(a, b): (Option<u64>, Option<u64>)| (a, b))
            .unwrap_or((None, None));
        let (rows, kinds) = (rows.unwrap_or(0), kinds.unwrap_or(0));
        if rows == 0 {
            continue;
        }
        let ex: Vec<(Option<String>, u64)> = src
            .query(format!("SELECT x.d, COUNT(*) c FROM ({inner}) x WHERE {cond} GROUP BY x.d ORDER BY c DESC, x.d LIMIT 5"))
            .map_err(|e| tr!("Pemeriksaan ganti nilai '{}' gagal: {e}", "Value map check '{}' failed: {e}", pl.target.name))?;
        let shown = ex
            .iter()
            .map(|(v, c)| tr!("{} ({c} baris)", "{} ({c} rows)", show_key(v.clone().unwrap_or_default().as_bytes())))
            .collect::<Vec<_>>()
            .join(", ");
        let msg = tr!(
            "{kinds} nilai asal belum terdaftar di pemetaan ({rows} baris). Contoh: {shown}",
            "{kinds} source values are not listed in the map ({rows} rows). Example: {shown}"
        );
        match vm.on_missing.as_str() {
            "keep" => issues.push(Issue::new("warn", "ganti-nilai", &obj, tr!("{msg} → dibiarkan apa adanya.", "{msg} → kept as is."))),
            "null" => issues.push(Issue::new("warn", "ganti-nilai", &obj, tr!("{msg} → diisi NULL.", "{msg} → set to NULL."))),
            _ => issues.push(Issue::new("error", "ganti-nilai", &obj, msg).with(&pl.target.name, rows, fixes_for("ganti-nilai", pl))),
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
    let c = store::get(conn_id)?;
    match c.engine_kind() {
        crate::driver::Engine::Postgres => return crate::driver::pg::distinct_values(&c, db_name, table, column, limit),
        crate::driver::Engine::Sqlite => return crate::driver::sqlite::distinct_values(&c, db_name, table, column, limit),
        crate::driver::Engine::MariaDb | crate::driver::Engine::MySql => {}
    }
    let mut conn = db::pooled(&c)?;
    if !db::columns(&mut conn, db_name, table)?.iter().any(|c| c.name == column) {
        return Err(tr!("Kolom '{column}' tidak ada di {db_name}.{table}.", "Column '{column}' does not exist in {db_name}.{table}."));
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
    lookup_sql_with(m, n, src_db, tgt_db, false)
}

pub fn lookup_sql_with(m: &Mapping, n: &mut usize, src_db: &str, tgt_db: &str, qualify_base: bool) -> Result<LookupSql, String> {
    let col = &m.target;
    let loose = m.match_mode != "exact";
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
        return Err(tr!("Kolom tujuan '{col}': lookup butuh 1 atau 2 langkah.", "Target column '{col}': lookup needs 1 or 2 steps."));
    }
    if m.sources.is_empty() {
        return Err(tr!(
            "Kolom tujuan '{col}': pilih kolom asal untuk lookup.",
            "Target column '{col}': choose a source column for the lookup."
        ));
    }
    // Nilai kosong/spasi → NULL (kunci NULL = tidak dicari, bukan "tidak ketemu"), lalu terapkan transformasi (mis. MMYYYY → YYYYMM).
    let mut inputs = Vec::with_capacity(m.sources.len());
    for s in &m.sources {
        let cr = col_ref(s, qualify_base);
        let mut e = if m.empty_as_null { format!("IF(TRIM(CAST({cr} AS CHAR)) = '', NULL, {cr})") } else { cr };
        let mut cls = "str".to_string();
        apply_transforms(&mut e, &mut cls, &m.transforms)?;
        inputs.push(e);
    }
    let mut uniq = HashSet::new();
    if let Some(d) = m.sources.iter().find(|s| !uniq.insert(s.as_str())) {
        return Err(tr!(
            "Kolom tujuan '{col}': kolom asal '{d}' dipilih lebih dari sekali untuk kunci lookup.",
            "Target column '{col}': source column '{d}' is selected more than once for the lookup key."
        ));
    }
    for (i, st) in m.lookup.iter().enumerate() {
        let mut u = HashSet::new();
        if let Some(d) = st.match_cols.iter().find(|c| !c.is_empty() && !u.insert(c.as_str())) {
            return Err(tr!(
                "Kolom tujuan '{col}', langkah {}: kolom pencocok '{d}' dipilih lebih dari sekali ({}). Pilih kolom yang berbeda untuk tiap bagian kunci.", "Target column '{col}', step {}: match column '{d}' is selected more than once ({}). Choose a different column for each part of the key.",
                i + 1,
                st.match_cols.join("+")
            ));
        }
    }
    let mut out = LookupSql { expr: String::new(), joins: String::new(), src_steps: vec![], tgt: None };
    for (i, st) in m.lookup.iter().enumerate() {
        let want = if i == 0 { m.sources.len() } else { 1 };
        if st.table.is_empty() || st.result_col.is_empty() || st.match_cols.len() != want || st.match_cols.iter().any(String::is_empty) {
            return Err(tr!(
                "Kolom tujuan '{col}', langkah {}: lengkapi tabel, {want} kolom pencocok, dan kolom hasil.",
                "Target column '{col}', step {}: fill in the table, {want} match columns, and the result column.",
                i + 1
            ));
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
                    return Err(tr!(
                        "Kolom tujuan '{col}': langkah di database tujuan harus menjadi langkah terakhir.",
                        "Target column '{col}': a step in the target database must be the last step."
                    ));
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
            other => {
                return Err(tr!(
                    "Kolom tujuan '{col}', langkah {}: sisi '{other}' tidak dikenal (src/tgt).",
                    "Target column '{col}', step {}: unknown side '{other}' (src/tgt).",
                    i + 1
                ))
            }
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

pub(crate) fn show_key(b: &[u8]) -> String {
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
                return Err(tr!(
                    "Nilai lookup {shown} untuk kolom '{}' tidak ditemukan di {}.",
                    "Lookup value {shown} for column '{}' was not found in {}.",
                    pl.target.name,
                    lk.label
                ));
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
            return Err(tr!(
                "Kolom tujuan '{}', langkah {}: tabel {db_name}.{} tidak ada.",
                "Target column '{}', step {}: table {db_name}.{} does not exist.",
                m.target,
                i + 1,
                st.table
            ));
        }
        for c in st.match_cols.iter().chain(std::iter::once(&st.result_col)) {
            if !cols.iter().any(|x| &x.name == c) {
                return Err(tr!(
                    "Kolom tujuan '{}', langkah {}: kolom '{c}' tidak ada di {db_name}.{}.",
                    "Target column '{}', step {}: column '{c}' does not exist in {db_name}.{}.",
                    m.target,
                    i + 1,
                    st.table
                ));
            }
        }
        class = cols.iter().find(|x| x.name == st.result_col).map(|x| x.class.clone()).unwrap_or_default();
        if st.side == "tgt" && !single_unique(conn, db_name, &st.table, &st.result_col)? {
            return Err(tr!(
                "Kolom tujuan '{}': kolom hasil {}.{} harus PRIMARY KEY atau UNIQUE (satu kolom) agar hasil lookup bisa diverifikasi.", "Target column '{}': result column {}.{} must be a PRIMARY KEY or UNIQUE (single column) so lookup results can be verified.",
                m.target, st.table, st.result_col
            ));
        }
    }
    if let Some(lk) = &mut ls.tgt {
        let rows: Vec<Row> = tgt
            .query(&lk.dict_sql)
            .map_err(|e| tr!("Gagal membaca tabel lookup {}: {e}", "Failed to read lookup table {}: {e}", lk.label))?;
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
/// Opsi "lewati baris": kunci yang tidak ketemu disimpan di `skip_keys`; barisnya dikeluarkan oleh `apply_skips`.
pub fn resolve_lookups(src: &mut Conn, p: &mut Prepared, issues: &mut Vec<Issue>, tgt_table: &str) -> Result<(), String> {
    const MAX_NULL_LIST: usize = 20_000;
    let from = p.from.clone();
    let has_where = p.has_where;
    let p_has_where = |_: &str| has_where;
    let mut changed = false;
    for pl in &mut p.plans {
        let obj = format!("{tgt_table}.{}", pl.target.name);
        let target = pl.target.name.clone();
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
                .map_err(|e| tr!("Pemeriksaan lookup {} gagal: {e}", "Lookup check {} failed: {e}", st.label))?;
            let (missing, amb) = row.map(|(a, b)| (a.unwrap_or(0), b.unwrap_or(0))).unwrap_or((0, 0));
            if amb > 0 {
                issues.push(
                    Issue::new(
                        "error",
                        "lookup",
                        &obj,
                        tr!(
                            "{amb} baris cocok dengan lebih dari satu nilai di {} — lookup ambigu. Contoh: {}",
                            "{amb} rows match more than one value in {} — ambiguous lookup. Example: {}",
                            st.label,
                            examples(src, &amb_cond, &st.inputs_display)
                        ),
                    )
                    .with(&target, amb, fixes_for("lookup-ambigu", pl)),
                );
            }
            if missing > 0 && !pl.skip_bad {
                let ex = examples(src, &missing_cond, &st.inputs_display);
                if pl.null_missing {
                    issues.push(Issue::new(
                        "warn",
                        "lookup",
                        &obj,
                        tr!(
                            "{missing} baris tidak ketemu di {} → diisi NULL. Contoh: {ex}",
                            "{missing} rows not found in {} → set to NULL. Example: {ex}",
                            st.label
                        ),
                    ));
                } else {
                    issues.push(
                        Issue::new(
                            "error",
                            "lookup",
                            &obj,
                            tr!(
                                "{missing} baris tidak ketemu di {}. Contoh: {ex}",
                                "{missing} rows not found in {}. Example: {ex}",
                                st.label
                            ),
                        )
                        .with(&target, missing, fixes_for("lookup", pl)),
                    );
                }
            }
        }
        let Some(lk) = &pl.tgt_lookup else { continue };
        let (label, key_src) = (lk.label.clone(), lk.key_src.clone());
        let (mut missing, mut amb) = (Vec::new(), Vec::new());
        let result = src
            .exec_iter(format!("SELECT DISTINCT {key_src} FROM {from}"), ())
            .map_err(|e| tr!("Pemeriksaan lookup {label} gagal: {e}", "Lookup check {label} failed: {e}"))?;
        for row in result {
            let row = row.map_err(|e| tr!("Pemeriksaan lookup {label} gagal: {e}", "Lookup check {label} failed: {e}"))?;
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
            issues.push(
                Issue::new(
                    "error",
                    "lookup",
                    &obj,
                    tr!(
                        "{} nilai cocok dengan lebih dari satu baris di {label} — lookup ambigu. Contoh: {}",
                        "{} values match more than one row in {label} — ambiguous lookup. Example: {}",
                        amb.len(),
                        ex(&amb)
                    ),
                )
                .with(&target, 0, fixes_for("lookup-ambigu", pl)),
            );
        }
        if missing.is_empty() {
            continue;
        }
        if missing.len() > MAX_NULL_LIST {
            issues.push(
                Issue::new(
                    "error",
                    "lookup",
                    &obj,
                    tr!(
                        "{} nilai berbeda tidak ditemukan di {label} (lebih dari {MAX_NULL_LIST}) — periksa pencocokan.",
                        "{} distinct values not found in {label} (more than {MAX_NULL_LIST}) — check the matching.",
                        missing.len()
                    ),
                )
                .with(&target, 0, vec![]),
            );
            continue;
        }
        let list = missing.iter().map(|b| hex_lit(b)).collect::<Vec<_>>().join(", ");
        if pl.skip_bad {
            pl.skip_keys = missing; // barisnya dikeluarkan & dilaporkan oleh apply_skips
            continue;
        }
        let rows: Option<u64> = src
            .query_first(format!(
                "SELECT COUNT(*) FROM {from} {} ({key_src} IN ({list}))",
                if p_has_where(&from) { "AND" } else { "WHERE" }
            ))
            .unwrap_or(None);
        let rows = rows.unwrap_or(0);
        if !pl.null_missing {
            let mut fixes = fixes_for("lookup", pl);
            if missing.iter().any(|b| looks_like_mmyyyy(b)) {
                fixes.insert(0, fix("mmyyyy_to_yyyymm"));
            } else if missing.iter().any(|b| looks_like_yyyymm(b)) {
                fixes.insert(0, fix("yyyymm_to_mmyyyy"));
            }
            issues.push(
                Issue::new(
                    "error",
                    "lookup",
                    &obj,
                    tr!(
                        "{} nilai berbeda tidak ditemukan di {label} ({rows} baris). Contoh: {}",
                        "{} distinct values not found in {label} ({rows} rows). Example: {}",
                        missing.len(),
                        ex(&missing)
                    ),
                )
                .with(&target, rows, fixes),
            );
        } else {
            issues.push(Issue::new(
                "warn",
                "lookup",
                &obj,
                tr!(
                    "{} nilai berbeda tidak ditemukan di {label} ({rows} baris) → diisi NULL. Contoh: {}",
                    "{} distinct values not found in {label} ({rows} rows) → set to NULL. Example: {}",
                    missing.len(),
                    ex(&missing)
                ),
            ));
            pl.expr = format!("IF({key_src} IN ({list}), NULL, {key_src})");
            changed = true;
        }
    }
    if changed {
        p.select_sql = select_sql(&p.plans, &p.from);
    }
    Ok(())
}

// --------------------------------------------------------------------------
// Bantuan perbaikan: aksi 1 klik per temuan & "lewati baris bermasalah"
// --------------------------------------------------------------------------

/// Deteksi kode periode 6 digit `MMYYYY` (mis. `032025`, `012008`) agar tombol Perbaiki bisa menawarkan konversi ke `YYYYMM`.
pub(crate) fn looks_like_mmyyyy(b: &[u8]) -> bool {
    if b.len() != 6 || !b.iter().all(|c| c.is_ascii_digit()) {
        return false;
    }
    let mm = (b[0] - b'0') * 10 + (b[1] - b'0');
    let yy = (b[2] - b'0') * 10 + (b[3] - b'0');
    (1..=12).contains(&mm) && (19..=21).contains(&yy)
}

pub(crate) fn looks_like_yyyymm(b: &[u8]) -> bool {
    if b.len() != 6 || !b.iter().all(|c| c.is_ascii_digit()) {
        return false;
    }
    let yy = (b[0] - b'0') * 10 + (b[1] - b'0');
    let mm = (b[4] - b'0') * 10 + (b[5] - b'0');
    (19..=21).contains(&yy) && (1..=12).contains(&mm)
}

pub(crate) fn is_bool_target(tc: &ColInfo) -> bool {
    let ct = tc.col_type.to_lowercase();
    ct.starts_with("tinyint(1)") || ct.starts_with("bit(1)") || ct == "boolean" || ct == "bool"
}

pub(crate) fn fix(id: &str) -> Fix {
    let label = match id {
        "skip_rows" => tr!("Lewati baris yang bermasalah", "Skip the failing rows"),
        "exact_match" => tr!("Pakai pencocokan persis", "Use exact matching"),
        "add_to_map" => tr!("Tambahkan nilai-nilai ini ke daftar", "Add these values to the list"),
        "on_missing_null" => tr!("Isi NULL untuk nilai tak terdaftar", "Set NULL for unmapped values"),
        "on_missing_keep" => tr!("Biarkan nilai apa adanya", "Keep values as they are"),
        "overflow_null" => tr!("Isi NULL bila terlalu panjang", "Set NULL when too long"),
        "overflow_trunc" => tr!("Potong sesuai panjang kolom", "Truncate to column length"),
        "digits_only" => tr!("Hapus selain angka", "Keep digits only"),
        "bool_to_01" => {
            tr!("Konversi boolean teks (Y/N, Ya/Tidak, true/false → 1/0)", "Convert text booleans (Y/N, Ya/Tidak, true/false → 1/0)")
        }
        "zero_date_null" => tr!("Tanggal 0000-00-00 → NULL", "Dates 0000-00-00 → NULL"),
        "fill_default" => tr!("Isi nilai pengganti (default)…", "Use a fallback value (default)…"),
        "fallback_col" => tr!("Ambil dari kolom sumber lain (fallback)…", "Take another source column (fallback)…"),
        "custom_expr" => tr!("Tulis ekspresi SQL kustom…", "Write a custom SQL expression…"),
        "mmyyyy_to_yyyymm" => {
            tr!("Ubah format kunci MMYYYY → YYYYMM (032025 → 202503)", "Change key format MMYYYY → YYYYMM (032025 → 202503)")
        }
        "yyyymm_to_mmyyyy" => {
            tr!("Ubah format kunci YYYYMM → MMYYYY (202503 → 032025)", "Change key format YYYYMM → MMYYYY (202503 → 032025)")
        }
        "ff_first" => tr!("Pakai kolom pertama pada urutan", "Use the first column in order"),
        other => other.to_string(),
    };
    Fix { id: id.into(), label }
}

/// Aksi perbaikan 1 klik yang aman ditawarkan untuk jenis temuan `kind` pada kolom `pl`. Aksi hanya ditawarkan bila
/// memenuhi syarat (kolom tujuan boleh NULL, kelas kolom, mode pemetaan). UI menerjemahkan id menjadi perubahan pemetaan.
pub fn fixes_for(kind: &str, pl: &ColPlan) -> Vec<Fix> {
    let tc = &pl.target;
    let raw = matches!(pl.mode.as_str(), "column" | "concat");
    let expr_safe = matches!(pl.mode.as_str(), "column" | "concat" | "constant" | "null" | "expr");
    let mut f = Vec::new();
    match kind {
        "lookup-ambigu" => {
            if !pl.exact {
                f.push(fix("exact_match"));
            }
            return f; // nilai ambigu tidak bisa dilewati: datanya harus jelas cocok ke satu baris
        }
        "ganti-nilai" => {
            f.push(fix("add_to_map"));
            if tc.nullable {
                f.push(fix("on_missing_null"));
            }
            f.push(fix("on_missing_keep"));
        }
        "panjang" => {
            if tc.nullable && pl.tgt_lookup.is_none() && pl.overflow_null.is_none() && pl.overflow_trunc.is_none() {
                f.push(fix("overflow_null"));
            }
            if pl.tgt_lookup.is_none() && pl.overflow_null.is_none() && pl.overflow_trunc.is_none() && tc.max_len.is_some() {
                f.push(fix("overflow_trunc"));
            }
            if raw {
                f.push(fix("digits_only"));
            }
        }
        "tanggal" => {
            if tc.nullable && raw {
                f.push(fix("zero_date_null"));
            }
            if pl.tgt_lookup.is_none() && pl.if_null.is_none() {
                f.push(fix("fill_default"));
            }
            if pl.tgt_lookup.is_none() && expr_safe {
                f.push(fix("fallback_col"));
                f.push(fix("custom_expr"));
            }
        }
        "angka" => {
            if raw && is_bool_target(tc) {
                f.push(fix("bool_to_01"));
            }
            if raw {
                f.push(fix("digits_only"));
            }
            if pl.tgt_lookup.is_none() && expr_safe {
                f.push(fix("custom_expr"));
            }
        }
        "kolom-terisi" => f.push(fix("ff_first")),
        "null" => {
            if pl.tgt_lookup.is_none() && pl.if_null.is_none() {
                f.push(fix("fill_default"));
            }
            if pl.tgt_lookup.is_none() && expr_safe {
                f.push(fix("fallback_col"));
                f.push(fix("custom_expr"));
            }
        }
        "lookup" => {}
        _ => return f,
    }
    if !pl.skip_bad {
        f.push(fix("skip_rows"));
    }
    f
}

/// Kondisi SQL "baris ini akan gagal di kolom ini" beserta alasannya, untuk opsi "lewati baris bermasalah".
pub fn bad_predicates(pl: &ColPlan) -> Vec<(String, String)> {
    let tc = &pl.target;
    let e = &pl.expr;
    let mut v = Vec::new();
    for st in &pl.src_steps {
        v.push((tr!("tidak ketemu di {}", "not found in {}", st.label), format!("{} AND {}.`__k` IS NULL", st.inputs_not_null, st.alias)));
    }
    if let Some(lk) = &pl.tgt_lookup {
        if !pl.skip_keys.is_empty() {
            let list = pl.skip_keys.iter().map(|b| hex_lit(b)).collect::<Vec<_>>().join(", ");
            v.push((tr!("tidak ketemu di {}", "not found in {}", lk.label), format!("{} IN ({list})", lk.key_src)));
        }
    }
    if let Some(vm) = &pl.vmap {
        if vm.on_missing == "error" {
            v.push((
                tr!("nilai belum terdaftar di pemetaan", "value not listed in the map"),
                format!("{k} IS NOT NULL AND {k} NOT IN ({})", vm.known.join(", "), k = vm.key),
            ));
        }
    }
    if let Some(ff) = &pl.ff {
        if let Some(c) = ff.unresolved_cond() {
            v.push((tr!("lebih dari satu kolom terisi", "more than one column filled"), c));
        }
    }
    if !tc.nullable {
        v.push((tr!("NULL di kolom NOT NULL", "NULL in a NOT NULL column"), format!("({e}) IS NULL")));
    }
    if pl.tgt_lookup.is_none() {
        if let (Some(cap), true) = (tc.max_len, matches!(tc.class.as_str(), "str" | "bin")) {
            if pl.overflow_null.is_none() && pl.overflow_trunc.is_none() {
                v.push((tr!("lebih dari {cap} karakter", "longer than {cap} characters"), overflow_cond(e, cap)));
            }
        }
        if tc.class == "date" {
            v.push(("tanggal 0000-00-00".into(), format!("CAST(({e}) AS CHAR) LIKE '0000-00-00%'")));
        }
        if tc.class == "num" && pl.src_class != "num" {
            v.push((
                "bukan angka".into(),
                format!("({e}) IS NOT NULL AND CAST(({e}) AS CHAR) NOT REGEXP '^[[:space:]]*-?[0-9]+([.][0-9]+)?([eE][-+]?[0-9]+)?[[:space:]]*$'"),
            ));
        }
    }
    v
}

fn any_of(v: &[(String, String)]) -> String {
    v.iter().map(|(_, c)| format!("IFNULL(({c}), 0)")).collect::<Vec<_>>().join(" OR ")
}

/// "Lewati baris bermasalah": keluarkan baris yang akan gagal di kolom ber-`skip_bad` dari transfer (filter di `from`), lalu
/// laporkan jumlah, alasan, dan contohnya. Dipanggil di snapshot READ ONLY sebelum `analyze`, sehingga analisis, checksum,
/// dan verifikasi hanya memakai baris yang benar-benar dimigrasikan. Mengembalikan jumlah baris yang dilewati.
pub fn apply_skips(src: &mut Conn, p: &mut Prepared, issues: &mut Vec<Issue>, tgt_table: &str) -> Result<u64, String> {
    let per: Vec<(usize, Vec<(String, String)>)> = p
        .plans
        .iter()
        .enumerate()
        .filter(|(_, pl)| pl.skip_bad)
        .map(|(i, pl)| (i, bad_predicates(pl)))
        .filter(|(_, v)| !v.is_empty())
        .collect();
    if per.is_empty() {
        return Ok(0);
    }
    let all_any = per.iter().map(|(_, v)| format!("({})", any_of(v))).collect::<Vec<_>>().join(" OR ");
    let mut sel = vec![format!("SUM({all_any})")];
    for (_, v) in &per {
        sel.push(format!("SUM({})", any_of(v)));
        for (_, c) in v {
            sel.push(format!("SUM(IFNULL(({c}), 0))"));
        }
    }
    let row: Row = src
        .query_first(format!("SELECT {} FROM {}", sel.join(", "), p.from))
        .map_err(|e| tr!("Penghitungan baris yang dilewati gagal: {e}", "Counting skipped rows failed: {e}"))?
        .ok_or_else(|| tr!("Penghitungan baris yang dilewati tidak mengembalikan hasil", "Counting skipped rows returned no result"))?;
    let u = |i: usize| row.as_ref(i).map(db::vu).unwrap_or(0);
    let total = u(0);
    // Kolom hasil: [gabungan semua, lalu per kolom: gabungan kolom itu, diikuti satu angka per alasan].
    let mut off = 1;
    for (pi, v) in &per {
        let n = u(off);
        let counts: Vec<u64> = (0..v.len()).map(|j| u(off + 1 + j)).collect();
        off += 1 + v.len();
        if n == 0 {
            continue;
        }
        let pl = &p.plans[*pi];
        let reasons = v.iter().zip(&counts).filter(|(_, c)| **c > 0).map(|((r, _), c)| format!("{r} ({c})")).collect::<Vec<_>>().join(", ");
        let ex = error_examples(src, p, &pl.target.name, &pl.display, &format!("({})", any_of(v)), false);
        issues.push(
            Issue::new(
                "warn",
                "lewati",
                &format!("{tgt_table}.{}", pl.target.name),
                tr!("{n} baris dilewati (tidak dimigrasikan): {reasons}.{ex} Data di database asal tidak berubah; simpan daftarnya (CSV) untuk diperbaiki.", "{n} rows skipped (not migrated): {reasons}.{ex} Data in the source database is unchanged; save the list (CSV) to fix them."),
            )
            .with(&pl.target.name, n, vec![]),
        );
    }
    if total > 0 {
        p.from = where_and(p, &format!("NOT ({all_any})"));
        p.has_where = true;
        p.select_sql = select_sql(&p.plans, &p.from);
    }
    Ok(total)
}

/// Nilai CSV aman: dikutip bila perlu (RFC 4180), dan awalan rumus spreadsheet (= + - @, tab, CR) dinetralkan.
pub fn csv_field(s: &str) -> String {
    let mut v = s.to_string();
    if v.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        v.insert(0, '\'');
    }
    if v.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", v.replace('"', "\"\""))
    } else {
        v
    }
}

/// Simpan daftar baris yang akan dilewati (opsi `skip_bad`) ke CSV: kunci primer, kolom tujuan, alasan, nilai asal.
/// Hanya membaca database (snapshot READ ONLY). File ditulis ke `.part` (izin 0600) lalu di-rename; file yang sudah ada
/// hanya ditimpa bila `overwrite`.
pub fn export_skipped(spec: &TransferSpec, path: &str, overwrite: bool) -> Result<serde_json::Value, String> {
    const MAX_ROWS: usize = 100_000;
    let path = path.trim();
    if path.is_empty() {
        return Err(tr!("Pilih lokasi file CSV.", "Choose a CSV file location."));
    }
    let mut out = std::path::PathBuf::from(path);
    if out.extension().is_none() {
        out.set_extension("csv");
    }
    if out.exists() && !overwrite {
        return Err(tr!("File {} sudah ada.", "File {} already exists.", out.display()));
    }
    let sc = store::get(&spec.src_conn)?;
    let tc = store::get(&spec.tgt_conn)?;
    if !sc.is_mysql_family() || !tc.is_mysql_family() {
        return crate::xtransfer::export_skipped(spec, &sc, &tc, path, overwrite);
    }
    let mut src = db::connect(&sc, Some(&spec.src_db))?;
    let mut tgt = db::connect(&tc, Some(&spec.tgt_db))?;
    let _running = Running::new(&[(&sc, src.connection_id()), (&tc, tgt.connection_id())]);
    let mut p = prepare(spec, &mut src, &mut tgt)?;
    begin_snapshot(&mut src)?;
    resolve_lookups(&mut src, &mut p, &mut Vec::new(), &spec.tgt_table)?;
    let mut lines = vec![p
        .pk
        .iter()
        .map(|k| csv_field(k))
        .chain(["kolom_tujuan", "alasan", "nilai_asal"].map(String::from))
        .collect::<Vec<_>>()
        .join(",")];
    let mut rows = 0usize;
    let mut truncated = false;
    let mut any = false;
    for pl in p.plans.iter().filter(|pl| pl.skip_bad) {
        let v = bad_predicates(pl);
        if v.is_empty() {
            continue;
        }
        any = true;
        let reason = format!(
            "CONCAT_WS('; ', {})",
            v.iter().map(|(r, c)| format!("IF(IFNULL(({c}), 0), {}, NULL)", lit(r))).collect::<Vec<_>>().join(", ")
        );
        let pk = p.pk.iter().map(|k| format!("CAST({} AS CHAR)", col_ref(k, p.qualify_base))).collect::<Vec<_>>();
        let cols = pk.iter().cloned().chain([reason, format!("CAST(({}) AS CHAR)", pl.display)]).collect::<Vec<_>>().join(", ");
        let left = MAX_ROWS.saturating_sub(rows);
        if left == 0 {
            truncated = true;
            break;
        }
        let res: Vec<Row> = src
            .query(format!("SELECT {cols} FROM {} LIMIT {}", where_and(&p, &any_of(&v)), left + 1))
            .map_err(|e| tr!("Gagal membaca baris yang dilewati: {e}", "Failed to read skipped rows: {e}"))?;
        if res.len() > left {
            truncated = true;
        }
        for r in res.iter().take(left) {
            let vals = db::row_strings(r);
            let n = p.pk.len();
            let mut f: Vec<String> = vals[..n].iter().map(|x| csv_field(x.as_deref().unwrap_or(""))).collect();
            f.push(csv_field(&pl.target.name));
            f.push(csv_field(vals[n].as_deref().unwrap_or("")));
            f.push(csv_field(vals[n + 1].as_deref().unwrap_or("NULL")));
            lines.push(f.join(","));
            rows += 1;
        }
    }
    let _ = src.query_drop("ROLLBACK");
    if !any {
        return Err(tr!("Tidak ada kolom dengan opsi 'lewati baris bermasalah'.", "No column has the 'skip failing rows' option."));
    }
    let mut part = out.clone().into_os_string();
    part.push(".part");
    let part = std::path::PathBuf::from(part);
    {
        use std::io::Write;
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600); // berisi data: hanya pemilik yang boleh membaca
        }
        let mut f = o.open(&part).map_err(|e| tr!("Gagal menulis {}: {e}", "Failed to write {}: {e}", part.display()))?;
        f.write_all(("\u{feff}".to_string() + &lines.join("\r\n") + "\r\n").as_bytes())
            .map_err(|e| tr!("Gagal menulis {}: {e}", "Failed to write {}: {e}", part.display()))?;
    }
    std::fs::rename(&part, &out).map_err(|e| tr!("Gagal menyimpan {}: {e}", "Failed to save {}: {e}", out.display()))?;
    Ok(serde_json::json!({ "path": out.to_string_lossy(), "rows": rows, "truncated": truncated }))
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

/// Tabel utama dan semua tabel JOIN di database asal.
pub(crate) fn source_tables(spec: &TransferSpec) -> Vec<&str> {
    std::iter::once(spec.src_table.as_str()).chain(spec.joins.iter().map(|j| j.table.trim())).collect()
}

pub fn prepare(spec: &TransferSpec, src: &mut Conn, tgt: &mut Conn) -> Result<Prepared, String> {
    let mut issues = Vec::new();
    let t = |s: &str| format!("{}.{}", spec.tgt_table, s);

    // Dibandingkan di server, bukan per profil: dua profil bisa menuju database yang sama, dan "Kosongkan tujuan"
    // akan menghapus data sumber.
    let src_tables = source_tables(spec);
    if db::same_table(src, &spec.src_db, &src_tables, tgt, &spec.tgt_db, &spec.tgt_table)? {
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

    let src_cols = db::columns(src, &spec.src_db, &spec.src_table)?;
    let tgt_cols = db::columns(tgt, &spec.tgt_db, &spec.tgt_table)?;
    let mut join_cols_map: HashMap<String, Vec<ColInfo>> = HashMap::new();
    for j in &spec.joins {
        let jt = j.table.trim();
        if !jt.is_empty() && !join_cols_map.contains_key(jt) {
            join_cols_map.insert(jt.to_string(), db::columns(src, &spec.src_db, jt)?);
        }
    }
    let (src_joins_sql, src_map) = build_source_joins_sql(&spec.src_db, &spec.joins, &src_cols, &join_cols_map)?;
    let has_joins = !spec.joins.is_empty();
    let qualify_base = has_joins;
    let tgt_map: HashMap<String, ColInfo> = tgt_cols.iter().map(|c| (c.name.clone(), c.clone())).collect();

    let active: Vec<&Mapping> = spec.mappings.iter().filter(|m| m.mode != "skip").collect();
    if active.is_empty() {
        return Err(tr!("Belum ada kolom yang dipetakan.", "No columns are mapped yet."));
    }

    let mut seen = HashSet::new();
    let mut plans = Vec::new();
    let mut joins = String::new();
    let mut lk_n = 0usize;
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
        let mut lookup = None;
        let mut vmap = None;
        let mut ff = None;
        let (expr, src_class) = if m.mode == "firstfilled" {
            let (e, class, f) = firstfilled_sql_with(m, &src_map, qualify_base)?;
            ff = Some(f);
            (e, class)
        } else if m.mode == "valuemap" {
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
            let (e, vm) = valuemap_sql_with(m, &src_map, qualify_base)?;
            vmap = Some(vm);
            (e, "str".to_string())
        } else if m.mode == "lookup" {
            for s in &m.sources {
                if !src_map.contains_key(s) {
                    return Err(tr!(
                        "Kolom asal '{s}' tidak ada (dipetakan ke '{}').",
                        "Source column '{s}' does not exist (mapped to '{}').",
                        m.target
                    ));
                }
            }
            if m.on_missing == "null" && !tc.nullable {
                return Err(tr!(
                    "Kolom tujuan '{}' NOT NULL: pilihan 'isi NULL bila tidak ketemu' tidak bisa dipakai.",
                    "Target column '{}' is NOT NULL: the 'set NULL when missing' option cannot be used.",
                    m.target
                ));
            }
            let mut ls = lookup_sql_with(m, &mut lk_n, &spec.src_db, &spec.tgt_db, qualify_base)?;
            let class = prepare_lookup(m, &mut ls, spec, src, tgt)?;
            joins.push_str(&ls.joins);
            let expr = std::mem::take(&mut ls.expr);
            lookup = Some(ls);
            (expr, class)
        } else {
            build_expr_with(m, &src_map, qualify_base)?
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
                    "Teks -> tanggal ({}). Nilai yang bukan format tanggal akan ditolak server (strict mode).",
                    "Text -> date ({}). Values that are not dates will be rejected by the server (strict mode).",
                    tc.col_type
                ),
            )),
            ("bin", "str") => issues.push(Issue::new(
                "warn",
                "tipe",
                &obj,
                tr!(
                    "Biner -> teks: byte yang bukan UTF-8 valid akan ditolak.",
                    "Binary -> text: bytes that are not valid UTF-8 will be rejected."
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
        let (src_steps, tgt_lookup) = match lookup {
            Some(ls) => (ls.src_steps, ls.tgt),
            None => (vec![], None),
        };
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
        let display = match m.mode.as_str() {
            "lookup" | "valuemap" | "firstfilled" => {
                format!("CONCAT_WS(' | ', {})", m.sources.iter().map(|s| col_ref(s, qualify_base)).collect::<Vec<_>>().join(", "))
            }
            _ => expr.clone(),
        };
        let mut expr = expr;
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
            if tgt_lookup.is_some() {
                return Err(tr!(
                    "Kolom tujuan '{}': opsi 'lebih panjang → NULL' tidak berlaku untuk lookup ke database tujuan.",
                    "Target column '{}': the 'too long → NULL' option does not apply to lookups into the target database.",
                    m.target
                ));
            }
            overflow_null = Some((expr.clone(), cap));
            expr = overflow_wrap(&expr, cap);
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
            if tgt_lookup.is_some() {
                return Err(tr!(
                    "Kolom tujuan '{}': opsi potong sesuai panjang kolom tidak berlaku untuk lookup ke database tujuan.",
                    "Target column '{}': the truncate option does not apply to lookups into the target database.",
                    m.target
                ));
            }
            overflow_trunc = Some((expr.clone(), cap));
            expr = truncate_wrap(&expr, cap);
        }
        let mut if_null = None;
        if let Some(val) = &m.if_null {
            if tgt_lookup.is_some() {
                return Err(tr!(
                    "Kolom tujuan '{}': opsi nilai pengganti tidak berlaku untuk lookup ke database tujuan.",
                    "Target column '{}': the fallback value option does not apply to lookups into the target database.",
                    m.target
                ));
            }
            if tc.class == "date" && val.trim().starts_with("0000-00-00") {
                return Err(tr!(
                    "Kolom tujuan '{}' bertipe {}: tanggal '0000-00-00' ditolak MariaDB versi baru (strict mode). Gunakan tanggal valid (mis. '1970-01-01' atau '1900-01-01').", "Target column '{}' is {}: the date '0000-00-00' is rejected by newer MariaDB versions (strict mode). Use a valid date (e.g. '1970-01-01' or '1900-01-01').",
                    m.target, tc.col_type
                ));
            }
            if_null = Some((expr.clone(), val.clone()));
            expr = if_null_wrap(&expr, val, &tc.class);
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
            overflow_trunc,
            if_null,
            mode: if m.mode.is_empty() { "column".into() } else { m.mode.clone() },
            exact: m.match_mode == "exact",
            skip_bad: m.skip_bad,
            skip_keys: vec![],
            display,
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

    let mut src_engine = db::table_engine(src, &spec.src_db, &spec.src_table)?;
    let tgt_engine = db::table_engine(tgt, &spec.tgt_db, &spec.tgt_table)?;
    if src_engine.is_empty() {
        src_engine = "VIEW".into();
        issues.push(Issue::new(
            "info",
            "engine",
            &spec.src_table,
            tr!("Sumber berupa VIEW: pembacaan berjalan dalam snapshot READ ONLY; pastikan tabel pembentuk view tidak sedang ditulis jika non-InnoDB.", "The source is a VIEW: it is read inside a READ ONLY snapshot; make sure the view's base tables are not being written if they are non-InnoDB."),
        ));
    } else if !src_engine.eq_ignore_ascii_case("InnoDB") {
        issues.push(Issue::new(
            "warn",
            "engine",
            &spec.src_table,
            tr!("Tabel asal ber-engine {src_engine}: tidak ada snapshot konsisten. Hentikan penulisan ke tabel asal selama transfer.", "The source table uses the {src_engine} engine: no consistent snapshot. Stop writes to the source table during the transfer."),
        ));
    }
    for j in &spec.joins {
        let jt = j.table.trim();
        let je = db::table_engine(src, &spec.src_db, jt)?;
        if !je.is_empty() && !je.eq_ignore_ascii_case("InnoDB") {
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
    if !tgt_engine.eq_ignore_ascii_case("InnoDB") {
        issues.push(Issue::new(
            "warn",
            "engine",
            &spec.tgt_table,
            tr!(
                "Tabel tujuan ber-engine {tgt_engine}: tidak transaksional, ROLLBACK tidak mungkin bila gagal di tengah.",
                "The target table uses the {tgt_engine} engine: not transactional, so ROLLBACK is impossible if it fails midway."
            ),
        ));
    }
    if spec.write_mode == "UPSERT" && !tgt_cols.iter().any(|c| c.key == "PRI" || c.key == "UNI") {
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
    let all_joins = format!("{src_joins_sql}{joins}");
    let w = if spec.where_clause.trim().is_empty() { String::new() } else { format!(" WHERE ({})", spec.where_clause.trim()) };
    let from = if spec.limit > 0 && !has_joins {
        let order = if pk.is_empty() { "1".to_string() } else { pk.iter().map(|c| q(c)).collect::<Vec<_>>().join(", ") };
        format!("(SELECT * FROM {base}{w} ORDER BY {order} LIMIT {}) AS s{all_joins}", spec.limit)
    } else if spec.limit > 0 {
        let order = if pk.is_empty() { "1".to_string() } else { pk.iter().map(|c| q(c)).collect::<Vec<_>>().join(", ") };
        format!("(SELECT * FROM {base} ORDER BY {order} LIMIT {}) AS s{all_joins}{w}", spec.limit)
    } else {
        format!("{base} AS s{all_joins}{w}")
    };
    let select_sql = select_sql(&plans, &from);

    let has_where = (spec.limit == 0 || has_joins) && !spec.where_clause.trim().is_empty();
    Ok(Prepared { pk, has_where, qualify_base, has_joins, plans, issues, from, select_sql, src_engine, tgt_engine })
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

/// Bungkus ekspresi: potong menjadi maksimal `cap` karakter sesuai panjang kolom tujuan.
pub fn truncate_wrap(e: &str, cap: u64) -> String {
    format!("LEFT(CAST(({e}) AS CHAR), {cap})")
}

fn overflow_cond(e: &str, cap: u64) -> String {
    format!("CHAR_LENGTH(CAST(({e}) AS CHAR)) > {cap}")
}

/// Kondisi "nilai kosong yang akan diganti nilai pengganti (`if_null`)". Untuk kolom tanggal, string kosong dan
/// `0000-00-00` ikut dianggap kosong agar langsung terisi tanggal pengganti.
pub fn if_null_cond(e: &str, tgt_class: &str) -> String {
    if tgt_class == "date" {
        format!("(({e}) IS NULL OR TRIM(CAST(({e}) AS CHAR)) = '' OR CAST(({e}) AS CHAR) LIKE '0000-00-00%')")
    } else {
        format!("({e}) IS NULL")
    }
}

/// Bungkus ekspresi: bila memenuhi `if_null_cond`, ganti dengan literal `val`.
pub fn if_null_wrap(e: &str, val: &str, tgt_class: &str) -> String {
    if tgt_class == "date" {
        format!("IF({}, {}, ({e}))", if_null_cond(e, tgt_class), lit(val))
    } else {
        format!("IFNULL(({e}), {})", lit(val))
    }
}

/// `from` + kondisi tambahan: WHERE baru, atau AND ke WHERE yang sudah ada (filter pengguna / filter "lewati baris").
fn where_and(p: &Prepared, cond: &str) -> String {
    format!("{} {} ({cond})", p.from, if p.has_where { "AND" } else { "WHERE" })
}

/// Contoh baris yang melanggar `cond` (kondisi atas ekspresi kolom): kunci primer + nilai hasil pemetaan.
/// Hanya dipanggil bila sudah ada error, jadi satu query tambahan murah. Gagal membaca contoh tidak menggagalkan analisis.
fn error_examples(src: &mut Conn, p: &Prepared, target: &str, expr: &str, cond: &str, with_len: bool) -> String {
    const MAX: usize = 5;
    let mut parts: Vec<String> =
        p.pk.iter().map(|k| format!("CONCAT({}, CAST({} AS CHAR))", lit(&format!("{k}=")), col_ref(k, p.qualify_base))).collect();
    let val = format!("CAST(({expr}) AS CHAR)");
    // Kata satuan dipilih di Rust (konstanta, bukan input pengguna) lalu disisipkan ke literal SQL.
    let unit = if crate::i18n::is_en() { "characters" } else { "karakter" };
    let len = if with_len { format!(", ' (', CHAR_LENGTH({val}), ' {unit})'") } else { String::new() };
    parts.push(format!("CONCAT({}, {val}{len})", lit(&format!("{target}="))));
    let sql = format!("SELECT CONCAT_WS(', ', {}) FROM {} LIMIT {MAX}", parts.join(", "), where_and(p, cond));
    let rows: Vec<Option<String>> = src.query(sql).unwrap_or_default();
    if rows.is_empty() {
        return String::new();
    }
    tr!(" Contoh: {}.", " Example: {}.", rows.into_iter().map(|r| format!("[{}]", r.unwrap_or_default())).collect::<Vec<_>>().join(", "))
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
    let row: Row = src
        .query_first(sql)
        .map_err(db::err)?
        .ok_or_else(|| tr!("Analisis tidak mengembalikan hasil", "The analysis returned no result"))?;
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
            issues.push(
                Issue::new(
                    "error",
                    "null",
                    &obj,
                    tr!(
                        "{nulls} baris bernilai NULL, kolom tujuan NOT NULL.{ex} Beri transformasi/default atau ubah kolom tujuan.",
                        "{nulls} rows are NULL but the target column is NOT NULL.{ex} Add a transform/default or change the target column."
                    ),
                )
                .with(&tc.name, nulls, fixes_for("null", pl)),
            );
        }
        // Kolom lookup ke tujuan: yang dibaca di sumber adalah kunci, bukan nilai akhir (hasilnya dari kamus).
        if pl.tgt_lookup.is_some() {
            continue;
        }
        if let Some((orig, cap)) = &pl.overflow_null {
            let cond = overflow_cond(orig, *cap);
            let n: Option<u64> = src.query_first(format!("SELECT COUNT(*) FROM {}", where_and(p, &cond))).unwrap_or(None);
            if n.unwrap_or(0) > 0 {
                let ex = error_examples(src, p, &tc.name, orig, &cond, true);
                issues.push(Issue::new(
                    "warn",
                    "panjang",
                    &obj,
                    tr!(
                        "{} baris lebih panjang dari {} ({cap}) → diisi NULL (tidak dipotong).{ex} Perbaiki baris ini di sumber lalu migrasikan ulang kolomnya.", "{} rows are longer than {} ({cap}) → set to NULL (not truncated).{ex} Fix these rows at the source, then migrate the column again.",
                        n.unwrap_or(0),
                        tc.col_type
                    ),
                ));
            }
        }
        if let Some((orig, cap)) = &pl.overflow_trunc {
            let cond = overflow_cond(orig, *cap);
            let n: Option<u64> = src.query_first(format!("SELECT COUNT(*) FROM {}", where_and(p, &cond))).unwrap_or(None);
            if n.unwrap_or(0) > 0 {
                let ex = error_examples(src, p, &tc.name, orig, &cond, true);
                issues.push(Issue::new(
                    "warn",
                    "panjang",
                    &obj,
                    tr!(
                        "{} baris lebih panjang dari {} ({cap}) -> dipotong menjadi {cap} karakter.{ex}",
                        "{} rows are longer than {} ({cap}) -> truncated to {cap} characters.{ex}",
                        n.unwrap_or(0),
                        tc.col_type
                    ),
                ));
            }
        }
        if let Some((orig, val)) = &pl.if_null {
            let cond = if_null_cond(orig, &tc.class);
            let n: Option<u64> = src.query_first(format!("SELECT COUNT(*) FROM {}", where_and(p, &cond))).unwrap_or(None);
            if n.unwrap_or(0) > 0 {
                let ex = error_examples(src, p, &tc.name, orig, &cond, false);
                issues.push(
                    Issue::new(
                        "warn",
                        "null",
                        &obj,
                        tr!(
                            "{} baris bernilai NULL/kosong → diisi nilai pengganti '{}'.{ex}",
                            "{} rows are NULL/empty → filled with fallback value '{}'.{ex}",
                            n.unwrap_or(0),
                            val
                        ),
                    )
                    .with(&tc.name, n.unwrap_or(0), vec![]),
                );
            }
        }
        if let Some(cap) = tc.max_len {
            if maxlen > cap && matches!(tc.class.as_str(), "str" | "bin") {
                let cond = format!("CHAR_LENGTH(CAST(({}) AS CHAR)) > {cap}", pl.expr);
                let n: Option<u64> = src.query_first(format!("SELECT COUNT(*) FROM {}", where_and(p, &cond))).unwrap_or(None);
                let ex = error_examples(src, p, &tc.name, &pl.expr, &cond, true);
                issues.push(
                    Issue::new(
                        "error",
                        "panjang",
                        &obj,
                        tr!(
                            "Data terpanjang {maxlen} karakter > kapasitas {} ({cap}); {} baris melebihi.{ex} Data akan terpotong — perbaiki datanya (atau tambah transformasi), jangan sekadar memperbesar kolom tujuan.", "Longest value is {maxlen} characters > capacity {} ({cap}); {} rows exceed it.{ex} The data would be truncated — fix the data (or add a transform) rather than just enlarging the target column.",
                            tc.col_type,
                            n.unwrap_or(0)
                        ),
                    )
                    .with(&tc.name, n.unwrap_or(0), fixes_for("panjang", pl)),
                );
            }
        }
        if zeros > 0 && tc.class == "date" {
            let cond = format!("CAST(({}) AS CHAR) LIKE '0000-00-00%'", pl.expr);
            let ex = error_examples(src, p, &tc.name, &pl.expr, &cond, false);
            issues.push(
                Issue::new(
                    "error",
                    "tanggal",
                    &obj,
                    tr!(
                        "{zeros} baris bertanggal '0000-00-00'.{ex} Tambahkan transformasi 'Tanggal 0000 -> NULL' (kolom tujuan harus NULL-able), isi nilai pengganti, atau pakai fallback kolom lain.", "{zeros} rows have the date '0000-00-00'.{ex} Add the 'Dates 0000-00-00 -> NULL' transform (the target column must be nullable), use a fallback value, or fall back to another column."
                    ),
                )
                .with(&tc.name, zeros, fixes_for("tanggal", pl)),
            );
        }
        if nonnum > 0 && tc.class == "num" && pl.src_class != "num" {
            let cond = format!(
                "({e}) IS NOT NULL AND CAST(({e}) AS CHAR) NOT REGEXP '^[[:space:]]*-?[0-9]+([.][0-9]+)?([eE][-+]?[0-9]+)?[[:space:]]*$'",
                e = pl.expr
            );
            let ex = error_examples(src, p, &tc.name, &pl.expr, &cond, false);
            issues.push(
                Issue::new(
                    "error",
                    "angka",
                    &obj,
                    tr!(
                        "{nonnum} baris bukan angka valid untuk kolom {}.{ex}",
                        "{nonnum} rows are not valid numbers for column {}.{ex}",
                        tc.col_type
                    ),
                )
                .with(&tc.name, nonnum, fixes_for("angka", pl)),
            );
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
    /// Baris yang akan dilewati karena opsi "lewati baris bermasalah" (validasi penuh).
    pub rows_excluded: u64,
}

fn check_join_fanout(src: &mut Conn, spec: &TransferSpec, joined_total: u64, issues: &mut Vec<Issue>) -> Result<(), String> {
    if spec.joins.is_empty() || spec.limit > 0 {
        return Ok(());
    }
    let base_rows = db::count_rows(src, &spec.src_db, &spec.src_table)?;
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

pub fn preflight(spec: &TransferSpec, deep: bool) -> Result<Preflight, String> {
    let sc = store::get(&spec.src_conn)?;
    let tc = store::get(&spec.tgt_conn)?;
    let mut pf = if !sc.is_mysql_family() || !tc.is_mysql_family() {
        crate::xtransfer::preflight(spec, &sc, &tc, deep)?
    } else {
        preflight_mysql(spec, &sc, &tc, deep)?
    };
    if tc.read_only {
        pf.issues.insert(
            0,
            Issue::new(
                "error",
                "readonly",
                &spec.tgt_table,
                tr!(
                    "Koneksi tujuan '{}' dalam mode Hanya-Baca (Read-Only) — tidak boleh ditulis.",
                    "Target connection '{}' is in Read-Only mode — it must not be written.",
                    tc.name
                ),
            ),
        );
        pf.can_run = false;
    }
    Ok(pf)
}

fn preflight_mysql(spec: &TransferSpec, sc: &store::ConnConfig, tc: &store::ConnConfig, deep: bool) -> Result<Preflight, String> {
    let mut src = db::connect(sc, Some(&spec.src_db))?;
    let mut tgt = db::connect(tc, Some(&spec.tgt_db))?;
    let _running = Running::new(&[(sc, src.connection_id()), (tc, tgt.connection_id())]);
    let mut p = prepare(spec, &mut src, &mut tgt)?;
    let mut issues = p.issues.clone();
    let has_lookup = p.plans.iter().any(|pl| pl.tgt_lookup.is_some() || !pl.src_steps.is_empty() || pl.vmap.is_some() || pl.ff.is_some());

    begin_snapshot(&mut src)?;
    let mut ff_conflicts = Vec::new();
    let mut rows_excluded = 0;
    if deep {
        resolve_lookups(&mut src, &mut p, &mut issues, &spec.tgt_table)?;
        check_valuemaps(&mut src, &p, &mut issues, &spec.tgt_table)?;
        ff_conflicts = check_firstfilled(&mut src, &p, &mut issues, &spec.tgt_table)?;
        rows_excluded = apply_skips(&mut src, &mut p, &mut issues, &spec.tgt_table)?;
    }
    let rows: Vec<Row> =
        src.query(format!("{} LIMIT 10", p.select_sql)).map_err(|e| tr!("Query sumber gagal: {e}", "Source query failed: {e}"))?;
    let sample_rows = rows
        .into_iter()
        .map(|r| translate(&p.plans, r.unwrap(), true).map(|v| v.iter().map(db::vs).collect()))
        .collect::<Result<Vec<Vec<Option<String>>>, String>>()?;
    let source_rows = if deep {
        let an = analyze(&mut src, &p, &mut issues, &spec.tgt_table)?;
        check_join_fanout(&mut src, spec, an.total, &mut issues)?;
        Some(an.total)
    } else {
        None
    };
    if has_lookup && !deep {
        issues.push(Issue::new(
            "info",
            "lookup",
            &spec.tgt_table,
            tr!("Nilai lookup/ganti nilai yang tidak ketemu atau tidak terdaftar baru diperiksa saat Validasi Penuh. Di contoh lookup, nilai tak ketemu tampil NULL.", "Lookup/value-map values that are missing or unmapped are only checked during Full Validation. In the lookup sample, missing values show as NULL."),
        ));
    }
    let _ = src.query_drop("ROLLBACK");
    let target_rows = db::count_rows(&mut tgt, &spec.tgt_db, &spec.tgt_table)?;
    if target_rows > 0 && !spec.truncate_first {
        issues.push(Issue::new(
            "info", "tujuan", &spec.tgt_table,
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
        rows_excluded,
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
    /// Baris yang tidak dimigrasikan karena opsi "lewati baris bermasalah" (bukan duplikat INSERT IGNORE).
    pub rows_excluded: u64,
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

const MAX_PARAMS_PER_BATCH: usize = 2_000;

/// Jumlah baris efektif per batch: dibatasi agar placeholder `?` di COM_STMT_PREPARE tidak membengkak.
fn effective_batch_rows(requested: usize, col_count: usize) -> usize {
    requested.clamp(1, 5000).min((MAX_PARAMS_PER_BATCH / col_count.max(1)).max(1))
}

/// Perkiraan ukuran nilai di paket protokol (biner + overhead kecil).
fn value_size(v: &Value) -> usize {
    match v {
        Value::Bytes(b) => b.len() + 9,
        _ => 9,
    }
}

/// Anggaran byte per batch: seperempat max_allowed_packet, maks 2 MB agar paket aman & progres halus.
fn batch_byte_budget(max_packet: u64) -> usize {
    ((max_packet / 4).clamp(64 * 1024, 2 * 1024 * 1024)) as usize
}

/// Ukuran chunk baca half-duplex (dikuras penuh dari sumber sebelum menulis batch ke tujuan)
/// agar tidak ada trafik baca+tulis simultan pada proxy/socket virtual seperti Kiri VM.
pub(crate) fn chunk_size_for_col_kinds<'a>(cols: impl IntoIterator<Item = (&'a str, &'a str)>) -> usize {
    let mut has_text = false;
    for (cls, dt) in cols {
        let dt_low = dt.to_ascii_lowercase();
        if cls == "bin" || dt_low.contains("blob") {
            return 50;
        }
        if dt_low.contains("text") || dt_low.contains("json") {
            has_text = true;
        }
    }
    if has_text {
        500
    } else {
        2_000
    }
}

fn read_chunk_rows(plans: &[ColPlan]) -> usize {
    chunk_size_for_col_kinds(plans.iter().map(|pl| (pl.target.class.as_str(), pl.target.data_type.as_str())))
}

/// Putuskan flush sebelum menampung baris berikutnya bila batas baris atau anggaran byte akan terlampaui.
fn should_flush_before(buffered: usize, per_batch: usize, buffered_bytes: usize, next_row_bytes: usize, byte_budget: usize) -> bool {
    buffered > 0 && (buffered >= per_batch || buffered_bytes.saturating_add(next_row_bytes) > byte_budget)
}

fn batch_error_message(from_row: u64, to_row: u64, e: &mysql::Error) -> String {
    let raw = e.to_string();
    let extra = if raw.contains("server disconnected")
        || raw.contains("Broken pipe")
        || raw.contains("Connection reset")
        || raw.contains("IoError")
    {
        tr!(" (Koneksi ke server tujuan terputus — biasanya karena paket melebihi max_allowed_packet, timeout sesi, atau container Docker kehabisan memori/restart.)", " (The connection to the target server was lost — usually because a packet exceeded max_allowed_packet, the session timed out, or the Docker container ran out of memory/restarted.)")
    } else {
        String::new()
    };
    tr!("Gagal menulis batch (baris {from_row}–{to_row}): {raw}{extra}", "Failed to write batch (rows {from_row}–{to_row}): {raw}{extra}")
}

fn run(spec: &TransferSpec, job: &str, progress: &dyn Fn(Progress), rep: &mut Report) -> Result<(), String> {
    let emit = |stage: &str, done: u64, total: u64, msg: String| {
        progress(Progress { job: job.into(), stage: stage.into(), done, total, message: msg })
    };
    let sc = store::get(&spec.src_conn)?;
    let tc = store::get(&spec.tgt_conn)?;
    if !sc.is_mysql_family() || !tc.is_mysql_family() {
        return crate::xtransfer::run(spec, &sc, &tc, job, progress, rep);
    }
    let mut src = db::connect(&sc, Some(&spec.src_db))?;
    let mut tgt = db::connect(&tc, Some(&spec.tgt_db))?;
    db::tune_long_session(&mut src);
    db::tune_long_session(&mut tgt);
    let mut tgt_conn_id = tgt.connection_id();
    let mut _running = Running::new(&[(&sc, src.connection_id()), (&tc, tgt_conn_id)]);

    emit("validasi", 0, 0, tr!("Validasi struktur & pemetaan kolom...", "Validating structure & column mapping..."));
    let mut p = prepare(spec, &mut src, &mut tgt)?;
    rep.issues = p.issues.clone();

    emit("analisis", 0, 0, tr!("Menganalisis isi data sumber (snapshot konsisten)...", "Analyzing source data (consistent snapshot)..."));
    begin_snapshot(&mut src)?;
    resolve_lookups(&mut src, &mut p, &mut rep.issues, &spec.tgt_table)?;
    check_valuemaps(&mut src, &p, &mut rep.issues, &spec.tgt_table)?;
    check_firstfilled(&mut src, &p, &mut rep.issues, &spec.tgt_table)?;
    rep.rows_excluded = apply_skips(&mut src, &mut p, &mut rep.issues, &spec.tgt_table)?;
    if rep.rows_excluded > 0 && !spec.confirm_skip {
        let _ = src.query_drop("ROLLBACK");
        rep.verdict = "GAGAL".into();
        return Err(tr!(
            "{} baris akan dilewati (tidak dimigrasikan) karena bermasalah — butuh konfirmasi eksplisit. Tidak ada data yang diubah.",
            "{} rows would be skipped (not migrated) because they fail — explicit confirmation needed. No data was changed.",
            rep.rows_excluded
        ));
    }
    rep.select_sql = p.select_sql.clone();
    let an = analyze(&mut src, &p, &mut rep.issues, &spec.tgt_table).map_err(|e| {
        if CANCEL.load(Ordering::SeqCst) {
            tr!("Dibatalkan oleh pengguna.", "Cancelled by the user.")
        } else {
            e
        }
    })?;
    check_join_fanout(&mut src, spec, an.total, &mut rep.issues)?;
    rep.rows_source = an.total;
    if rep.issues.iter().any(|i| i.level == "error") {
        let _ = src.query_drop("ROLLBACK");
        rep.verdict = "GAGAL".into();
        return Err(tr!(
            "Validasi data menemukan error — transfer tidak dijalankan, tidak ada data yang diubah.",
            "Data validation found errors — the transfer did not run and no data was changed."
        ));
    }

    if let Err(e) = db::ensure_alive(&mut tgt, &tc, Some(&spec.tgt_db)) {
        let _ = src.query_drop("ROLLBACK");
        return Err(e);
    }
    if tgt.connection_id() != tgt_conn_id {
        db::unregister_running(tgt_conn_id);
        tgt_conn_id = tgt.connection_id();
        db::register_running(&tc, tgt_conn_id);
        if let Some(slot) = _running.0.get_mut(1) {
            *slot = tgt_conn_id;
        }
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
        emit("kosongkan", 0, an.total, format!("Mengosongkan {}...", spec.tgt_table));
        let sql = if spec.atomic { format!("DELETE FROM {target_table}") } else { format!("TRUNCATE TABLE {target_table}") };
        if let Err(e) = tgt.query_drop(sql) {
            return fail(&mut tgt, rep, tr!("Gagal mengosongkan tabel tujuan: {e}", "Failed to empty the target table: {e}"));
        }
    }

    let cols: Vec<String> = p.plans.iter().map(|x| x.target.name.clone()).collect();
    let per_batch = effective_batch_rows(spec.batch_size, cols.len());
    // Batas ukuran per batch: dibatasi agar placeholder `?` dan paket tetap aman terhadap max_allowed_packet.
    let max_packet: u64 = tgt.query_first("SELECT @@max_allowed_packet").ok().flatten().unwrap_or(4 * 1024 * 1024);
    let byte_budget = batch_byte_budget(max_packet);
    let full_sql = insert_sql(spec, &cols, per_batch);
    let full_stmt = match tgt.prep(&full_sql) {
        Ok(s) => s,
        Err(e) => {
            let _ = src.query_drop("ROLLBACK");
            return fail(&mut tgt, rep, tr!("Gagal menyiapkan batch INSERT: {e}", "Failed to prepare the INSERT batch: {e}"));
        }
    };
    let mut buf: Vec<Value> = Vec::with_capacity(per_batch * cols.len());
    let mut buffered = 0usize;
    let mut buffered_bytes = 0usize;
    let mut stream_err: Option<String> = None;

    let read_chunk = read_chunk_rows(&p.plans);
    let use_keyset = p.pk.len() == 1 && !p.has_joins && spec.limit == 0;
    let proj = p.plans.iter().map(|pl| format!("{} AS {}", pl.expr, q(&pl.target.name))).collect::<Vec<_>>().join(", ");
    let fallback_order = if p.pk.is_empty() {
        String::new()
    } else {
        format!(" ORDER BY {} ASC", p.pk.iter().map(|k| format!("{}.{}", q("s"), q(k))).collect::<Vec<_>>().join(", "))
    };
    let mut last_pk: Option<Value> = None;
    let mut offset = 0usize;

    emit("transfer", 0, an.total, tr!("Menulis data...", "Writing data..."));
    {
        let flush = |buf: &mut Vec<Value>, n: usize, rep: &mut Report, tgt: &mut Conn| -> Result<(), String> {
            let from_row = rep.rows_read - n as u64 + 1;
            let to_row = rep.rows_read;
            if n == per_batch {
                tgt.exec_drop(&full_stmt, Params::Positional(std::mem::take(buf)))
                    .map_err(|e| batch_error_message(from_row, to_row, &e))?;
            } else {
                let stmt = tgt.prep(insert_sql(spec, &cols, n)).map_err(|e| batch_error_message(from_row, to_row, &e))?;
                let exec_res = tgt.exec_drop(&stmt, Params::Positional(std::mem::take(buf)));
                let _ = tgt.close(stmt);
                exec_res.map_err(|e| batch_error_message(from_row, to_row, &e))?;
            }
            let affected = tgt.affected_rows();
            rep.rows_written += if spec.write_mode == "UPSERT" { n as u64 } else { affected };
            if spec.write_mode == "INSERT_IGNORE" {
                rep.rows_skipped += n as u64 - affected.min(n as u64);
            }
            Ok(())
        };

        loop {
            if CANCEL.load(Ordering::SeqCst) {
                stream_err = Some(tr!("Dibatalkan oleh pengguna.", "Cancelled by the user."));
                break;
            }
            // Fase 1: baca dan kuras 1 chunk penuh dari `src` sebelum menulis apa pun ke `tgt` (half-duplex).
            let mut chunk_rows: Vec<Vec<Value>> = Vec::with_capacity(read_chunk);
            let fetched: usize;
            {
                let res = if use_keyset {
                    let pk_col = format!("{}.{}", q("s"), q(&p.pk[0]));
                    match &last_pk {
                        None => {
                            src.exec_iter(format!("SELECT {proj}, {pk_col} FROM {} ORDER BY {pk_col} ASC LIMIT {read_chunk}", p.from), ())
                        }
                        Some(k) => src.exec_iter(
                            format!(
                                "SELECT {proj}, {pk_col} FROM {} ORDER BY {pk_col} ASC LIMIT {read_chunk}",
                                where_and(&p, &format!("{pk_col} > ?"))
                            ),
                            (k.clone(),),
                        ),
                    }
                } else {
                    src.exec_iter(format!("{}{fallback_order} LIMIT {read_chunk} OFFSET {offset}", p.select_sql), ())
                };
                let mut res = match res {
                    Ok(r) => r,
                    Err(e) => {
                        stream_err = Some(tr!("Gagal membaca sumber: {e}", "Failed to read the source: {e}"));
                        break;
                    }
                };
                for row in res.by_ref() {
                    if CANCEL.load(Ordering::SeqCst) {
                        stream_err = Some(tr!("Dibatalkan oleh pengguna.", "Cancelled by the user."));
                        break;
                    }
                    let row = match row {
                        Ok(r) => r,
                        Err(e) => {
                            stream_err = Some(tr!("Gagal membaca baris sumber: {e}", "Failed to read a source row: {e}"));
                            break;
                        }
                    };
                    let mut raw = row.unwrap();
                    if use_keyset {
                        if let Some(pkv) = raw.pop() {
                            last_pk = Some(pkv);
                        }
                    }
                    match translate(&p.plans, raw, false) {
                        Ok(v) => chunk_rows.push(v),
                        Err(e) => {
                            stream_err = Some(e);
                            break;
                        }
                    }
                }
                fetched = chunk_rows.len();
                // Pastikan sisa hasil query sumber terkuras bila keluar lebih awal karena error/cancel.
                drop(res);
            }
            if stream_err.is_some() || fetched == 0 {
                break;
            }
            offset += fetched;

            // Fase 2: tulis chunk ke `tgt` saat socket `src` idle.
            for vals in chunk_rows {
                if CANCEL.load(Ordering::SeqCst) {
                    stream_err = Some(tr!("Dibatalkan oleh pengguna.", "Cancelled by the user."));
                    break;
                }
                let row_bytes: usize = vals.iter().map(value_size).sum();
                if row_bytes as u64 >= max_packet {
                    stream_err = Some(tr!(
                        "Baris ke-{} berukuran {:.2} MB melebihi batas max_allowed_packet server tujuan ({:.2} MB). Naikkan max_allowed_packet di server tujuan lalu ulangi.", "Row {} is {:.2} MB, over the target server's max_allowed_packet limit ({:.2} MB). Raise max_allowed_packet on the target server and try again.",
                        rep.rows_read + 1,
                        row_bytes as f64 / 1_048_576.0,
                        max_packet as f64 / 1_048_576.0
                    ));
                    break;
                }
                if should_flush_before(buffered, per_batch, buffered_bytes, row_bytes, byte_budget) {
                    if let Err(e) = flush(&mut buf, buffered, rep, &mut tgt) {
                        stream_err = Some(e);
                        break;
                    }
                    buffered = 0;
                    buffered_bytes = 0;
                    emit("transfer", rep.rows_read, an.total, tr!("{} / {} baris", "{} / {} rows", rep.rows_read, an.total));
                }
                buffered_bytes += row_bytes;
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
                    emit("transfer", rep.rows_read, an.total, tr!("{} / {} baris", "{} / {} rows", rep.rows_read, an.total));
                }
            }
            if stream_err.is_some() || fetched < read_chunk {
                break;
            }
        }
        if stream_err.is_none() && buffered > 0 {
            if let Err(e) = flush(&mut buf, buffered, rep, &mut tgt) {
                stream_err = Some(e);
            }
        }
    }
    let _ = tgt.close(full_stmt);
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
        return fail(&mut tgt, rep, tr!("Dibatalkan oleh pengguna.", "Cancelled by the user."));
    }
    if spec.atomic {
        tgt.query_drop("COMMIT").map_err(db::err)?;
    }
    emit("verifikasi", rep.rows_read, an.total, tr!("Verifikasi jumlah baris & checksum...", "Verifying row counts & checksums..."));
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
        rep.verdict_detail = tr!(
            "Sumber {} baris, dibaca {}, ditulis {}, dilewati {}. Tujuan {} -> {} baris. Checksum kolom tidak dibandingkan karena tabel tujuan sudah berisi data sebelumnya / mode UPSERT.",
            "Source {} rows, read {}, written {}, skipped {}. Target {} -> {} rows. Column checksums were not compared because the target table already had data / UPSERT mode.",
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
    let row: Row = tgt.query_first(sql).map_err(db::err)?.ok_or_else(|| tr!("Checksum tujuan kosong", "Target checksum is empty"))?;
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
        "TERVERIFIKASI" => tr!(
            "{} baris identik: jumlah baris, checksum {} kolom, dan checksum per baris cocok 100%.",
            "{} rows identical: row count, checksums of {} columns, and per-row checksum all match 100%.",
            rep.target_after,
            p.plans.len()
        ),
        "TERVERIFIKASI_KONVERSI" => tr!("Jumlah baris cocok. Checksum berbeda hanya di kolom yang dikonversi tipe (format teks berubah, mis. '1.5' -> '1.50'). Periksa kolom bertanda konversi.", "Row counts match. Checksums differ only in type-converted columns (text format changed, e.g. '1.5' -> '1.50'). Check the columns marked as converted."),
        _ => tr!(
            "PERHATIAN: sumber {} baris, dibaca {}, ditulis {}, tujuan {} baris. Lihat kolom yang checksum-nya tidak cocok.",
            "ATTENTION: source {} rows, read {}, written {}, target {} rows. See the columns whose checksums do not match.",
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
    pub joins: Vec<SourceJoin>,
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
        return Err(tr!("Nama pemetaan wajib diisi.", "A map name is required."));
    }
    m.mappings.retain(|x| !x.target.trim().is_empty() && !x.mode.trim().is_empty());
    if m.mappings.is_empty() {
        return Err(tr!("Belum ada kolom yang dipetakan.", "No columns are mapped yet."));
    }
    let mut all = saved_list();
    if m.id.is_empty() {
        m.id = store::new_id("map");
    }
    if all.iter().any(|x| x.id != m.id && x.name.eq_ignore_ascii_case(&m.name)) {
        return Err(tr!("Sudah ada pemetaan bernama '{}'.", "A map named '{}' already exists.", m.name));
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
        return Err(tr!("Nama pemetaan wajib diisi.", "A map name is required."));
    }
    if name.chars().count() > 120 {
        return Err(tr!("Nama pemetaan maksimal 120 karakter.", "Map names can be at most 120 characters."));
    }
    let mut all = saved_list();
    if all.iter().any(|x| x.id != id && x.name.eq_ignore_ascii_case(name)) {
        return Err(tr!("Sudah ada pemetaan bernama '{name}'.", "A map named '{name}' already exists."));
    }
    let slot = all
        .iter_mut()
        .find(|x| x.id == id)
        .ok_or_else(|| tr!("Pemetaan tidak ditemukan (mungkin sudah dihapus).", "Map not found (it may have been deleted)."))?;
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
        return Err(tr!("Pemetaan tidak ditemukan (mungkin sudah dihapus).", "Map not found (it may have been deleted)."));
    }
    all.retain(|x| x.id != id);
    let json = serde_json::to_string_pretty(&all).map_err(|e| e.to_string())?;
    store::write_private(&mappings_file(), &json)
}

/// Penanda format file ekspor pemetaan.
const MAPPING_FILE_FORMAT: &str = "tautdb/mappings";
const LEGACY_MAPPING_FILE_FORMAT: &str = "acidatama-db-studio/mappings";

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
        return Err(tr!("Path file ekspor wajib diisi.", "An export file path is required."));
    }
    let mut p = std::path::PathBuf::from(path);
    if p.extension().is_none() {
        p.set_extension("json");
    }
    // ID koneksi ikut disimpan; di Mac lain ID yang tidak dikenal diabaikan dan koneksi aktif yang dipakai.
    let picked: Vec<SavedMapping> = saved_list().into_iter().filter(|x| ids.is_empty() || ids.contains(&x.id)).collect();
    if picked.is_empty() {
        return Err(tr!("Tidak ada pemetaan tersimpan yang dipilih untuk diekspor.", "No saved maps are selected for export."));
    }
    let file = MappingFile {
        format: MAPPING_FILE_FORMAT.into(),
        version: 1,
        exported: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        mappings: picked,
    };
    let json = serde_json::to_string_pretty(&file).map_err(|e| e.to_string())?;
    std::fs::write(&p, json).map_err(|e| tr!("Gagal menulis {}: {e}", "Failed to write {}: {e}", p.display()))?;
    Ok(serde_json::json!({ "path": p.to_string_lossy(), "count": file.mappings.len() }))
}

/// Baca file pemetaan (hasil ekspor, array, atau satu objek) lalu tambahkan ke daftar tersimpan.
/// Setiap pemetaan mendapat ID baru; nama yang sudah dipakai diberi akhiran " (impor)", " (impor 2)", ….
pub fn saved_import(path: &str) -> Result<serde_json::Value, String> {
    let path = path.trim();
    if path.is_empty() {
        return Err(tr!("Pilih file pemetaan yang akan diimpor.", "Choose a map file to import."));
    }
    let text = std::fs::read_to_string(path).map_err(|e| tr!("Gagal membaca {path}: {e}", "Failed to read {path}: {e}"))?;
    let v: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| tr!("File bukan JSON yang valid: {e}", "The file is not valid JSON: {e}"))?;
    let items: Vec<SavedMapping> = if v.get("format").is_some() {
        let f: MappingFile =
            serde_json::from_value(v).map_err(|e| tr!("Format file pemetaan tidak dikenali: {e}", "Unrecognized map file format: {e}"))?;
        if f.format != MAPPING_FILE_FORMAT && f.format != LEGACY_MAPPING_FILE_FORMAT {
            return Err(tr!("Format file '{}' bukan file pemetaan TautDB.", "File format '{}' is not a TautDB map file.", f.format));
        }
        f.mappings
    } else if v.is_array() {
        serde_json::from_value(v).map_err(|e| tr!("Format file pemetaan tidak dikenali: {e}", "Unrecognized map file format: {e}"))?
    } else {
        vec![serde_json::from_value(v).map_err(|e| tr!("Format file pemetaan tidak dikenali: {e}", "Unrecognized map file format: {e}"))?]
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
        return Err(tr!(
            "Tidak ada pemetaan valid di file ini (butuh nama dan minimal satu kolom dipetakan).",
            "No valid maps in this file (each needs a name and at least one mapped column)."
        ));
    }
    let json = serde_json::to_string_pretty(&all).map_err(|e| e.to_string())?;
    store::write_private(&mappings_file(), &json)?;
    Ok(serde_json::json!({ "added": added, "renamed": renamed, "skipped": skipped }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fix_label_ikut_bahasa() {
        let id = crate::i18n::with_lang("id", || fix("skip_rows").label);
        let en = crate::i18n::with_lang("en", || fix("skip_rows").label);
        assert_eq!(id, "Lewati baris yang bermasalah");
        assert_eq!(en, "Skip the failing rows");
        // id tak dikenal tetap dikembalikan apa adanya
        assert_eq!(crate::i18n::with_lang("en", || fix("aksi_baru").label), "aksi_baru");
    }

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
        assert_eq!(batch_byte_budget(16 * 1024 * 1024), 2 * 1024 * 1024);
        assert_eq!(batch_byte_budget(4 * 1024 * 1024), 1024 * 1024);
        assert_eq!(batch_byte_budget(1024), 64 * 1024);
        assert_eq!(batch_byte_budget(1 << 30), 2 * 1024 * 1024);
        assert_eq!(value_size(&Value::Bytes(vec![0; 100])), 109);
        assert_eq!(effective_batch_rows(1000, 10), 200);
        assert_eq!(effective_batch_rows(500, 15), 133);
        assert_eq!(effective_batch_rows(500, 2500), 1);
        assert!(!should_flush_before(0, 100, 0, 3_000_000, 2_000_000));
        assert!(should_flush_before(5, 100, 1_500_000, 600_000, 2_000_000));
        assert!(should_flush_before(100, 100, 500_000, 100, 2_000_000));
        assert!(!should_flush_before(5, 100, 1_000_000, 500_000, 2_000_000));
        assert_eq!(chunk_size_for_col_kinds([("bin", "longblob")]), 50);
        assert_eq!(chunk_size_for_col_kinds([("str", "text")]), 500);
        assert_eq!(chunk_size_for_col_kinds([("str", "json")]), 500);
        assert_eq!(chunk_size_for_col_kinds([("int", "int"), ("str", "varchar")]), 2_000);
        assert_eq!(read_chunk_rows(&[]), 2_000);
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
        tf.transforms = vec!["tidak_dikenal".into()];
        assert!(bad(tf, &mut n).contains("Transformasi"));
        let mut per = lk(&["mp"], vec![step("tgt", "hr_periods", &["period"], "id")]);
        per.transforms = vec!["mmyyyy_to_yyyymm".into()];
        let ls = lookup_sql(&per, &mut n, "s", "t").unwrap();
        assert!(ls.expr.contains("CONCAT(RIGHT(") && ls.expr.contains("LEFT("), "{}", ls.expr);
        assert!(looks_like_mmyyyy(b"032025") && !looks_like_mmyyyy(b"202503") && looks_like_yyyymm(b"202503"));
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
            overflow_trunc: None,
            if_null: None,
            mode: "lookup".into(),
            exact: false,
            skip_bad: false,
            skip_keys: vec![],
            display: String::new(),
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

    fn plan(mode: &str, class: &str, nullable: bool) -> ColPlan {
        let mut c = col("x", class);
        c.nullable = nullable;
        ColPlan {
            target: c,
            expr: "`x`".into(),
            src_class: "str".into(),
            src_steps: vec![],
            tgt_lookup: None,
            null_missing: false,
            vmap: None,
            ff: None,
            overflow_null: None,
            overflow_trunc: None,
            if_null: None,
            mode: mode.into(),
            exact: false,
            skip_bad: false,
            skip_keys: vec![],
            display: "`x`".into(),
        }
    }

    #[test]
    fn fix_catalog_by_kind_and_column() {
        let ids = |kind: &str, pl: &ColPlan| fixes_for(kind, pl).into_iter().map(|f| f.id).collect::<Vec<_>>();
        assert_eq!(ids("panjang", &plan("column", "str", true)), ["overflow_null", "overflow_trunc", "digits_only", "skip_rows"]);
        assert_eq!(
            ids("panjang", &plan("column", "str", false)),
            ["overflow_trunc", "digits_only", "skip_rows"],
            "NOT NULL: tidak bisa diisi NULL, tetapi bisa dipotong"
        );
        assert_eq!(ids("panjang", &plan("valuemap", "str", false)), ["overflow_trunc", "skip_rows"]);
        assert_eq!(
            ids("tanggal", &plan("column", "date", true)),
            ["zero_date_null", "fill_default", "fallback_col", "custom_expr", "skip_rows"]
        );
        assert_eq!(
            ids("tanggal", &plan("column", "date", false)),
            ["fill_default", "fallback_col", "custom_expr", "skip_rows"],
            "NOT NULL: tawarkan nilai pengganti & fallback"
        );
        let mut bool_col = plan("column", "num", false);
        bool_col.target.col_type = "tinyint(1)".into();
        assert_eq!(ids("angka", &bool_col), ["bool_to_01", "digits_only", "custom_expr", "skip_rows"]);
        assert_eq!(ids("angka", &plan("concat", "num", false)), ["digits_only", "custom_expr", "skip_rows"]);
        assert_eq!(ids("angka", &plan("expr", "num", false)), ["custom_expr", "skip_rows"]);
        assert_eq!(ids("ganti-nilai", &plan("valuemap", "str", false)), ["add_to_map", "on_missing_keep", "skip_rows"]);
        assert_eq!(ids("ganti-nilai", &plan("valuemap", "str", true)), ["add_to_map", "on_missing_null", "on_missing_keep", "skip_rows"]);
        assert_eq!(ids("kolom-terisi", &plan("firstfilled", "str", true)), ["ff_first", "skip_rows"]);
        assert_eq!(ids("lookup", &plan("lookup", "num", false)), ["skip_rows"]);
        assert_eq!(ids("null", &plan("column", "str", false)), ["fill_default", "fallback_col", "custom_expr", "skip_rows"]);
        assert_eq!(ids("null", &plan("valuemap", "str", false)), ["fill_default", "skip_rows"]);
        assert_eq!(truncate_wrap("`x`", 10), "LEFT(CAST((`x`) AS CHAR), 10)");
        assert_eq!(
            if_null_wrap("`tgl`", "1970-01-01", "date"),
            "IF(((`tgl`) IS NULL OR TRIM(CAST((`tgl`) AS CHAR)) = '' OR CAST((`tgl`) AS CHAR) LIKE '0000-00-00%'), '1970-01-01', (`tgl`))"
        );
        assert_eq!(if_null_wrap("`nama`", "-", "str"), "IFNULL((`nama`), '-')");
        assert_eq!(ids("lookup-ambigu", &plan("lookup", "num", false)), ["exact_match"], "nilai ambigu tidak boleh dilewati");
        let mut exact = plan("lookup", "num", false);
        exact.exact = true;
        assert!(ids("lookup-ambigu", &exact).is_empty());
        let mut skipping = plan("column", "str", true);
        skipping.skip_bad = true;
        assert!(!ids("panjang", &skipping).contains(&"skip_rows".to_string()), "sudah aktif: tidak ditawarkan lagi");
        assert!(ids("wajib", &plan("column", "str", false)).is_empty());
        assert!(fixes_for("panjang", &plan("column", "str", true)).iter().all(|f| !f.label.is_empty() && f.label != f.id));
    }

    #[test]
    fn bad_predicates_by_column_constraints() {
        let reasons = |pl: &ColPlan| bad_predicates(pl).into_iter().map(|(r, _)| r).collect::<Vec<_>>();
        assert_eq!(reasons(&plan("column", "str", true)), ["lebih dari 10 karakter"]);
        assert_eq!(reasons(&plan("column", "str", false)), ["NULL di kolom NOT NULL", "lebih dari 10 karakter"]);
        let mut d = plan("column", "date", true);
        d.target.max_len = None;
        assert_eq!(reasons(&d), ["tanggal 0000-00-00"]);
        let mut n = plan("column", "num", true);
        n.target.max_len = None;
        assert_eq!(reasons(&n), ["bukan angka"]);
        let mut ov = plan("column", "str", true);
        ov.overflow_null = Some(("`x`".into(), 10));
        assert!(reasons(&ov).is_empty(), "nilai terlalu panjang sudah diisi NULL, tidak perlu dilewati");
        let mut tr = plan("column", "str", true);
        tr.overflow_trunc = Some(("`x`".into(), 10));
        assert!(reasons(&tr).is_empty(), "nilai terlalu panjang sudah dipotong, tidak perlu dilewati");
        let (_, cond) = &bad_predicates(&plan("column", "str", true))[0];
        assert_eq!(cond, &overflow_cond("`x`", 10));
        assert_eq!(any_of(&[("a".into(), "c1".into()), ("b".into(), "c2".into())]), "IFNULL((c1), 0) OR IFNULL((c2), 0)");
    }

    #[test]
    fn csv_and_where_helpers() {
        assert_eq!(csv_field("biasa"), "biasa");
        assert_eq!(csv_field("a,b"), "\"a,b\"");
        assert_eq!(csv_field("kata \"kutip\""), "\"kata \"\"kutip\"\"\"");
        assert_eq!(csv_field("baris\nbaru"), "\"baris\nbaru\"");
        assert_eq!(csv_field("=1+1"), "'=1+1", "rumus spreadsheet dinetralkan");
        assert_eq!(csv_field("@SUM(A1)"), "'@SUM(A1)");
        assert_eq!(csv_field("-5"), "'-5");
        let mut p = Prepared {
            pk: vec![],
            has_where: false,
            qualify_base: false,
            has_joins: false,
            plans: vec![],
            issues: vec![],
            from: "`db`.`t` AS s".into(),
            select_sql: String::new(),
            src_engine: String::new(),
            tgt_engine: String::new(),
        };
        assert_eq!(where_and(&p, "c"), "`db`.`t` AS s WHERE (c)");
        p.from.push_str(" WHERE (id > 1)");
        p.has_where = true;
        assert_eq!(where_and(&p, "c"), "`db`.`t` AS s WHERE (id > 1) AND (c)");
    }

    #[test]
    fn validate_sql_expr_rules() {
        let ok = |s: &str| validate_sql_expr(s, "tgl").unwrap();
        assert_eq!(ok("  COALESCE(NULLIF(tg2, '0000-00-00'), tgl) "), "COALESCE(NULLIF(tg2, '0000-00-00'), tgl)");
        assert_eq!(ok("CASE WHEN ckd = 'Y' THEN 1 ELSE 0 END"), "CASE WHEN ckd = 'Y' THEN 1 ELSE 0 END");
        assert_eq!(ok("REPLACE(a, ';', '')"), "REPLACE(a, ';', '')");
        assert_eq!(ok("CONCAT('--SELECT', '/*', `nama`, '\\'ok\\'')"), "CONCAT('--SELECT', '/*', `nama`, '\\'ok\\'')");
        assert_eq!(ok("`select`"), "`select`");

        let bad = |s: &str| validate_sql_expr(s, "tgl").unwrap_err();
        assert!(bad("   ").contains("belum diisi"));
        assert!(bad("a; DROP TABLE x").contains("';'"));
        assert!(bad("a -- komentar").contains("komentar SQL"));
        assert!(bad("a /* komentar */").contains("komentar SQL"));
        assert!(bad("a # komentar").contains("komentar SQL"));
        assert!(bad("COALESCE(a, b").contains("tidak seimbang"));
        assert!(bad("COALESCE(a, b))").contains("berlebih"));
        assert!(bad("'belum tutup").contains("belum ditutup"));
        assert!(bad("(SELECT id FROM users LIMIT 1)").contains("'SELECT'"));
        assert!(bad("1 UNION ALL SELECT 2").contains("'UNION'"));
        assert!(bad("SLEEP(5)").contains("'SLEEP'"));
        assert!(bad("1 INTO OUTFILE '/tmp/x'").contains("'INTO'"));
    }

    #[test]
    fn expr_mode_and_bool_to_01_transform() {
        let src = HashMap::new();
        let m = Mapping {
            target: "tanggal".into(),
            mode: "expr".into(),
            expr: "COALESCE(NULLIF(tg2, '0000-00-00'), tgl)".into(),
            ..Default::default()
        };
        let (e, class) = build_expr(&m, &src).unwrap();
        assert_eq!(e, "(COALESCE(NULLIF(tg2, '0000-00-00'), tgl))");
        assert_eq!(class, "expr");

        let mut src2 = HashMap::new();
        src2.insert("ckd".to_string(), col("ckd", "str"));
        let b = Mapping {
            target: "aktif".into(),
            mode: "column".into(),
            sources: vec!["ckd".into()],
            transforms: vec!["bool_to_01".into()],
            ..Default::default()
        };
        let (be, bclass) = build_expr(&b, &src2).unwrap();
        assert_eq!(bclass, "str");
        assert!(be.contains("IN ('1', 'y', 'ya', 'yes', 'true', 't') THEN 1"), "{be}");
        assert!(be.contains("IN ('0', 'n', 'tidak', 'tdk', 'no', 'false', 'f') THEN 0 ELSE (`ckd`) END"), "{be}");
    }

    #[test]
    fn source_joins_sql_and_qualify_col_refs() {
        assert_eq!(col_ref("nama", false), "`nama`");
        assert_eq!(col_ref("nama", true), "`s`.`nama`");
        assert_eq!(col_ref("j1.alamat", true), "`j1`.`alamat`");
        assert_eq!(col_ref("j1.alamat", false), "`j1`.`alamat`");

        let base = vec![col("id", "num"), col("nik", "str"), col("kota_id", "num")];
        let mut join_cols = HashMap::new();
        join_cols.insert("peg_detail".to_string(), vec![col("nik", "str"), col("alamat", "str"), col("prop_id", "num")]);
        join_cols.insert("propinsi".to_string(), vec![col("id", "num"), col("nama", "str")]);

        let joins = vec![
            SourceJoin {
                kind: "LEFT".into(),
                table: "peg_detail".into(),
                alias: "j1".into(),
                on: vec![JoinOn { left: "nik".into(), right: "nik".into() }],
                loose: true,
            },
            SourceJoin {
                kind: "INNER".into(),
                table: "propinsi".into(),
                alias: "j2".into(),
                on: vec![JoinOn { left: "j1.prop_id".into(), right: "id".into() }],
                loose: false,
            },
        ];
        let (sql, smap) = build_source_joins_sql("legacy", &joins, &base, &join_cols).unwrap();
        assert!(sql.contains(
            "LEFT JOIN `legacy`.`peg_detail` AS `j1` ON LOWER(TRIM(CAST(`s`.`nik` AS CHAR))) = LOWER(TRIM(CAST(`j1`.`nik` AS CHAR)))"
        ));
        assert!(sql.contains("INNER JOIN `legacy`.`propinsi` AS `j2` ON `j1`.`prop_id` = `j2`.`id`"));
        assert!(smap.contains_key("nik") && smap.contains_key("j1.alamat") && smap.contains_key("j2.nama"));

        // Validasi alias & kolom yang tidak valid ditolak.
        let mut dup = joins.clone();
        dup[1].alias = "j1".into();
        assert!(build_source_joins_sql("legacy", &dup, &base, &join_cols).unwrap_err().contains("bentrok"));

        let res_s = vec![SourceJoin { alias: "s".into(), ..joins[0].clone() }];
        assert!(build_source_joins_sql("legacy", &res_s, &base, &join_cols).unwrap_err().contains("bentrok"));

        let bad_col = vec![SourceJoin { on: vec![JoinOn { left: "tidak_ada".into(), right: "nik".into() }], ..joins[0].clone() }];
        assert!(build_source_joins_sql("legacy", &bad_col, &base, &join_cols).unwrap_err().contains("tidak ada"));

        let empty_on = vec![SourceJoin { on: vec![], ..joins[0].clone() }];
        assert!(build_source_joins_sql("legacy", &empty_on, &base, &join_cols).unwrap_err().contains("minimal satu"));
    }

    #[test]
    fn source_joins_with_all_mapping_modes() {
        let base = vec![col("id", "num"), col("nama", "str"), col("nik", "str")];
        let mut join_cols = HashMap::new();
        join_cols
            .insert("peg_detail".to_string(), vec![col("nik", "str"), col("gelar", "str"), col("agama_kd", "str"), col("tgl1", "date")]);
        let joins = vec![SourceJoin {
            kind: "LEFT".into(),
            table: "peg_detail".into(),
            alias: "j1".into(),
            on: vec![JoinOn { left: "nik".into(), right: "nik".into() }],
            loose: false,
        }];
        let (_, smap) = build_source_joins_sql("legacy", &joins, &base, &join_cols).unwrap();

        let mc = Mapping {
            target: "nama_full".into(),
            mode: "concat".into(),
            sources: vec!["nama".into(), "j1.gelar".into()],
            separator: ", ".into(),
            ..Default::default()
        };
        let (ec, _) = build_expr_with(&mc, &smap, true).unwrap();
        assert_eq!(ec, "CONCAT_WS(', ', `s`.`nama`, `j1`.`gelar`)");

        let (evm, _) = valuemap_sql_with(&vm(&["j1.agama_kd"], &[("1", Some("islam"))]), &smap, true).unwrap();
        assert!(evm.contains("`j1`.`agama_kd`"));

        let (eff, _, _) = firstfilled_sql_with(
            &Mapping {
                target: "tgl".into(),
                mode: "firstfilled".into(),
                sources: vec!["nama".into(), "j1.gelar".into()],
                ..Default::default()
            },
            &smap,
            true,
        )
        .unwrap();
        assert!(eff.contains("`s`.`nama`") && eff.contains("`j1`.`gelar`"));

        let lk_m = lk(&["j1.gelar"], vec![step("tgt", "kotas", &["nama"], "id")]);
        let lres = lookup_sql_with(&lk_m, &mut 0, "legacy", "app", true).unwrap();
        assert!(lres.expr.contains("`j1`.`gelar`"));
    }

    #[test]
    fn saved_mapping_preserves_joins_and_defaults_empty() {
        let legacy_json = r#"{"id":"m1","name":"Lama","mappings":[{"target":"a","mode":"column","sources":["a"]}]}"#;
        let leg: SavedMapping = serde_json::from_str(legacy_json).unwrap();
        assert!(leg.joins.is_empty());

        let m = SavedMapping {
            id: "m2".into(),
            name: "Dengan Join".into(),
            src_table: "pegawai".into(),
            joins: vec![SourceJoin {
                kind: "LEFT".into(),
                table: "peg_detail".into(),
                alias: "j1".into(),
                on: vec![JoinOn { left: "nik".into(), right: "nik".into() }],
                loose: true,
            }],
            mappings: vec![Mapping {
                target: "alamat".into(),
                mode: "column".into(),
                sources: vec!["j1.alamat".into()],
                ..Default::default()
            }],
            ..Default::default()
        };
        let raw = serde_json::to_string(&m).unwrap();
        let back: SavedMapping = serde_json::from_str(&raw).unwrap();
        assert_eq!(back.joins, m.joins);
    }
}
