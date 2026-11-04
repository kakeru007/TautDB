//! Siklus hidup versi server (End Of Life) dan penilaian "perlu segera di-upgrade?".
//!
//! Data diambil dari jadwal resmi MariaDB (mariadb.org/about/#maintenance-policy) dan MySQL
//! (Oracle Lifetime Support Policy). Perbarui tabel di bawah setiap ada rilis LTS baru,
//! lalu ubah `DATA_AS_OF`.

use chrono::NaiveDate;
use serde::Serialize;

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

/// Target upgrade yang direkomendasikan: LTS dengan dukungan terpanjang
/// (11.4 juga versi tujuan yang diuji otomatis di CI aplikasi ini).
pub const RECOMMENDED_MARIADB: (u32, u32) = (11, 4);
pub const RECOMMENDED_MYSQL: (u32, u32) = (8, 4);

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

fn find(table: &[(u32, u32, bool, &'static str)], major: u32, minor: u32) -> Option<(bool, &'static str)> {
    table.iter().find(|(a, b, _, _)| *a == major && *b == minor).map(|(_, _, lts, eol)| (*lts, *eol))
}

fn date(s: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()
}

/// Nilai siklus hidup sebuah versi pada tanggal `today`.
pub fn assess(major: u32, minor: u32, is_mariadb: bool, today: NaiveDate) -> Lifecycle {
    let (table, rec, vendor) = if is_mariadb { (MARIADB, RECOMMENDED_MARIADB, "MariaDB") } else { (MYSQL, RECOMMENDED_MYSQL, "MySQL") };
    let rec_eol = find(table, rec.0, rec.1).map(|(_, e)| e).unwrap_or_default();
    let series = format!("{major}.{minor}");
    let recommended = format!("{}.{}", rec.0, rec.1);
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
        recommended_eol: rec_eol.into(),
        data_as_of: DATA_AS_OF.into(),
    };

    let Some((lts, eol)) = find(table, major, minor) else {
        if (major, minor) > rec {
            out.headline = format!("{vendor} {series} lebih baru dari data siklus hidup aplikasi ({DATA_AS_OF}).");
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
    out.eol = (!eol.is_empty()).then(|| eol.to_string());
    let days_left = date(eol).map(|d| (d - today).num_days());
    out.days_left = days_left;
    let is_rec = (major, minor) == rec;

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
    assess(major, minor, is_mariadb, chrono::Local::now().date_naive())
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
}
