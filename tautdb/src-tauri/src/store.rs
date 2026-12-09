//! Penyimpanan profil koneksi & laporan.
//! - Profil koneksi (tanpa password) disimpan di ~/Library/Application Support/TautDB/connections.json
//! - Password disimpan di macOS Keychain (service "dev.tautdb.studio", account = id koneksi)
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

const KEYCHAIN_SERVICE: &str = "dev.tautdb.studio";
const LEGACY_KEYCHAIN_SERVICE: &str = "id.acidatama.dbstudio";

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ConnConfig {
    #[serde(default)]
    pub id: String,
    pub name: String,
    /// Jenis database: "mariadb" (default, kompatibel profil lama) | "mysql" | "postgres" | "sqlite".
    #[serde(default)]
    pub engine: String,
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
    /// Nama grup/folder koneksi (mis. "Production", "Local"). Kosong = tanpa grup.
    #[serde(default)]
    pub group: String,
    /// Warna kustom ala Navicat/DBeaver: "" (ikut env) | "red" | "orange" | "amber" | "green" | "teal" | "blue" | "purple" | "slate".
    #[serde(default)]
    pub color: String,
    /// Label singkat kustom (mis. "DANGER", "READ-ONLY", "LIVE ERP").
    #[serde(default)]
    pub tag: String,
    /// Bila true, seluruh operasi tulis/DDL/transfer ke koneksi ini diblokir di backend.
    #[serde(default)]
    pub read_only: bool,
    /// Terowongan SSH (Bastion / Jump Host) opsional untuk MariaDB, MySQL, dan PostgreSQL.
    #[serde(default)]
    pub ssh_enabled: bool,
    #[serde(default)]
    pub ssh_host: String,
    #[serde(default)]
    pub ssh_port: u16,
    #[serde(default)]
    pub ssh_user: String,
    /// "key" | "password" | "agent"
    #[serde(default)]
    pub ssh_auth: String,
    #[serde(default)]
    pub ssh_key_path: String,
    /// "accept-new" | "yes" | "no"
    #[serde(default)]
    pub ssh_strict_host: String,
    /// Password SSH / passphrase key sementara di memori — tidak pernah ditulis ke disk.
    #[serde(default, skip_serializing)]
    pub ssh_pass: String,
}

#[cfg(test)]
pub static TEST_CONNS: std::sync::Mutex<Vec<ConnConfig>> = std::sync::Mutex::new(Vec::new());

impl ConnConfig {
    pub fn engine_kind(&self) -> crate::driver::Engine {
        crate::driver::Engine::from_str_loose(&self.engine)
    }

    pub fn is_mysql_family(&self) -> bool {
        self.engine_kind().is_mysql_family()
    }

    pub fn effective_port(&self) -> u16 {
        if self.port > 0 {
            self.port
        } else {
            self.engine_kind().default_port()
        }
    }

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

    pub fn ssh_effective_port(&self) -> u16 {
        if self.ssh_port > 0 {
            self.ssh_port
        } else {
            22
        }
    }

    pub fn ssh_effective_auth(&self) -> &str {
        match self.ssh_auth.trim() {
            "password" => "password",
            "agent" => "agent",
            _ => "key",
        }
    }

    pub fn ssh_effective_strict_host(&self) -> &str {
        match self.ssh_strict_host.trim() {
            "yes" => "yes",
            "no" => "no",
            _ => "accept-new",
        }
    }
}

pub fn ssh_secret_key(id: &str) -> String {
    format!("ssh:{id}")
}

pub fn normalize_engine(raw: &str) -> Result<&'static str, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "" | "mariadb" => Ok("mariadb"),
        "mysql" => Ok("mysql"),
        "postgres" | "postgresql" => Ok("postgres"),
        "sqlite" | "sqlite3" => Ok("sqlite"),
        other => Err(format!("Jenis database '{other}' tidak dikenal.")),
    }
}

#[cfg(not(test))]
fn migrate_legacy_data_dir(base: &std::path::Path, target: &std::path::Path) {
    static MIGRATED: OnceLock<()> = OnceLock::new();
    MIGRATED.get_or_init(|| {
        if target.join("connections.json").exists() {
            return;
        }
        let legacy = base.join("AcidatamaDBStudio");
        if !legacy.is_dir() {
            return;
        }
        let _ = fs::create_dir_all(target.join("reports"));
        for name in ["connections.json", "mappings.json", "pipelines.json", "queries.json", "lock.json", "lts_catalog.json"] {
            let src = legacy.join(name);
            let dst = target.join(name);
            if src.is_file() && !dst.exists() {
                if let Ok(content) = fs::read_to_string(&src) {
                    let _ = write_private(&dst, &content);
                }
            }
        }
        if let Ok(entries) = fs::read_dir(legacy.join("reports")) {
            for e in entries.flatten() {
                let p = e.path();
                if p.extension().is_some_and(|x| x == "json") {
                    if let Some(fname) = p.file_name() {
                        let dst = target.join("reports").join(fname);
                        if !dst.exists() {
                            let _ = fs::copy(&p, &dst);
                        }
                    }
                }
            }
        }
    });
}

pub fn app_dir() -> PathBuf {
    #[cfg(test)]
    let base = std::env::temp_dir().join("ads_test");
    #[cfg(not(test))]
    let base = match std::env::var("ADS_DATA_DIR") {
        Ok(d) if !d.is_empty() => PathBuf::from(d),
        _ => dirs::data_dir().unwrap_or_else(|| PathBuf::from(".")),
    };
    let dir = base.join("TautDB");
    let reports_dir = dir.join("reports");
    let _ = fs::create_dir_all(&reports_dir);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
        let _ = fs::set_permissions(&reports_dir, fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(test))]
    migrate_legacy_data_dir(&base, &dir);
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

/// Tulis file yang hanya bisa dibaca pemilik (0600), secara atomik:
/// isi ditulis ke file sementara baru (langsung 0600) di folder yang sama, di-`fsync`, lalu di-`rename`
/// menimpa file lama. Bila aplikasi berhenti di tengah jalan, file lama tetap utuh (tidak setengah tertulis).
pub fn write_private(path: &std::path::Path, content: &str) -> Result<(), String> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
    let tmp = path.with_file_name(format!(".{name}.{}.{}.tmp", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));

    let mut o = fs::OpenOptions::new();
    // create_new: tidak pernah mengikuti/menimpa file atau symlink yang sudah ada di path sementara.
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let res = (|| -> std::io::Result<()> {
        let mut f = o.open(&tmp)?;
        f.write_all(content.as_bytes())?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)
    })();
    if let Err(e) = res {
        let _ = fs::remove_file(&tmp);
        return Err(e.to_string());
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

fn legacy_keychain(id: &str) -> Result<keyring::Entry, String> {
    keyring::Entry::new(LEGACY_KEYCHAIN_SERVICE, id).map_err(|e| format!("Keychain: {e}"))
}

// ---- Rahasia generik (Keychain; memori saja di mode pengujian)

pub fn secret_get(account: &str) -> Result<String, String> {
    get_password(account)
}

pub fn secret_set(account: &str, value: &str) -> Result<(), String> {
    if !memory_only() {
        keychain(account)?.set_password(value).map_err(|e| format!("Gagal menyimpan ke Keychain: {e}"))?;
    }
    secret_cache().lock().unwrap_or_else(|e| e.into_inner()).insert(account.to_string(), value.to_string());
    Ok(())
}

pub fn secret_delete(account: &str) -> Result<(), String> {
    secret_cache().lock().unwrap_or_else(|e| e.into_inner()).remove(account);
    if !memory_only() {
        if let Ok(e) = keychain(account) {
            match e.delete_credential() {
                Ok(_) | Err(keyring::Error::NoEntry) => {}
                Err(e) => return Err(format!("Gagal menghapus dari Keychain: {e}")),
            }
        }
        if let Ok(e) = legacy_keychain(account) {
            let _ = e.delete_credential();
        }
    }
    Ok(())
}

pub fn get_password(id: &str) -> Result<String, String> {
    if let Some(p) = secret_cache().lock().unwrap_or_else(|e| e.into_inner()).get(id) {
        return Ok(p.clone());
    }
    if memory_only() {
        return Ok(String::new());
    }
    let p = match keychain(id)?.get_password() {
        Ok(p) => p,
        Err(keyring::Error::NoEntry) => match legacy_keychain(id)?.get_password() {
            Ok(p) => p,
            Err(keyring::Error::NoEntry) => String::new(),
            Err(e) => return Err(format!("Gagal membaca password dari Keychain: {e}")),
        },
        Err(e) => return Err(format!("Gagal membaca password dari Keychain: {e}")),
    };
    secret_cache().lock().unwrap_or_else(|e| e.into_inner()).insert(id.to_string(), p.clone());
    Ok(p)
}

/// Simpan profil. Password baru hanya ditulis ke Keychain bila diisi;
/// jika kosong, password lama di Keychain dipertahankan.
pub fn save(mut c: ConnConfig) -> Result<ConnConfig, String> {
    let eng = normalize_engine(&c.engine)?;
    c.engine = eng.to_string();
    if eng == "sqlite" {
        if c.name.trim().is_empty() || c.host.trim().is_empty() {
            return Err("Nama koneksi dan path file SQLite wajib diisi.".into());
        }
        c.host = c.host.trim().to_string();
        c.port = 0;
        c.user.clear();
        c.pass.clear();
        c.tls = false;
        c.tls_mode = "off".into();
        c.tls_ca.clear();
        c.ssh_enabled = false;
        c.ssh_host.clear();
        c.ssh_port = 0;
        c.ssh_user.clear();
        c.ssh_auth.clear();
        c.ssh_key_path.clear();
        c.ssh_strict_host.clear();
        c.ssh_pass.clear();
    } else {
        if c.name.trim().is_empty() || c.host.trim().is_empty() || c.user.trim().is_empty() {
            return Err("Nama, host, dan user wajib diisi.".into());
        }
        if c.port == 0 {
            c.port = c.engine_kind().default_port();
        }
        validate_tls(&c)?;
        c.tls = c.tls_effective() != "off";
        c.ssh_host = c.ssh_host.trim().to_string();
        c.ssh_user = c.ssh_user.trim().to_string();
        c.ssh_key_path = c.ssh_key_path.trim().to_string();
        c.ssh_auth = match c.ssh_auth.trim().to_ascii_lowercase().as_str() {
            "password" => "password".into(),
            "agent" => "agent".into(),
            "" | "key" => "key".into(),
            other => return Err(format!("Mode autentikasi SSH '{other}' tidak dikenal.")),
        };
        c.ssh_strict_host = match c.ssh_strict_host.trim().to_ascii_lowercase().as_str() {
            "yes" => "yes".into(),
            "no" => "no".into(),
            "" | "accept-new" => "accept-new".into(),
            other => return Err(format!("Mode host key SSH '{other}' tidak dikenal.")),
        };
        if c.ssh_enabled {
            if c.ssh_port == 0 {
                c.ssh_port = 22;
            }
            crate::ssh::validate_ssh(&c)?;
        }
    }
    c.env = match c.env.trim() {
        "prod" | "staging" | "dev" => c.env.trim().to_string(),
        _ => String::new(),
    };
    c.group = c.group.trim().chars().take(48).collect();
    c.color = match c.color.trim().to_ascii_lowercase().as_str() {
        "red" | "orange" | "amber" | "green" | "teal" | "blue" | "purple" | "slate" => c.color.trim().to_ascii_lowercase(),
        _ => String::new(),
    };
    c.tag = c.tag.trim().chars().take(24).collect();
    if c.id.is_empty() {
        c.id = new_id("conn");
    }
    if !c.pass.is_empty() {
        if !memory_only() {
            keychain(&c.id)?.set_password(&c.pass).map_err(|e| format!("Gagal menyimpan password ke Keychain: {e}"))?;
        }
        secret_cache().lock().unwrap_or_else(|e| e.into_inner()).insert(c.id.clone(), c.pass.clone());
    }
    if !c.ssh_pass.is_empty() {
        secret_set(&ssh_secret_key(&c.id), &c.ssh_pass)?;
    }
    crate::db::invalidate_pool(&c.id);
    crate::ssh::close_tunnel(&c.id);
    let mut all = list();
    match all.iter_mut().find(|x| x.id == c.id) {
        Some(slot) => *slot = c.clone(),
        None => all.push(c.clone()),
    }
    write_all(&all)?;
    c.pass.clear();
    c.ssh_pass.clear();
    Ok(c)
}

pub fn delete(id: &str) -> Result<(), String> {
    let mut all = list();
    all.retain(|c| c.id != id);
    write_all(&all)?;
    secret_cache().lock().unwrap_or_else(|e| e.into_inner()).remove(id);
    crate::db::invalidate_pool(id);
    crate::ssh::close_tunnel(id);
    let _ = secret_delete(&ssh_secret_key(id));
    if !memory_only() {
        if let Ok(e) = keychain(id) {
            let _ = e.delete_credential();
        }
        if let Ok(e) = legacy_keychain(id) {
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
    if let Some(c) = TEST_CONNS.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|c| c.id == id) {
        return Ok(c.clone());
    }
    let mut c = list().into_iter().find(|c| c.id == id).ok_or_else(|| format!("Koneksi '{id}' tidak ditemukan."))?;
    c.pass = get_password(id)?;
    if c.ssh_enabled {
        c.ssh_pass = secret_get(&ssh_secret_key(id))?;
    }
    Ok(c)
}

/// Pastikan koneksi tidak dalam mode Hanya-Baca (Read-Only) sebelum menjalankan mutasi/DDL/transfer.
pub fn require_writable(conn_id: &str, action: &str) -> Result<(), String> {
    #[cfg(test)]
    if let Some(c) = TEST_CONNS.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|c| c.id == conn_id) {
        if c.read_only {
            return Err(format!("Koneksi '{}' dalam mode Hanya-Baca (Read-Only): {action} diblokir.", c.name));
        }
        return Ok(());
    }
    let c = list().into_iter().find(|c| c.id == conn_id).ok_or_else(|| format!("Koneksi '{conn_id}' tidak ditemukan."))?;
    if c.read_only {
        return Err(format!("Koneksi '{}' dalam mode Hanya-Baca (Read-Only): {action} diblokir.", c.name));
    }
    Ok(())
}

pub fn save_report<T: Serialize>(kind: &str, id: &str, report: &T) -> Option<String> {
    let path = app_dir().join("reports").join(format!("{kind}_{id}.json"));
    let s = serde_json::to_string_pretty(report).ok()?;
    write_private(&path, &s).ok()?;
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
    if file.is_empty() || file.contains('/') || file.contains('\\') || file.contains(':') || file.contains("..") || file.contains('\0') {
        return Err("Nama file laporan tidak valid.".into());
    }
    let rel = std::path::Path::new(file);
    let mut comps = rel.components();
    if !matches!(comps.next(), Some(std::path::Component::Normal(_))) || comps.next().is_some() {
        return Err("Nama file laporan tidak valid.".into());
    }
    if rel.extension().and_then(|e| e.to_str()) != Some("json") {
        return Err("Nama file laporan harus berakhiran .json.".into());
    }
    let dir = app_dir().join("reports");
    let target = dir.join(rel);
    if target.parent() != Some(dir.as_path()) {
        return Err("Nama file laporan tidak valid.".into());
    }
    let s = fs::read_to_string(&target).map_err(|e| e.to_string())?;
    serde_json::from_str(&s).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conn_config_env_compat_and_normalization() {
        let legacy: ConnConfig = serde_json::from_str(r#"{"id":"c1","name":"Lama","host":"127.0.0.1","port":3306,"user":"root"}"#).unwrap();
        assert_eq!(legacy.env, "");
        assert_eq!(legacy.group, "");
        assert_eq!(legacy.color, "");
        assert_eq!(legacy.tag, "");
        assert!(!legacy.read_only);
        assert!(!legacy.ssh_enabled);
        let serialized_with_secret = serde_json::to_string(&ConnConfig {
            id: "c_sec".into(),
            name: "Sec".into(),
            host: "127.0.0.1".into(),
            user: "root".into(),
            pass: "db_secret".into(),
            ssh_enabled: true,
            ssh_pass: "ssh_secret".into(),
            ..Default::default()
        })
        .unwrap();
        assert!(!serialized_with_secret.contains("ssh_secret"));
        assert!(!serialized_with_secret.contains("db_secret"));

        let _ = fs::remove_file(conn_file());
        let saved = save(ConnConfig {
            id: "c_env_1".into(),
            name: "Prod".into(),
            host: "127.0.0.1".into(),
            port: 3306,
            user: "root".into(),
            env: "prod".into(),
            group: "  Production Cluster  ".into(),
            color: " RED ".into(),
            tag: "  DANGER  ".into(),
            read_only: true,
            ..Default::default()
        })
        .unwrap();
        assert_eq!(saved.env, "prod");
        assert_eq!(saved.group, "Production Cluster");
        assert_eq!(saved.color, "red");
        assert_eq!(saved.tag, "DANGER");
        assert!(saved.read_only);

        let err = require_writable("c_env_1", "transfer data").unwrap_err();
        assert!(err.contains("Hanya-Baca") && err.contains("Prod"), "{err}");

        let unknown = save(ConnConfig {
            id: "c_env_2".into(),
            name: "Unknown".into(),
            host: "127.0.0.1".into(),
            port: 3306,
            user: "root".into(),
            env: "invalid".into(),
            color: "neon_pink".into(),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(unknown.env, "");
        assert_eq!(unknown.color, "");
        assert!(!unknown.read_only);
        assert!(require_writable("c_env_2", "transfer data").is_ok());
        assert_eq!(unknown.engine_kind(), crate::driver::Engine::MariaDb);

        let pg = save(ConnConfig {
            id: "c_pg_1".into(),
            name: "PG".into(),
            engine: "postgresql".into(),
            host: "127.0.0.1".into(),
            port: 0,
            user: "postgres".into(),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(pg.engine, "postgres");
        assert_eq!(pg.port, 5432);

        let sq = save(ConnConfig {
            id: "c_sq_1".into(),
            name: "Local SQLite".into(),
            engine: "sqlite3".into(),
            host: "/tmp/app.sqlite".into(),
            port: 3306,
            user: "ignored".into(),
            tls_mode: "verify".into(),
            ssh_enabled: true,
            ssh_host: "bastion.example.com".into(),
            ssh_user: "ops".into(),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(sq.engine, "sqlite");
        assert_eq!(sq.port, 0);
        assert_eq!(sq.user, "");
        assert_eq!(sq.tls_mode, "off");
        assert!(!sq.ssh_enabled);
        assert_eq!(sq.ssh_host, "");

        let ssh_conn = save(ConnConfig {
            id: "c_ssh_1".into(),
            name: "Bastion Agent".into(),
            host: "10.0.1.5".into(),
            port: 3306,
            user: "app".into(),
            ssh_enabled: true,
            ssh_host: "  bastion.example.com  ".into(),
            ssh_port: 0,
            ssh_user: "  deploy ".into(),
            ssh_auth: "agent".into(),
            ..Default::default()
        })
        .unwrap();
        assert!(ssh_conn.ssh_enabled);
        assert_eq!(ssh_conn.ssh_host, "bastion.example.com");
        assert_eq!(ssh_conn.ssh_port, 22);
        assert_eq!(ssh_conn.ssh_user, "deploy");
        assert_eq!(ssh_conn.ssh_auth, "agent");
        assert_eq!(ssh_conn.ssh_effective_strict_host(), "accept-new");

        let bad = save(ConnConfig {
            name: "Bad".into(),
            engine: "oracle".into(),
            host: "127.0.0.1".into(),
            user: "sys".into(),
            ..Default::default()
        });
        assert!(bad.is_err());

        let _ = fs::remove_file(conn_file());
    }

    #[test]
    fn private_permissions_and_safe_read_report() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir = app_dir();
            let rep_dir = dir.join("reports");
            assert_eq!(fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
            assert_eq!(fs::metadata(&rep_dir).unwrap().permissions().mode() & 0o777, 0o700);
        }
        let saved_path = save_report("audit", "unit_perm_test", &serde_json::json!({"ok": true})).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&saved_path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let loaded = read_report("audit_unit_perm_test.json").unwrap();
        assert_eq!(loaded["ok"], true);
        let _ = fs::remove_file(&saved_path);

        for bad in ["", "../x.json", "a/b.json", r"a\b.json", r"C:\x.json", r"C:\Windows\win.ini", "notjson.txt", "bad\0.json"] {
            assert!(read_report(bad).is_err(), "harus ditolak: {bad:?}");
        }
    }

    #[test]
    fn write_private_replaces_atomically_without_leftovers() {
        let dir = std::env::temp_dir().join(format!("ads_wp_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let p = dir.join("connections.json");
        fs::write(&p, "lama").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&p, fs::Permissions::from_mode(0o644)).unwrap();
        }
        write_private(&p, "baru-1").unwrap();
        write_private(&p, "baru-2").unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), "baru-2");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600, "file lama 0644 harus menjadi 0600");
        }
        let names: Vec<String> = fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names, vec!["connections.json".to_string()], "tidak boleh ada file sementara tersisa");
        let _ = fs::remove_dir_all(&dir);
    }
}
