//! Bahasa pesan backend (ID | EN).
//!
//! UI memanggil command `set_lang` saat aplikasi dibuka dan setiap kali bahasa diganti. Pesan yang
//! sampai ke pengguna (temuan, ringkasan verifikasi, alasan read-only) ditulis dengan `tr!`:
//!
//! ```ignore
//! let msg = tr!("{n} baris identik.", "{n} rows identical.");
//! ```
//!
//! Default-nya bahasa Indonesia, jadi perilaku lama (dan test yang memeriksa teks) tidak berubah
//! sampai UI meminta bahasa Inggris. Bahasa disimpan global karena job berjalan di thread lain.

use std::sync::atomic::{AtomicBool, Ordering};

static EN: AtomicBool = AtomicBool::new(false);

#[cfg(test)]
thread_local! {
    /// Override per thread untuk unit test, agar test paralel tidak saling mengganti bahasa.
    static TEST_EN: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Atur bahasa pesan backend. Nilai selain `"en"` berarti bahasa Indonesia.
pub fn set_lang(lang: &str) -> &'static str {
    let en = parse_en(lang);
    EN.store(en, Ordering::Relaxed);
    if en {
        "en"
    } else {
        "id"
    }
}

fn parse_en(lang: &str) -> bool {
    lang.trim().eq_ignore_ascii_case("en")
}

/// Bahasa aktif: `"en"` atau `"id"`.
pub fn current() -> &'static str {
    if is_en() {
        "en"
    } else {
        "id"
    }
}

pub fn is_en() -> bool {
    #[cfg(test)]
    if let Some(v) = TEST_EN.with(|c| c.get()) {
        return v;
    }
    EN.load(Ordering::Relaxed)
}

/// Jalankan `f` dengan bahasa tertentu di thread ini saja (khusus unit test).
#[cfg(test)]
pub fn with_lang<R>(lang: &str, f: impl FnOnce() -> R) -> R {
    let prev = TEST_EN.with(|c| c.replace(Some(lang == "en")));
    let out = f();
    TEST_EN.with(|c| c.set(prev));
    out
}

/// Pilih teks pesan sesuai bahasa aktif. Argumen dan `{nama}` yang ditangkap dari scope bekerja
/// seperti `format!`; kedua teks harus memakai placeholder yang sama.
#[macro_export]
macro_rules! tr {
    ($id:literal, $en:literal $(,)?) => {
        if $crate::i18n::is_en() { format!($en) } else { format!($id) }
    };
    ($id:literal, $en:literal, $($arg:tt)+) => {
        if $crate::i18n::is_en() { format!($en, $($arg)+) } else { format!($id, $($arg)+) }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tr_memilih_bahasa_dan_format() {
        let n = 9000;
        let id = with_lang("id", || tr!("{n} baris identik ({}).", "{n} rows identical ({}).", "ok"));
        let en = with_lang("en", || tr!("{n} baris identik ({}).", "{n} rows identical ({}).", "ok"));
        assert_eq!(id, "9000 baris identik (ok).");
        assert_eq!(en, "9000 rows identical (ok).");
        assert_eq!(with_lang("en", || tr!("Selesai.", "Done.")), "Done.");
    }

    #[test]
    fn hanya_en_yang_inggris() {
        with_lang("id", || assert_eq!(current(), "id"));
        with_lang("en", || assert_eq!(current(), "en"));
        // Flag global tidak disentuh di sini: test lain berjalan paralel dan memeriksa teks Indonesia.
        assert!(parse_en("en") && parse_en(" EN "));
        assert!(!parse_en("id") && !parse_en("fr") && !parse_en(""));
    }
}
