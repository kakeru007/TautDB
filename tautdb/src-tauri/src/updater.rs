//! Pembaruan otomatis (tauri-plugin-updater): cek `latest.json` di GitHub Release, unduh, verifikasi
//! tanda tangan minisign dengan public key yang tertanam di aplikasi, pasang, lalu restart.
//! Data pengguna (koneksi, query, laporan, Keychain) ada di folder data OS dan tidak tersentuh.

use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tauri_plugin_updater::UpdaterExt;

#[derive(Debug, Serialize)]
pub struct UpdateInfo {
    pub current: String,
    pub version: String,
    pub notes: Option<String>,
    pub date: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct UpdateProgress {
    pub downloaded: u64,
    pub total: Option<u64>,
    pub done: bool,
}

/// Alasan pembaruan tidak boleh dipasang sekarang (restart akan memutus pekerjaan), atau `None`.
pub fn blocked_reason() -> Option<String> {
    if crate::lock::is_locked() {
        return Some("LOCKED: Aplikasi terkunci. Buka kunci dulu.".into());
    }
    if crate::api_busy() {
        return Some("Masih ada proses transfer/clone/dump yang berjalan. Tunggu selesai atau batalkan dulu.".into());
    }
    if crate::query::any_open_tx() {
        return Some("Masih ada transaksi SQL yang terbuka. Commit atau rollback dulu sebelum memperbarui.".into());
    }
    None
}

/// Cek versi terbaru. `Ok(None)` = sudah terbaru.
pub async fn check(app: &AppHandle) -> Result<Option<UpdateInfo>, String> {
    if crate::lock::is_locked() {
        return Err("LOCKED: Aplikasi terkunci. Buka kunci dulu.".into());
    }
    let updater = app.updater().map_err(|e| e.to_string())?;
    let found = updater.check().await.map_err(|e| format!("Gagal memeriksa pembaruan: {e}"))?;
    Ok(found.map(|u| UpdateInfo {
        current: u.current_version.clone(),
        version: u.version.clone(),
        notes: u.body.clone(),
        date: u.date.map(|d| d.to_string()),
    }))
}

/// Unduh + pasang + restart. Kemajuan dikirim lewat event `update_progress`.
pub async fn install(app: &AppHandle) -> Result<(), String> {
    if let Some(r) = blocked_reason() {
        return Err(r);
    }
    let updater = app.updater().map_err(|e| e.to_string())?;
    let Some(update) = updater.check().await.map_err(|e| format!("Gagal memeriksa pembaruan: {e}"))? else {
        return Err("Sudah memakai versi terbaru.".into());
    };
    let mut downloaded: u64 = 0;
    let (a1, a2) = (app.clone(), app.clone());
    update
        .download_and_install(
            move |chunk, total| {
                downloaded += chunk as u64;
                let _ = a1.emit("update_progress", UpdateProgress { downloaded, total, done: false });
            },
            move || {
                let _ = a2.emit("update_progress", UpdateProgress { downloaded: 0, total: None, done: true });
            },
        )
        .await
        .map_err(|e| format!("Gagal memasang pembaruan: {e}"))?;
    // Cek ulang tepat sebelum restart: pengguna bisa memulai pekerjaan saat unduhan berjalan.
    if let Some(r) = blocked_reason() {
        return Err(format!("{r} Pembaruan sudah terpasang dan aktif setelah aplikasi dibuka ulang."));
    }
    crate::ssh::close_all();
    app.restart()
}
