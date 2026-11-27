//! Penyimpanan profil koneksi & laporan.
//! - Profil koneksi (tanpa password) disimpan di ~/Library/Application Support/AcidatamaDBStudio/connections.json
//! - Password disimpan di macOS Keychain (service "id.acidatama.dbstudio", account = id koneksi)
//! - Setiap transfer / audit / clone menulis laporan JSON ke folder reports/ sebagai jejak audit.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

/// Cache password di memori proses agar Keychain tidak dibaca di setiap perintah.
fn secret_cache() -> &'static Mutex<HashMap<String, String>> {
    static C: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

/// ADS_MEMORY_SECRETS=1 (dipakai bridge pengujian UI): password hanya disimpan di memori,
/// tidak pernah ke Keychain ataupun ke disk.
fn memory_only() -> bool {
    std::env::var("ADS_MEMORY_SECRETS").ok().as_deref() == Some("1")
}

const KEYCHAIN_SERVICE: &str = "id.acidatama.dbstudio";

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ConnConfig {
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    /// Hanya diisi saat menyimpan / tes koneksi dari UI. Tidak pernah ditulis ke disk.
    #[serde(default, skip_serializing)]
    pub pass: String,
    #[serde(default)]
    pub default_db: String,
    /// Lama (sebelum ada `tls_mode`): true = TLS tanpa verifikasi.
    #[serde(default)]
    pub tls: bool,
    /// "off" | "verify" (rantai sertifikat + nama host) | "verify_ca" (rantai saja) | "insecure" (tanpa verifikasi)
    #[serde(default)]
    pub tls_mode: String,
    /// File CA (PEM/DER) untuk server dengan sertifikat internal. Kosong = trust store macOS.
    #[serde(default)]
    pub tls_ca: String,
    /// "source" | "target" | "both" — label bantu di UI.
    #[serde(default)]
    pub role: String,
    /// "" | "prod" | "staging" | "dev" — penanda warna lingkungan di UI.
    #[serde(default)]
    pub env: String,
}

#[cfg(test)]
pub static TEST_CONNS: std::sync::Mutex<Vec<ConnConfig>> = std::sync::Mutex::new(Vec::new());

impl ConnConfig {
    pub fn tls_effective(&self) -> &str {
        match self.tls_mode.as_str() {
            "" => {
                if self.tls {
                    "insecure"
                } else {
                    "off"
                }
            }
            m => m,
        }
    }
}

pub fn app_dir() -> PathBuf {
    #[cfg(test)]
    let base = std::env::temp_dir().join("ads_test");
    #[cfg(not(test))]
    let base = match std::env::var("ADS_DATA_DIR") {
        Ok(d) if !d.is_empty() => PathBuf::from(d),
        _ => dirs::data_dir().unwrap_or_else(|| PathBuf::from(".")),
    };
    let dir = base.join("AcidatamaDBStudio");
    let _ = fs::create_dir_all(dir.join("reports"));
    dir
}

fn conn_file() -> PathBuf {
    app_dir().join("connections.json")
}

pub fn list() -> Vec<ConnConfig> {
    fs::read_to_string(conn_file()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

/// ID unik: waktu (ns) + penghitung proses — tidak bisa kembar walau dibuat di milidetik yang sama.
pub fn new_id(prefix: &str) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let ns = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("{prefix}_{ns:x}{:04x}", SEQ.fetch_add(1, Ordering::Relaxed) & 0xffff)
}

/// Tulis file yang hanya bisa dibaca pemilik (0600).
pub fn write_private(path: &std::path::Path, content: &str) -> Result<(), String> {
    fs::write(path, content).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

fn write_all(conns: &[ConnConfig]) -> Result<(), String> {
    let s = serde_json::to_string_pretty(conns).map_err(|e| e.to_string())?;
    write_private(&conn_file(), &s)
}

fn keychain(id: &str) -> Result<keyring::Entry, String> {
    keyring::Entry::new(KEYCHAIN_SERVICE, id).map_err(|e| format!("Keychain: {e}"))
}

// ---- Rahasia generik (Keychain; memori saja di mode pengujian)

pub fn secret_get(account: &str) -> Result<String, String> {
    get_password(account)
}

pub fn secret_set(account: &str, value: &str) -> Result<(), String> {
    if !memory_only() {
        keychain(account)?.set_password(value).map_err(|e| format!("Gagal menyimpan ke Keychain: {e}"))?;
    }
    secret_cache().lock().unwrap().insert(account.to_string(), value.to_string());
    Ok(())
}

pub fn secret_delete(account: &str) -> Result<(), String> {
    secret_cache().lock().unwrap().remove(account);
    if !memory_only() {
        if let Ok(e) = keychain(account) {
            match e.delete_credential() {
                Ok(_) | Err(keyring::Error::NoEntry) => {}
                Err(e) => return Err(format!("Gagal menghapus dari Keychain: {e}")),
            }
        }
    }
    Ok(())
}

pub fn get_password(id: &str) -> Result<String, String> {
    if let Some(p) = secret_cache().lock().unwrap().get(id) {
        return Ok(p.clone());
    }
    if memory_only() {
        return Ok(String::new());
    }
    let p = match keychain(id)?.get_password() {
        Ok(p) => p,
        Err(keyring::Error::NoEntry) => String::new(),
        Err(e) => return Err(format!("Gagal membaca password dari Keychain: {e}")),
    };
    secret_cache().lock().unwrap().insert(id.to_string(), p.clone());
    Ok(p)
}

/// Simpan profil. Password baru hanya ditulis ke Keychain bila diisi;
/// jika kosong, password lama di Keychain dipertahankan.
pub fn save(mut c: ConnConfig) -> Result<ConnConfig, String> {
    if c.name.trim().is_empty() || c.host.trim().is_empty() || c.user.trim().is_empty() {
        return Err("Nama, host, dan user wajib diisi.".into());
    }
    validate_tls(&c)?;
    c.tls = c.tls_effective() != "off";
    c.env = match c.env.trim() {
        "prod" | "staging" | "dev" => c.env.trim().to_string(),
        _ => String::new(),
    };
    if c.id.is_empty() {
        c.id = new_id("conn");
    }
    if !c.pass.is_empty() {
        if !memory_only() {
            keychain(&c.id)?.set_password(&c.pass).map_err(|e| format!("Gagal menyimpan password ke Keychain: {e}"))?;
        }
        secret_cache().lock().unwrap().insert(c.id.clone(), c.pass.clone());
    }
    crate::db::invalidate_pool(&c.id);
    let mut all = list();
    match all.iter_mut().find(|x| x.id == c.id) {
        Some(slot) => *slot = c.clone(),
        None => all.push(c.clone()),
    }
    write_all(&all)?;
    c.pass.clear();
    Ok(c)
}

pub fn delete(id: &str) -> Result<(), String> {
    let mut all = list();
    all.retain(|c| c.id != id);
    write_all(&all)?;
    secret_cache().lock().unwrap().remove(id);
    crate::db::invalidate_pool(id);
    if !memory_only() {
        if let Ok(e) = keychain(id) {
            let _ = e.delete_credential();
        }
    }
    Ok(())
}

pub fn validate_tls(c: &ConnConfig) -> Result<(), String> {
    match c.tls_effective() {
        "off" | "verify" | "insecure" => {}
        "verify_ca" if c.tls_ca.trim().is_empty() => {
            return Err("Mode \"verifikasi CA\" butuh file sertifikat CA.".into());
        }
        "verify_ca" => {}
        m => return Err(format!("Mode TLS '{m}' tidak dikenal.")),
    }
    if !c.tls_ca.trim().is_empty() && !std::path::Path::new(c.tls_ca.trim()).is_file() {
        return Err(format!("File CA tidak ditemukan: {}", c.tls_ca.trim()));
    }
    Ok(())
}

/// Ambil profil lengkap (dengan password dari Keychain) untuk membuka koneksi.
pub fn get(id: &str) -> Result<ConnConfig, String> {
    #[cfg(test)]
    if let Some(c) = TEST_CONNS.lock().unwrap().iter().find(|c| c.id == id) {
        return Ok(c.clone());
    }
    let mut c = list().into_iter().find(|c| c.id == id).ok_or_else(|| format!("Koneksi '{id}' tidak ditemukan."))?;
    c.pass = get_password(id)?;
    Ok(c)
}

pub fn save_report<T: Serialize>(kind: &str, id: &str, report: &T) -> Option<String> {
    let path = app_dir().join("reports").join(format!("{kind}_{id}.json"));
    let s = serde_json::to_string_pretty(report).ok()?;
    fs::write(&path, s).ok()?;
    Some(path.to_string_lossy().into_owned())
}

#[derive(Serialize)]
pub struct ReportEntry {
    pub file: String,
    pub path: String,
    pub modified: String,
    pub size: u64,
}

pub fn list_reports() -> Vec<ReportEntry> {
    let dir = app_dir().join("reports");
    let mut out: Vec<ReportEntry> = fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().map(|x| x == "json").unwrap_or(false))
        .filter_map(|e| {
            let md = e.metadata().ok()?;
            let modified: chrono::DateTime<chrono::Local> = md.modified().ok()?.into();
            Some(ReportEntry {
                file: e.file_name().to_string_lossy().into_owned(),
                path: e.path().to_string_lossy().into_owned(),
                modified: modified.format("%Y-%m-%d %H:%M:%S").to_string(),
                size: md.len(),
            })
        })
        .collect();
    out.sort_by(|a, b| b.modified.cmp(&a.modified));
    out
}

pub fn read_report(file: &str) -> Result<serde_json::Value, String> {
    if file.contains('/') || file.contains("..") {
        return Err("Nama file laporan tidak valid.".into());
    }
    let s = fs::read_to_string(app_dir().join("reports").join(file)).map_err(|e| e.to_string())?;
    serde_json::from_str(&s).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conn_config_env_compat_and_normalization() {
        let legacy: ConnConfig = serde_json::from_str(r#"{"id":"c1","name":"Lama","host":"127.0.0.1","port":3306,"user":"root"}"#).unwrap();
        assert_eq!(legacy.env, "");

        let _ = fs::remove_file(conn_file());
        let saved = save(ConnConfig {
            id: "c_env_1".into(),
            name: "Prod".into(),
            host: "127.0.0.1".into(),
            port: 3306,
            user: "root".into(),
            env: "prod".into(),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(saved.env, "prod");

        let unknown = save(ConnConfig {
            id: "c_env_2".into(),
            name: "Unknown".into(),
            host: "127.0.0.1".into(),
            port: 3306,
            user: "root".into(),
            env: "invalid".into(),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(unknown.env, "");
        let _ = fs::remove_file(conn_file());
    }
}
