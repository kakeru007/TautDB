//! Siklus hidup versi server (End Of Life) dan penilaian "perlu segera di-upgrade?".
//!
//! Secara bawaan memakai tabel rilis resmi yang tertanam di aplikasi (`DATA_AS_OF`),
//! dan dapat diperbarui kapan saja dari `endoflife.date` atau URL katalog JSON kustom
//! (`lifecycle_cache.json` di direktori data aplikasi).

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use crate::driver::Engine;

/// Tanggal terakhir tabel siklus hidup diperiksa.
pub const DATA_AS_OF: &str = "2026-11-04";

/// (major, minor, LTS?, tanggal EOL "YYYY-MM-DD" — kosong = rilis jangka pendek tanpa tanggal tetap)
const MARIADB: &[(u32, u32, bool, &str)] = &[
    (5, 5, false, "2020-04-11"),
    (10, 0, false, "2019-03-31"),
    (10, 1, false, "2020-10-17"),
    (10, 2, false, "2022-05-23"),
    (10, 3, false, "2023-05-25"),
    (10, 4, false, "2024-06-18"),
    (10, 5, false, "2025-06-24"),
    (10, 6, true, "2026-07-06"),
    (10, 7, false, "2023-02-09"),
    (10, 8, false, "2023-05-20"),
    (10, 9, false, "2023-08-22"),
    (10, 10, false, "2023-11-17"),
    (10, 11, true, "2028-02-16"),
    (11, 0, false, "2024-06-06"),
    (11, 1, false, "2024-08-21"),
    (11, 2, false, "2024-11-21"),
    (11, 3, false, "2024-05-29"),
    (11, 4, true, "2029-05-29"),
    (11, 5, false, ""),
    (11, 6, false, ""),
    (11, 7, false, ""),
    (11, 8, true, "2028-06-04"),
];

const MYSQL: &[(u32, u32, bool, &str)] = &[
    (5, 5, false, "2018-12-31"),
    (5, 6, false, "2021-02-28"),
    (5, 7, false, "2023-10-31"),
    (8, 0, false, "2026-04-30"),
    (8, 4, true, "2032-04-30"),
];

/// Jadwal resmi PostgreSQL (postgresql.org/support/versioning/).
const POSTGRES: &[(u32, &str)] = &[
    (11, "2023-11-09"),
    (12, "2024-11-14"),
    (13, "2025-11-13"),
    (14, "2026-11-12"),
    (15, "2027-11-11"),
    (16, "2028-11-09"),
    (17, "2029-11-08"),
    (18, "2030-11-14"),
];

/// Target upgrade yang direkomendasikan: LTS dengan dukungan terpanjang
/// (11.4 juga versi tujuan yang diuji otomatis di CI aplikasi ini).
pub const RECOMMENDED_MARIADB: (u32, u32) = (11, 4);
pub const RECOMMENDED_MYSQL: (u32, u32) = (8, 4);
pub const RECOMMENDED_POSTGRES: u32 = 17;

/// Hari sebelum EOL saat status menjadi "segera".
const SOON_DAYS: i64 = 365;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Lifecycle {
    /// "10.1"
    pub series: String,
    pub vendor: String,
    pub lts: bool,
    pub eol: Option<String>,
    /// Hari tersisa sampai EOL (negatif = sudah lewat).
    pub days_left: Option<i64>,
    /// "kritis" | "segera" | "disarankan" | "terbaru" | "tidak_dikenal"
    pub status: String,
    /// 0 (aman) – 100 (harus segera di-upgrade).
    pub urgency: u8,
    pub headline: String,
    pub reasons: Vec<String>,
    /// "11.4"
    pub recommended: String,
    pub recommended_eol: String,
    pub data_as_of: String,
}

pub const DEFAULT_ENDOFLIFE_BASE: &str = "https://endoflife.date/api";
const CACHE_FILENAME: &str = "lifecycle_cache.json";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CycleEntry {
    pub series: String,
    pub major: u32,
    pub minor: u32,
    pub lts: bool,
    pub eol: String,
    #[serde(default)]
    pub latest: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LifecycleCatalog {
    pub source: String,
    #[serde(default)]
    pub source_url: Option<String>,
    pub fetched_at: String,
    pub data_as_of: String,
    pub mariadb: Vec<CycleEntry>,
    pub mysql: Vec<CycleEntry>,
    pub postgres: Vec<CycleEntry>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct LifecycleCounts {
    pub mariadb: usize,
    pub mysql: usize,
    pub postgres: usize,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct LifecycleStatus {
    pub source: String,
    pub source_url: Option<String>,
    pub fetched_at: String,
    pub data_as_of: String,
    pub recommended_mariadb: String,
    pub recommended_mariadb_eol: String,
    pub recommended_mysql: String,
    pub recommended_mysql_eol: String,
    pub recommended_postgres: String,
    pub recommended_postgres_eol: String,
    pub counts: LifecycleCounts,
}

static CATALOG_CACHE: OnceLock<Mutex<Option<(PathBuf, LifecycleCatalog)>>> = OnceLock::new();

fn cache_store() -> &'static Mutex<Option<(PathBuf, LifecycleCatalog)>> {
    CATALOG_CACHE.get_or_init(|| Mutex::new(None))
}

#[cfg(test)]
std::thread_local! {
    static TEST_CACHE_DIR: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

fn cache_path() -> PathBuf {
    #[cfg(test)]
    if let Some(dir) = TEST_CACHE_DIR.with(|c| c.borrow().clone()) {
        return dir.join(CACHE_FILENAME);
    }
    crate::store::app_dir().join(CACHE_FILENAME)
}

fn date(s: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d").ok()
}

fn builtin_entries(table: &[(u32, u32, bool, &str)]) -> Vec<CycleEntry> {
    table
        .iter()
        .map(|&(major, minor, lts, eol)| CycleEntry {
            series: format!("{major}.{minor}"),
            major,
            minor,
            lts,
            eol: eol.to_string(),
            latest: None,
        })
        .collect()
}

fn builtin_catalog() -> LifecycleCatalog {
    LifecycleCatalog {
        source: "bawaan".into(),
        source_url: None,
        fetched_at: String::new(),
        data_as_of: DATA_AS_OF.into(),
        mariadb: builtin_entries(MARIADB),
        mysql: builtin_entries(MYSQL),
        postgres: POSTGRES
            .iter()
            .map(|&(major, eol)| CycleEntry { series: major.to_string(), major, minor: 0, lts: true, eol: eol.to_string(), latest: None })
            .collect(),
    }
}

fn active_catalog() -> LifecycleCatalog {
    let path = cache_path();
    let mut guard = cache_store().lock().unwrap_or_else(|e| e.into_inner());
    if let Some((cached_path, cat)) = guard.as_ref() {
        if *cached_path == path {
            return cat.clone();
        }
    }
    let cat = std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str::<LifecycleCatalog>(&s).ok())
        .filter(|c| !c.mariadb.is_empty() && !c.mysql.is_empty() && !c.postgres.is_empty())
        .unwrap_or_else(builtin_catalog);
    *guard = Some((path, cat.clone()));
    cat
}

fn save_catalog(cat: &LifecycleCatalog) -> Result<(), String> {
    let path = cache_path();
    let json = serde_json::to_string_pretty(cat).map_err(|e| format!("Gagal serialisasi katalog LTS: {e}"))?;
    crate::store::write_private(&path, &json)?;
    *cache_store().lock().unwrap_or_else(|e| e.into_inner()) = Some((path, cat.clone()));
    Ok(())
}

fn find_in_entries(entries: &[CycleEntry], major: u32, minor: u32) -> Option<(bool, String)> {
    entries.iter().find(|e| e.major == major && e.minor == minor).map(|e| (e.lts, e.eol.clone()))
}

fn find_pg_entry(entries: &[CycleEntry], major: u32) -> Option<String> {
    entries.iter().find(|e| e.major == major).map(|e| e.eol.clone())
}

fn pick_best_lts(entries: &[CycleEntry], today: NaiveDate, builtin_rec: (u32, u32)) -> ((u32, u32), String) {
    let mut candidates: Vec<&CycleEntry> = entries.iter().filter(|e| e.lts && date(&e.eol).is_some_and(|d| d >= today)).collect();
    if candidates.is_empty() {
        candidates = entries.iter().filter(|e| e.lts && date(&e.eol).is_some()).collect();
    }
    if let Some(best) = candidates.into_iter().max_by_key(|e| (date(&e.eol), e.major, e.minor)) {
        return ((best.major, best.minor), best.eol.clone());
    }
    let eol = find_in_entries(entries, builtin_rec.0, builtin_rec.1).map(|(_, e)| e).unwrap_or_default();
    (builtin_rec, eol)
}

fn pick_best_pg(entries: &[CycleEntry], today: NaiveDate) -> (u32, String) {
    let mut candidates: Vec<&CycleEntry> = entries.iter().filter(|e| date(&e.eol).is_some_and(|d| d >= today)).collect();
    if candidates.is_empty() {
        candidates = entries.iter().filter(|e| date(&e.eol).is_some()).collect();
    }
    if let Some(best) = candidates.into_iter().max_by_key(|e| (date(&e.eol), e.major)) {
        return (best.major, best.eol.clone());
    }
    let eol = find_pg_entry(entries, RECOMMENDED_POSTGRES).unwrap_or_default();
    (RECOMMENDED_POSTGRES, eol)
}

fn recommended_in_catalog(cat: &LifecycleCatalog, engine: Engine, today: NaiveDate) -> Option<(String, String)> {
    match engine {
        Engine::MariaDb => {
            if cat.source == "bawaan" {
                let eol = find_in_entries(&cat.mariadb, RECOMMENDED_MARIADB.0, RECOMMENDED_MARIADB.1).map(|(_, e)| e).unwrap_or_default();
                Some((format!("{}.{}", RECOMMENDED_MARIADB.0, RECOMMENDED_MARIADB.1), eol))
            } else {
                let (ver, eol) = pick_best_lts(&cat.mariadb, today, RECOMMENDED_MARIADB);
                Some((format!("{}.{}", ver.0, ver.1), eol))
            }
        }
        Engine::MySql => {
            if cat.source == "bawaan" {
                let eol = find_in_entries(&cat.mysql, RECOMMENDED_MYSQL.0, RECOMMENDED_MYSQL.1).map(|(_, e)| e).unwrap_or_default();
                Some((format!("{}.{}", RECOMMENDED_MYSQL.0, RECOMMENDED_MYSQL.1), eol))
            } else {
                let (ver, eol) = pick_best_lts(&cat.mysql, today, RECOMMENDED_MYSQL);
                Some((format!("{}.{}", ver.0, ver.1), eol))
            }
        }
        Engine::Postgres => {
            if cat.source == "bawaan" {
                let eol = find_pg_entry(&cat.postgres, RECOMMENDED_POSTGRES).unwrap_or_default();
                Some((RECOMMENDED_POSTGRES.to_string(), eol))
            } else {
                let (ver, eol) = pick_best_pg(&cat.postgres, today);
                Some((ver.to_string(), eol))
            }
        }
        Engine::Sqlite => None,
    }
}

/// Kembalikan `(versi_target, tanggal_eol)` LTS terbaik yang direkomendasikan untuk engine terkait.
pub fn recommended_for(engine: Engine) -> Option<(String, String)> {
    recommended_in_catalog(&active_catalog(), engine, chrono::Local::now().date_naive())
}

pub fn status() -> LifecycleStatus {
    let cat = active_catalog();
    let today = chrono::Local::now().date_naive();
    let (rec_maria, rec_maria_eol) = recommended_in_catalog(&cat, Engine::MariaDb, today).unwrap_or_default();
    let (rec_mysql, rec_mysql_eol) = recommended_in_catalog(&cat, Engine::MySql, today).unwrap_or_default();
    let (rec_pg, rec_pg_eol) = recommended_in_catalog(&cat, Engine::Postgres, today).unwrap_or_default();
    LifecycleStatus {
        source: cat.source,
        source_url: cat.source_url,
        fetched_at: cat.fetched_at,
        data_as_of: cat.data_as_of,
        recommended_mariadb: rec_maria,
        recommended_mariadb_eol: rec_maria_eol,
        recommended_mysql: rec_mysql,
        recommended_mysql_eol: rec_mysql_eol,
        recommended_postgres: rec_pg,
        recommended_postgres_eol: rec_pg_eol,
        counts: LifecycleCounts { mariadb: cat.mariadb.len(), mysql: cat.mysql.len(), postgres: cat.postgres.len() },
    }
}

fn parse_series_pair(raw: &str) -> Option<(u32, u32)> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let mut parts = s.split('.');
    let major: u32 = parts.next()?.parse().ok()?;
    let minor: u32 = match parts.next() {
        Some(p) => p.parse().ok()?,
        None => 0,
    };
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor))
}

fn parse_lts_value(v: Option<&Value>, engine: Engine) -> bool {
    if matches!(engine, Engine::Postgres) {
        return true;
    }
    match v {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("false")
        }
        _ => false,
    }
}

fn parse_eol_value(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) if date(s).is_some() => s.trim().to_string(),
        _ => String::new(),
    }
}

fn parse_latest_value(v: Option<&Value>) -> Option<String> {
    v.and_then(|x| x.as_str()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn parse_endoflife_items(engine: Engine, items: &[Value]) -> Vec<CycleEntry> {
    let mut out = Vec::new();
    for item in items {
        let Some(obj) = item.as_object() else { continue };
        let series_raw = obj.get("cycle").or_else(|| obj.get("series")).and_then(|v| match v {
            Value::String(s) => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        });
        let Some(series_str) = series_raw else { continue };
        let (major, minor) =
            if let (Some(maj), Some(min)) = (obj.get("major").and_then(|v| v.as_u64()), obj.get("minor").and_then(|v| v.as_u64())) {
                (maj as u32, min as u32)
            } else if let Some(pair) = parse_series_pair(&series_str) {
                pair
            } else {
                continue;
            };
        let normalized_series = if matches!(engine, Engine::Postgres) { major.to_string() } else { format!("{major}.{minor}") };
        out.push(CycleEntry {
            series: normalized_series,
            major,
            minor: if matches!(engine, Engine::Postgres) { 0 } else { minor },
            lts: parse_lts_value(obj.get("lts"), engine),
            eol: parse_eol_value(obj.get("eol")),
            latest: parse_latest_value(obj.get("latest")),
        });
    }
    out
}

/// Parse JSON array resmi `endoflife.date` untuk engine tertentu.
pub fn parse_endoflife_json(engine: Engine, raw: &str) -> Result<Vec<CycleEntry>, String> {
    let val: Value = serde_json::from_str(raw).map_err(|e| format!("Format JSON tidak valid: {e}"))?;
    let arr = val.as_array().ok_or_else(|| "Respons endoflife.date harus berupa array JSON.".to_string())?;
    let parsed = parse_endoflife_items(engine, arr);
    if parsed.is_empty() {
        return Err("Tidak ada entri versi valid di payload JSON.".into());
    }
    Ok(parsed)
}

fn parse_custom_catalog(raw: &str, url: &str) -> Result<LifecycleCatalog, String> {
    let val: Value = serde_json::from_str(raw).map_err(|e| format!("Format JSON katalog kustom tidak valid: {e}"))?;
    let obj =
        val.as_object().ok_or_else(|| "Katalog JSON kustom harus berupa objek JSON dengan kunci mariadb/mysql/postgres.".to_string())?;
    let base = builtin_catalog();
    let mariadb =
        obj.get("mariadb").and_then(|v| v.as_array()).map(|a| parse_endoflife_items(Engine::MariaDb, a)).filter(|v| !v.is_empty());
    let mysql = obj.get("mysql").and_then(|v| v.as_array()).map(|a| parse_endoflife_items(Engine::MySql, a)).filter(|v| !v.is_empty());
    let postgres = obj
        .get("postgres")
        .or_else(|| obj.get("postgresql"))
        .and_then(|v| v.as_array())
        .map(|a| parse_endoflife_items(Engine::Postgres, a))
        .filter(|v| !v.is_empty());

    if mariadb.is_none() && mysql.is_none() && postgres.is_none() {
        return Err("Katalog JSON harus memiliki minimal satu daftar versi (mariadb, mysql, atau postgres).".into());
    }

    let now = chrono::Local::now();
    let data_as_of = obj
        .get("data_as_of")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| now.format("%Y-%m-%d").to_string());
    let source = obj
        .get("source")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| "url-kustom".to_string());

    Ok(LifecycleCatalog {
        source,
        source_url: Some(url.to_string()),
        fetched_at: now.to_rfc3339(),
        data_as_of,
        mariadb: mariadb.unwrap_or(base.mariadb),
        mysql: mysql.unwrap_or(base.mysql),
        postgres: postgres.unwrap_or(base.postgres),
    })
}

pub fn validate_url(raw: &str) -> Result<String, String> {
    let url = raw.trim();
    if url.is_empty() {
        return Err("URL katalog tidak boleh kosong.".into());
    }
    if url.len() > 1024 {
        return Err("URL katalog terlalu panjang (maks 1024 karakter).".into());
    }
    if url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("URL tidak boleh mengandung spasi atau karakter kontrol.".into());
    }
    let rest = if let Some(r) = url.strip_prefix("https://") {
        r
    } else if let Some(r) = url.strip_prefix("http://") {
        r
    } else {
        return Err("URL harus diawali http:// atau https://.".into());
    };
    let host = rest.split('/').next().unwrap_or("");
    if host.is_empty() || host.starts_with(':') || host.contains('@') {
        return Err("Host pada URL katalog tidak valid.".into());
    }
    Ok(url.to_string())
}

fn fetch_url(url: &str) -> Result<String, String> {
    let clean = validate_url(url)?;
    let out = crate::bg_cmd("curl")
        .args(["-fsSL", "--proto", "=https,http", "--connect-timeout", "5", "--max-time", "12", &clean])
        .output()
        .map_err(|e| format!("Gagal menjalankan curl untuk mengambil data LTS: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            format!("Gagal mengunduh dari {clean} (kode keluar {:?}).", out.status.code())
        } else {
            format!("Gagal mengunduh dari {clean}: {stderr}")
        });
    }
    String::from_utf8(out.stdout).map_err(|_| "Respons server bukan teks UTF-8 yang valid.".into())
}

fn fetch_endoflife_mirror<F>(
    base_url: &str,
    source_name: &str,
    record_url: Option<String>,
    fetcher: &mut F,
) -> Result<LifecycleCatalog, String>
where
    F: FnMut(&str) -> Result<String, String>,
{
    let base = base_url.trim_end_matches('/');
    let maria_raw = fetcher(&format!("{base}/mariadb.json"))?;
    let mysql_raw = fetcher(&format!("{base}/mysql.json"))?;
    let pg_raw = fetcher(&format!("{base}/postgresql.json"))?;
    let mariadb = parse_endoflife_json(Engine::MariaDb, &maria_raw)?;
    let mysql = parse_endoflife_json(Engine::MySql, &mysql_raw)?;
    let postgres = parse_endoflife_json(Engine::Postgres, &pg_raw)?;
    let now = chrono::Local::now();
    Ok(LifecycleCatalog {
        source: source_name.to_string(),
        source_url: record_url,
        fetched_at: now.to_rfc3339(),
        data_as_of: now.format("%Y-%m-%d").to_string(),
        mariadb,
        mysql,
        postgres,
    })
}

fn refresh_with_fetcher<F>(custom_url: Option<&str>, mut fetcher: F) -> Result<LifecycleStatus, String>
where
    F: FnMut(&str) -> Result<String, String>,
{
    let url_opt = custom_url.map(str::trim).filter(|s| !s.is_empty());
    let cat = match url_opt {
        None => fetch_endoflife_mirror(DEFAULT_ENDOFLIFE_BASE, "endoflife.date", Some(DEFAULT_ENDOFLIFE_BASE.into()), &mut fetcher)?,
        Some(raw_url) => {
            let clean = validate_url(raw_url)?;
            if clean.ends_with(".json") {
                let body = fetcher(&clean)?;
                parse_custom_catalog(&body, &clean)?
            } else {
                match fetcher(&clean) {
                    Ok(body) => match parse_custom_catalog(&body, &clean) {
                        Ok(c) => c,
                        Err(_) => fetch_endoflife_mirror(&clean, "mirror-kustom", Some(clean.clone()), &mut fetcher)?,
                    },
                    Err(_) => fetch_endoflife_mirror(&clean, "mirror-kustom", Some(clean.clone()), &mut fetcher)?,
                }
            }
        }
    };
    save_catalog(&cat)?;
    Ok(status())
}

/// Perbarui katalog LTS & EOL dari `endoflife.date` (bila URL kosong) atau dari URL JSON kustom / mirror.
pub fn refresh(custom_url: Option<&str>) -> Result<LifecycleStatus, String> {
    refresh_with_fetcher(custom_url, fetch_url)
}

/// Hapus cache unduhan LTS dan kembalikan ke katalog bawaan aplikasi.
pub fn reset() -> Result<LifecycleStatus, String> {
    let path = cache_path();
    if path.exists() {
        std::fs::remove_file(&path).map_err(|e| format!("Gagal menghapus cache LTS: {e}"))?;
    }
    *cache_store().lock().unwrap_or_else(|e| e.into_inner()) = None;
    Ok(status())
}

/// Nilai siklus hidup sebuah versi pada tanggal `today` memakai tabel bawaan.
pub fn assess(major: u32, minor: u32, is_mariadb: bool, today: NaiveDate) -> Lifecycle {
    assess_with_catalog(major, minor, is_mariadb, today, &builtin_catalog())
}

fn assess_with_catalog(major: u32, minor: u32, is_mariadb: bool, today: NaiveDate, cat: &LifecycleCatalog) -> Lifecycle {
    let (entries, engine, vendor) =
        if is_mariadb { (&cat.mariadb, Engine::MariaDb, "MariaDB") } else { (&cat.mysql, Engine::MySql, "MySQL") };
    let (recommended, rec_eol) = recommended_in_catalog(cat, engine, today).unwrap_or_default();
    let rec_pair = parse_series_pair(&recommended).unwrap_or(if is_mariadb { RECOMMENDED_MARIADB } else { RECOMMENDED_MYSQL });
    let series = format!("{major}.{minor}");
    let mut out = Lifecycle {
        series: series.clone(),
        vendor: vendor.into(),
        lts: false,
        eol: None,
        days_left: None,
        status: "tidak_dikenal".into(),
        urgency: 0,
        headline: String::new(),
        reasons: Vec::new(),
        recommended: recommended.clone(),
        recommended_eol: rec_eol.clone(),
        data_as_of: cat.data_as_of.clone(),
    };

    let Some((lts, eol)) = find_in_entries(entries, major, minor) else {
        if (major, minor) > rec_pair {
            out.headline = format!("{vendor} {series} lebih baru dari data siklus hidup aplikasi ({}).", cat.data_as_of);
            out.reasons.push(format!(
                "Pastikan seri ini masih didukung vendor. Bila bukan rilis LTS, pertimbangkan {vendor} {recommended} LTS untuk produksi."
            ));
        } else {
            out.status = "kritis".into();
            out.urgency = 90;
            out.headline = format!("{vendor} {series} sangat lama dan tidak lagi didukung.");
            out.reasons.push(format!("Upgrade ke {vendor} {recommended} LTS."));
        }
        return out;
    };
    out.lts = lts;
    out.eol = (!eol.is_empty()).then(|| eol.clone());
    let days_left = date(&eol).map(|d| (d - today).num_days());
    out.days_left = days_left;
    let is_rec = (major, minor) == rec_pair;

    match days_left {
        Some(d) if d < 0 => {
            out.status = "kritis".into();
            let years = (-d) as f64 / 365.25;
            out.urgency = (80.0 + years * 4.0).min(100.0) as u8;
            out.headline = format!("{vendor} {series} sudah End Of Life sejak {eol} — HARUS segera di-upgrade.");
            out.reasons.push(format!(
                "Tidak ada lagi patch keamanan & perbaikan bug sejak {eol} ({} hari lalu). Celah keamanan yang ditemukan setelahnya tidak akan diperbaiki.",
                -d
            ));
        }
        Some(d) if d <= SOON_DAYS => {
            out.status = "segera".into();
            out.urgency = (70 - (d * 20 / SOON_DAYS)) as u8;
            out.headline = format!("{vendor} {series} berakhir dukungannya {eol} ({d} hari lagi) — jadwalkan upgrade sekarang.");
            out.reasons.push("Upgrade butuh waktu uji; mulai sebelum dukungan berakhir.".into());
        }
        None => {
            out.status = "segera".into();
            out.urgency = 60;
            out.headline = format!("{vendor} {series} adalah rilis jangka pendek (bukan LTS).");
            out.reasons.push(
                "Rilis jangka pendek hanya didukung sampai rilis berikutnya keluar — tidak cocok untuk produksi jangka panjang.".into(),
            );
        }
        Some(d) if is_rec => {
            out.status = "terbaru".into();
            out.urgency = 0;
            out.headline = format!("{vendor} {series} LTS — versi yang direkomendasikan, didukung sampai {eol}.");
            out.reasons.push(format!("Sisa dukungan ±{:.1} tahun. Cukup pasang rilis patch terbaru seri {series}.", d as f64 / 365.25));
        }
        Some(d) => {
            out.status = "disarankan".into();
            out.urgency = if lts { 25 } else { 40 };
            out.headline = format!("{vendor} {series} masih didukung sampai {eol}; tersedia {recommended} LTS yang lebih baru.");
            out.reasons.push(format!("Sisa dukungan ±{:.1} tahun. Upgrade bisa dijadwalkan dengan tenang.", d as f64 / 365.25));
        }
    }
    if !lts && out.eol.is_some() && out.status != "kritis" {
        out.reasons.push("Bukan rilis LTS: masa dukungannya lebih pendek.".into());
    }
    if !is_rec {
        out.reasons.push(format!(
            "Rekomendasi: {vendor} {recommended} LTS (didukung sampai {rec_eol}). Upgrade dilakukan mandiri: siapkan server versi baru, lalu pindahkan datanya dengan Clone Database (server lama hanya dibaca)."
        ));
    }
    if !is_mariadb {
        out.reasons.push("Server MySQL: aplikasi ini dioptimalkan untuk MariaDB; pindah vendor perlu audit tambahan.".into());
    }
    out
}

pub fn assess_today(major: u32, minor: u32, is_mariadb: bool) -> Lifecycle {
    assess_with_catalog(major, minor, is_mariadb, chrono::Local::now().date_naive(), &active_catalog())
}

pub fn assess_pg(major: u32, today: NaiveDate) -> Lifecycle {
    assess_pg_with_catalog(major, today, &builtin_catalog())
}

fn assess_pg_with_catalog(major: u32, today: NaiveDate, cat: &LifecycleCatalog) -> Lifecycle {
    let (recommended, rec_eol) = recommended_in_catalog(cat, Engine::Postgres, today).unwrap_or_default();
    let rec: u32 = recommended.parse().unwrap_or(RECOMMENDED_POSTGRES);
    let series = major.to_string();
    let mut out = Lifecycle {
        series: series.clone(),
        vendor: "PostgreSQL".into(),
        lts: true,
        eol: None,
        days_left: None,
        status: "tidak_dikenal".into(),
        urgency: 0,
        headline: String::new(),
        reasons: Vec::new(),
        recommended: recommended.clone(),
        recommended_eol: rec_eol.clone(),
        data_as_of: cat.data_as_of.clone(),
    };
    let Some(eol) = find_pg_entry(&cat.postgres, major) else {
        if major > rec {
            out.status = "terbaru".into();
            out.headline = format!("PostgreSQL {series} lebih baru dari data siklus hidup aplikasi ({}).", cat.data_as_of);
            out.reasons.push("Pastikan rilis minor keamanan terbaru terpasang.".into());
        } else {
            out.status = "kritis".into();
            out.urgency = 90;
            out.headline = format!("PostgreSQL {series} sangat lama dan tidak lagi didukung.");
            out.reasons.push(format!("Upgrade ke PostgreSQL {recommended}."));
        }
        return out;
    };
    out.eol = (!eol.is_empty()).then(|| eol.clone());
    let days_left = date(&eol).map(|d| (d - today).num_days());
    out.days_left = days_left;
    let is_rec = major >= rec;
    match days_left {
        Some(d) if d < 0 => {
            out.status = "kritis".into();
            let years = (-d) as f64 / 365.25;
            out.urgency = (80.0 + years * 4.0).min(100.0) as u8;
            out.headline = format!("PostgreSQL {series} sudah End Of Life sejak {eol} — HARUS segera di-upgrade.");
            out.reasons.push(format!("Tidak ada lagi patch keamanan sejak {eol} ({} hari lalu).", -d));
        }
        Some(d) if d <= SOON_DAYS => {
            out.status = "segera".into();
            out.urgency = (70 - (d * 20 / SOON_DAYS)) as u8;
            out.headline = format!("PostgreSQL {series} berakhir dukungannya {eol} ({d} hari lagi) — jadwalkan upgrade sekarang.");
            out.reasons.push("Upgrade mayor PostgreSQL membutuhkan pg_upgrade atau dump/restore; uji di staging lebih dulu.".into());
        }
        Some(d) if is_rec => {
            out.status = "terbaru".into();
            out.urgency = 0;
            out.headline = format!("PostgreSQL {series} — didukung resmi sampai {eol}.");
            out.reasons.push(format!("Sisa dukungan ±{:.1} tahun. Cukup perbarui rilis minor secara berkala.", d as f64 / 365.25));
        }
        Some(d) => {
            out.status = "disarankan".into();
            out.urgency = 25;
            out.headline = format!("PostgreSQL {series} masih didukung sampai {eol}; tersedia PostgreSQL {recommended} yang lebih baru.");
            out.reasons.push(format!("Sisa dukungan ±{:.1} tahun. Upgrade bisa dijadwalkan dengan tenang.", d as f64 / 365.25));
        }
        None => {}
    }
    if !is_rec {
        out.reasons.push(format!("Rekomendasi: PostgreSQL {recommended} (didukung sampai {rec_eol})."));
    }
    out
}

pub fn assess_for_engine(engine: Engine, major: u32, minor: u32) -> Option<Lifecycle> {
    let cat = active_catalog();
    let today = chrono::Local::now().date_naive();
    match engine {
        Engine::MariaDb => Some(assess_with_catalog(major, minor, true, today, &cat)),
        Engine::MySql => Some(assess_with_catalog(major, minor, false, today, &cat)),
        Engine::Postgres => Some(assess_pg_with_catalog(major, today, &cat)),
        Engine::Sqlite => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> NaiveDate {
        date(s).unwrap()
    }

    #[test]
    fn eol_version_is_critical() {
        let l = assess(10, 1, true, d("2026-11-04"));
        assert_eq!(l.status, "kritis");
        assert!(l.urgency >= 80);
        assert!(l.days_left.unwrap() < 0);
        assert_eq!(l.recommended, "11.4");
    }

    #[test]
    fn near_eol_is_soon() {
        let l = assess(10, 6, true, d("2026-03-01"));
        assert_eq!(l.status, "segera");
        assert!(l.lts);
        assert!(l.urgency >= 50 && l.urgency <= 70, "{}", l.urgency);
    }

    #[test]
    fn supported_lts_is_advised_and_recommended_is_latest() {
        assert_eq!(assess(10, 11, true, d("2026-11-04")).status, "disarankan");
        let rec = assess(11, 4, true, d("2026-11-04"));
        assert_eq!(rec.status, "terbaru");
        assert_eq!(rec.urgency, 0);
    }

    #[test]
    fn short_term_and_unknown() {
        assert_eq!(assess(11, 6, true, d("2026-11-04")).status, "segera");
        assert_eq!(assess(12, 3, true, d("2026-11-04")).status, "tidak_dikenal");
        assert_eq!(assess(5, 1, false, d("2026-11-04")).status, "kritis"); // MySQL lama yang tidak ada di tabel
        assert_eq!(assess(5, 7, false, d("2026-11-04")).status, "kritis");
        assert_eq!(assess(8, 4, false, d("2026-11-04")).status, "terbaru");
    }

    #[test]
    fn postgres_and_sqlite_lifecycle() {
        assert_eq!(assess_pg(12, d("2026-11-04")).status, "kritis");
        assert_eq!(assess_pg(14, d("2026-11-04")).status, "segera");
        assert_eq!(assess_pg(16, d("2026-11-04")).status, "disarankan");
        assert_eq!(assess_pg(17, d("2026-11-04")).status, "terbaru");
        assert_eq!(assess_pg(18, d("2026-11-04")).status, "terbaru");
        assert!(assess_for_engine(crate::driver::Engine::Sqlite, 3, 46).is_none());
    }

    #[test]
    fn endoflife_parser_handles_bool_and_string_lts() {
        let raw = r#"[
            {"cycle":"11.8","lts":"2025-06-04","eol":"2030-06-04","latest":"11.8.1"},
            {"cycle":"11.4","lts":true,"eol":"2029-05-29","latest":"11.4.5"},
            {"cycle":"11.6","lts":false,"eol":false,"latest":"11.6.2"}
        ]"#;
        let items = parse_endoflife_json(Engine::MariaDb, raw).unwrap();
        assert_eq!(items.len(), 3);
        assert!(items[0].lts);
        assert_eq!(items[0].eol, "2030-06-04");
        assert!(items[1].lts);
        assert!(!items[2].lts);
        assert_eq!(items[2].eol, "");

        let (rec, rec_eol) = pick_best_lts(&items, d("2026-11-04"), RECOMMENDED_MARIADB);
        assert_eq!(rec, (11, 8));
        assert_eq!(rec_eol, "2030-06-04");
    }

    #[test]
    fn rejects_invalid_lifecycle_url() {
        assert!(validate_url("").is_err());
        assert!(validate_url("file:///etc/passwd").is_err());
        assert!(validate_url("ftp://example.com/a.json").is_err());
        assert!(validate_url("https://bad host/a.json").is_err());
        assert!(validate_url("https://user@example.com/a.json").is_err());
        assert_eq!(validate_url("  https://endoflife.date/api  ").unwrap(), "https://endoflife.date/api");
    }

    #[test]
    fn refresh_with_mock_http_and_reset() {
        let dir = std::env::temp_dir().join(format!("ads_lts_test_{}_{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::create_dir_all(&dir);
        struct ResetGuard(PathBuf);
        impl Drop for ResetGuard {
            fn drop(&mut self) {
                let _ = reset();
                TEST_CACHE_DIR.with(|c| *c.borrow_mut() = None);
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        TEST_CACHE_DIR.with(|c| *c.borrow_mut() = Some(dir.clone()));
        let _guard = ResetGuard(dir);

        let st = refresh_with_fetcher(Some("https://mirror.contoh.local/catalog.json"), |u| {
            assert_eq!(u, "https://mirror.contoh.local/catalog.json");
            Ok(r#"{
                "source": "mock-mirror",
                "data_as_of": "2026-12-01",
                "mariadb": [{"cycle": "11.8", "lts": true, "eol": "2030-06-04"}],
                "mysql": [{"cycle": "8.4", "lts": true, "eol": "2032-04-30"}],
                "postgres": [{"cycle": "18", "eol": "2030-11-14"}]
            }"#
            .into())
        })
        .unwrap();
        assert_eq!(st.source, "mock-mirror");
        assert_eq!(st.recommended_mariadb, "11.8");
        assert_eq!(st.recommended_postgres, "18");
        assert_eq!(recommended_for(Engine::MariaDb).unwrap().0, "11.8");

        // Juga uji mirror base-URL gaya endoflife.date
        let st_mirror = refresh_with_fetcher(Some("https://mirror.contoh.local/api"), |u| match u {
            "https://mirror.contoh.local/api" => Err("not single doc".into()),
            "https://mirror.contoh.local/api/mariadb.json" => Ok(r#"[{"cycle":"11.4","lts":true,"eol":"2029-05-29"}]"#.into()),
            "https://mirror.contoh.local/api/mysql.json" => Ok(r#"[{"cycle":"8.4","lts":"2024-04-30","eol":"2032-04-30"}]"#.into()),
            "https://mirror.contoh.local/api/postgresql.json" => Ok(r#"[{"cycle":"17","eol":"2029-11-08"}]"#.into()),
            other => Err(format!("unexpected url {other}")),
        })
        .unwrap();
        assert_eq!(st_mirror.source, "mirror-kustom");
        assert_eq!(st_mirror.recommended_mariadb, "11.4");
        assert_eq!(st_mirror.recommended_postgres, "17");

        let st_reset = reset().unwrap();
        assert_eq!(st_reset.source, "bawaan");
        assert_eq!(st_reset.recommended_mariadb, "11.4");
        assert_eq!(st_reset.recommended_postgres, "17");
    }
}
