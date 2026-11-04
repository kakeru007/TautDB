# ACIDATAMA DB STUDIO

**Designer · Query · Upgrade · Transfer MariaDB** — aplikasi desktop macOS (Rust + Tauri) untuk merancang database, menjalankan query, meng-upgrade versi MariaDB, dan memindahkan data tanpa rusak.

[![CI](https://github.com/adhisuranto/acidatama-db-studio/actions/workflows/ci.yml/badge.svg)](https://github.com/adhisuranto/acidatama-db-studio/actions/workflows/ci.yml)

## Fitur

Audit Upgrade, Clone Database, Transfer Kustom, dan Laporan dikelompokkan di submenu **Migrasi** pada bar menu atas.

| Menu | Fungsi |
| :--- | :--- |
| **Koneksi** | Profil server; password di macOS Keychain; TLS dengan verifikasi sertifikat. |
| **DB Designer** | Database, tabel, kolom, index, foreign key, view, function, procedure — pratinjau SQL sebelum dijalankan. |
| **SQL Query** | Mode baca saja / transaksi / auto-commit, edit data langsung di grid, query tersimpan & riwayat. |
| **Audit Upgrade** | Cek kompatibilitas sebelum upgrade versi (mis. 10.1 → 11.4). |
| **Clone Database** | Salin struktur & data ke server baru dengan verifikasi checksum. |
| **Transfer Kustom** | Petakan kolom lama → baru (gabung multi-kolom, transformasi), atomik & terverifikasi. |
| **Pengaturan** | Kunci aplikasi dengan Touch ID, tema terang/gelap/sistem. |

Data sumber hanya dibaca dalam transaksi `READ ONLY`. Sesi tulis memakai strict mode, perubahan berjalan dalam transaksi, dan aksi destruktif butuh konfirmasi.

## Mulai

- **Pakai:** unduh `.dmg` dari [Releases](https://github.com/adhisuranto/acidatama-db-studio/releases), seret aplikasi ke **Applications**. Karena belum ditandatangani Apple, saat pertama dibuka macOS akan memblokir: buka **System Settings → Privacy & Security**, gulir ke bawah, klik **Open Anyway**, lalu masukkan password Mac. Saat ini khusus Mac Apple Silicon.
- **Kembangkan:** lihat [acidatama-db-studio/README.md](../acidatama-db-studio/README.md) untuk build & test.
- **Berkontribusi:** baca [CONTRIBUTING.md](../CONTRIBUTING.md). Semua perubahan masuk lewat Pull Request yang lolos CI dan di-review.
- **Keamanan:** laporkan celah secara privat sesuai [SECURITY.md](../SECURITY.md).
- **Riwayat rilis:** [CHANGELOG.md](../CHANGELOG.md).

## Struktur repo

```
acidatama-db-studio/
  ui/          tampilan (HTML/CSS/JS, tanpa build step)
  src-tauri/   backend Rust, konfigurasi Tauri, ikon
  tests/       test UI end-to-end (Playwright)
.github/       CI, rilis, template PR & issue, CODEOWNERS, Dependabot
```
