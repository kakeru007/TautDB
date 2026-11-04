//! Kunci aplikasi: Touch ID (sidik jari) atau password login Mac lewat LocalAuthentication,
//! dengan password aplikasi sebagai alternatif opsional.
//!
//! - Saat terkunci, backend menolak SEMUA perintah kecuali status & buka kunci (lihat `dispatch`),
//!   jadi kunci tidak bisa dilewati dengan memanipulasi tampilan.
//! - Kebijakan `DeviceOwnerAuthentication`: macOS memakai Touch ID bila sudah diatur, atau meminta
//!   password login Mac bila belum — verifikasi dilakukan sistem operasi, bukan aplikasi.
//! - Password aplikasi disimpan sebagai hash PBKDF2-HMAC-SHA256 (210.000 iterasi, salt acak) di Keychain.
//! - Salah password berulang memicu jeda yang makin lama (anti tebak).

use crate::store;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Once;

static LOCKED: AtomicBool = AtomicBool::new(false);
static FAILS: AtomicU32 = AtomicU32::new(0);
static BLOCK_UNTIL: AtomicU64 = AtomicU64::new(0);
static INIT: Once = Once::new();
const SECRET: &str = "app-lock-password";
const ITER: u32 = 210_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LockSettings {
    #[serde(default)]
    pub enabled: bool,
    /// Kunci otomatis setelah N menit tidak aktif (0 = tidak).
    #[serde(default = "default_idle")]
    pub idle_minutes: u32,
}
fn default_idle() -> u32 {
    10
}
impl Default for LockSettings {
    fn default() -> Self {
        LockSettings { enabled: false, idle_minutes: 10 }
    }
}

fn settings_path() -> std::path::PathBuf {
    store::app_dir().join("settings.json")
}

pub fn settings() -> LockSettings {
    std::fs::read_to_string(settings_path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn save_settings(s: &LockSettings) -> Result<(), String> {
    store::write_private(&settings_path(), &serde_json::to_string_pretty(s).map_err(|e| e.to_string())?)
}

fn init() {
    INIT.call_once(|| {
        if settings().enabled {
            LOCKED.store(true, Ordering::SeqCst);
        }
    });
}

pub fn is_locked() -> bool {
    init();
    LOCKED.load(Ordering::SeqCst)
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

// --------------------------------------------------------------------------
// Autentikasi sistem (Touch ID / password Mac)
// --------------------------------------------------------------------------

/// "touchid" | "password" (Mac tanpa Touch ID / belum diatur) | "none"
pub fn system_method() -> &'static str {
    if std::env::var("ADS_NO_SYSTEM_AUTH").ok().as_deref() == Some("1") {
        return "none";
    }
    #[cfg(target_os = "macos")]
    {
        use objc2_local_authentication::{LAContext, LAPolicy};
        unsafe {
            let ctx = LAContext::new();
            if ctx.canEvaluatePolicy_error(LAPolicy::DeviceOwnerAuthenticationWithBiometrics).is_ok() {
                return "touchid";
            }
            if ctx.canEvaluatePolicy_error(LAPolicy::DeviceOwnerAuthentication).is_ok() {
                return "password";
            }
        }
    }
    "none"
}

/// Menampilkan dialog sistem macOS (Touch ID, atau password login Mac bila Touch ID belum diatur).
/// Di luar macOS (mis. runner CI Linux) `reason` tidak dipakai karena tidak ada dialog sistem.
#[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
pub fn system_auth(reason: &str) -> Result<(), String> {
    if system_method() == "none" {
        return Err("Autentikasi sistem (Touch ID / password Mac) tidak tersedia di perangkat ini.".into());
    }
    #[cfg(target_os = "macos")]
    {
        use block2::RcBlock;
        use objc2::runtime::Bool;
        use objc2_foundation::{NSError, NSString};
        use objc2_local_authentication::{LAContext, LAPolicy};
        let (tx, rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let ctx = unsafe { LAContext::new() };
        let block = RcBlock::new(move |ok: Bool, err: *mut NSError| {
            let r = if ok.as_bool() {
                Ok(())
            } else {
                let msg = unsafe { err.as_ref() }
                    .map(|e| e.localizedDescription().to_string())
                    .unwrap_or_else(|| "Autentikasi dibatalkan.".into());
                Err(msg)
            };
            let _ = tx.send(r);
        });
        let reason = NSString::from_str(reason);
        unsafe { ctx.evaluatePolicy_localizedReason_reply(LAPolicy::DeviceOwnerAuthentication, &reason, &block) };
        let r = rx.recv_timeout(std::time::Duration::from_secs(180)).map_err(|_| "Waktu autentikasi habis.".to_string())?;
        drop(ctx);
        return r;
    }
    #[allow(unreachable_code)]
    Err("Tidak didukung di sistem ini.".into())
}

// --------------------------------------------------------------------------
// Password aplikasi
// --------------------------------------------------------------------------

fn hash_password(pw: &str, salt: &[u8], iter: u32) -> Vec<u8> {
    let mut out = [0u8; 32];
    pbkdf2::pbkdf2_hmac::<sha2::Sha256>(pw.as_bytes(), salt, iter, &mut out);
    out.to_vec()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}
fn unhex(s: &str) -> Option<Vec<u8>> {
    (0..s.len()).step_by(2).map(|i| s.get(i..i + 2).and_then(|h| u8::from_str_radix(h, 16).ok())).collect()
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub fn has_password() -> bool {
    store::secret_get(SECRET).map(|s| !s.is_empty()).unwrap_or(false)
}

fn verify_password(pw: &str) -> Result<bool, String> {
    let stored = store::secret_get(SECRET)?;
    let parts: Vec<&str> = stored.split('$').collect();
    if parts.len() != 4 || parts[0] != "pbkdf2-sha256" {
        return Ok(false);
    }
    let iter: u32 = parts[1].parse().unwrap_or(ITER);
    let (Some(salt), Some(hash)) = (unhex(parts[2]), unhex(parts[3])) else { return Ok(false) };
    Ok(ct_eq(&hash_password(pw, &salt, iter), &hash))
}

fn check_rate_limit() -> Result<(), String> {
    let until = BLOCK_UNTIL.load(Ordering::SeqCst);
    let n = now();
    if until > n {
        return Err(format!("Terlalu banyak percobaan salah. Coba lagi dalam {} detik.", until - n));
    }
    Ok(())
}

fn register_fail() {
    let f = FAILS.fetch_add(1, Ordering::SeqCst) + 1;
    if f >= 5 {
        let wait = (30u64 << (f - 5).min(5)).min(900);
        BLOCK_UNTIL.store(now() + wait, Ordering::SeqCst);
    }
}

fn verify_any(password: Option<&str>, reason: &str) -> Result<(), String> {
    match password {
        Some(pw) if !pw.is_empty() => {
            check_rate_limit()?;
            if !has_password() {
                return Err("Password aplikasi belum diatur.".into());
            }
            if verify_password(pw)? {
                FAILS.store(0, Ordering::SeqCst);
                Ok(())
            } else {
                register_fail();
                Err("Password salah.".into())
            }
        }
        _ => system_auth(reason),
    }
}

// --------------------------------------------------------------------------
// API
// --------------------------------------------------------------------------

#[derive(Serialize)]
pub struct Status {
    pub locked: bool,
    pub enabled: bool,
    pub idle_minutes: u32,
    pub has_password: bool,
    /// "touchid" | "password" | "none"
    pub system: &'static str,
}

pub fn status() -> Status {
    let s = settings();
    Status { locked: is_locked(), enabled: s.enabled, idle_minutes: s.idle_minutes, has_password: has_password(), system: system_method() }
}

pub fn lock() -> Result<(), String> {
    if !settings().enabled {
        return Err("Kunci aplikasi belum diaktifkan di Pengaturan.".into());
    }
    LOCKED.store(true, Ordering::SeqCst);
    Ok(())
}

pub fn unlock(password: Option<String>) -> Result<(), String> {
    if !is_locked() {
        return Ok(());
    }
    verify_any(password.as_deref(), "membuka ACIDATAMA DB STUDIO")?;
    LOCKED.store(false, Ordering::SeqCst);
    Ok(())
}

/// Ubah pengaturan. Menonaktifkan kunci membutuhkan autentikasi ulang.
pub fn configure(enabled: bool, idle_minutes: u32, password: Option<String>) -> Result<Status, String> {
    let cur = settings();
    if enabled && system_method() == "none" && !has_password() {
        return Err("Perangkat ini tidak mendukung Touch ID / password Mac — atur password aplikasi dulu.".into());
    }
    if cur.enabled && !enabled {
        verify_any(password.as_deref(), "menonaktifkan kunci aplikasi")?;
    }
    if !cur.enabled && enabled && password.is_none() && system_method() != "none" {
        // Pastikan pemilik perangkat yang mengaktifkan (dan Touch ID/password Mac berfungsi) sebelum mengunci.
        system_auth("mengaktifkan kunci aplikasi")?;
    }
    save_settings(&LockSettings { enabled, idle_minutes: idle_minutes.min(240) })?;
    Ok(status())
}

/// Atur / ganti / hapus password aplikasi. Bila sudah ada password, butuh password lama atau autentikasi sistem.
pub fn set_password(new_password: Option<String>, current: Option<String>) -> Result<Status, String> {
    if has_password() {
        verify_any(current.as_deref(), "mengubah password aplikasi")?;
    }
    match new_password {
        Some(pw) => {
            if pw.chars().count() < 8 {
                return Err("Password aplikasi minimal 8 karakter.".into());
            }
            let mut salt = [0u8; 16];
            // Salt dari generator acak sistem operasi; kegagalannya dilaporkan, bukan panik.
            rand::TryRngCore::try_fill_bytes(&mut rand::rngs::OsRng, &mut salt).map_err(|e| format!("Gagal membuat salt acak: {e}"))?;
            let hash = hash_password(&pw, &salt, ITER);
            store::secret_set(SECRET, &format!("pbkdf2-sha256${ITER}${}${}", hex(&salt), hex(&hash)))?;
        }
        None => {
            if settings().enabled && system_method() == "none" {
                return Err("Tidak bisa menghapus password: perangkat ini tidak punya Touch ID / password Mac untuk membuka kunci.".into());
            }
            store::secret_delete(SECRET)?;
        }
    }
    Ok(status())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Vektor jawaban PBKDF2-HMAC-SHA256 resmi (RFC 7914 §11 / uji standar). Memastikan hash password aplikasi
    /// yang SUDAH tersimpan tetap cocok setelah crate `pbkdf2`/`sha2` dinaikkan versinya.
    #[test]
    fn pbkdf2_known_answers() {
        assert_eq!(hex(&hash_password("password", b"salt", 1)), "120fb6cffcf8b32c43e7225256c4f837a86548c92ccc35480805987cb70be17b");
        assert_eq!(hex(&hash_password("password", b"salt", 4096)), "c5e478d59288c841aa530db6845c4c8d962893a001ce4e11a4963873aa98134a");
    }

    #[test]
    fn password_hash_roundtrip() {
        let salt = [7u8; 16];
        let h = hash_password("rahasia-123", &salt, 1000);
        assert!(ct_eq(&h, &hash_password("rahasia-123", &salt, 1000)));
        assert!(!ct_eq(&h, &hash_password("rahasia-124", &salt, 1000)));
        assert_eq!(unhex(&hex(&h)).unwrap(), h);
    }
}
