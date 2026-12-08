# TautDB

**Studio SQL Desktop & Toolkit Migrasi Database Tanpa Rusak (Lossless)** — aplikasi desktop macOS (Rust + Tauri 2, lisensi **Apache-2.0**) untuk **MariaDB**, **MySQL**, **PostgreSQL**, dan **SQLite**.

[![CI](https://github.com/adhisuranto/TautDB/actions/workflows/ci.yml/badge.svg)](https://github.com/adhisuranto/TautDB/actions/workflows/ci.yml)

## Fitur Utama

- **Koneksi & Keamanan**: Grup koneksi bergaya macOS, marker warna, tag, **Native OpenSSH Tunnel**, mode TLS terverifikasi, **Read-Only** terjaga di backend, sandi di **macOS Keychain**, kunci **Touch ID**, serta UI dwibahasa **ID | EN**.
- **Explorer, Data Grid & SQL Query**: Browser skema/tabel/view/routine, edit grid langsung (optimistic locking), **Value/JSON Inspector**, editor SQL multi-tab dengan autocomplete (`⌃Space`) dan **SQL Formatter** (`⇧⌘F`), serta ekspor/impor **CSV & Excel (`.xlsx`)**.
- **Transfer Kustom & Pipeline 6 Arah**: Migrasi & sinkronisasi lintas **MariaDB ↔ MySQL ↔ PostgreSQL ↔ SQLite** dengan *half-duplex keyset chunking*, preflight penuh, 11 transformasi, Lookup 1–2 langkah, Ganti Nilai, Ekspresi SQL, transaksi atomik (`ROLLBACK`), modal progres 2-bar, dan verifikasi **CRC32 checksum** hingga **116.803 baris/detik**.
- **Alat Upgrade MariaDB/MySQL**: **DB Designer**, **Audit Upgrade Versi**, **Clone Database**, **Gabung Multi-DB**, **Bandingkan & Sinkronkan Skema**, **Export/Import SQL**, **Monitor Server**, **Cari di Database**, serta **Siapkan Server Tujuan LTS** (*Docker / Kiri / Podman / Native OS* dengan *Named Volume*, *Bind Mount Folder Host*, atau *Ephemeral*).

Data sumber hanya dibaca dalam transaksi `READ ONLY`. Sesi tulis memakai strict mode (`STRICT_ALL_TABLES`), perubahan berjalan dalam transaksi atomik, dan aksi destruktif mewajibkan konfirmasi eksplisit di backend.

## Mulai

- **Pakai:** unduh `.dmg` dari [Releases](https://github.com/adhisuranto/TautDB/releases), seret **TautDB** ke folder **Applications**. Karena belum ditandatangani Apple Developer ID, saat pertama dibuka macOS akan memblokir: buka **System Settings → Privacy & Security**, gulir ke bawah, klik **Open Anyway**, lalu masukkan password Mac. Saat ini khusus Mac Apple Silicon.
- **Dokumentasi & Benchmark Lengkap (English):** lihat [acidatama-db-studio/README.md](../acidatama-db-studio/README.md) untuk matriks fitur per engine, benchmark 6 arah, serta cara build & test.
- **Berkontribusi:** baca [CONTRIBUTING.md](../CONTRIBUTING.md). Semua perubahan masuk lewat Pull Request yang lolos CI dan di-review.
- **Keamanan:** laporkan celah secara privat sesuai [SECURITY.md](../SECURITY.md).
- **Riwayat rilis:** [CHANGELOG.md](../CHANGELOG.md).

## Struktur repo

```
acidatama-db-studio/
  ui/          tampilan (HTML/CSS/JS, tanpa build step)
  src-tauri/   backend Rust, konfigurasi Tauri, ikon
  scripts/     simulasi 6 arah, benchmark, dan penandatanganan lokal macOS
  tests/       test UI end-to-end (Playwright)
.github/       CI, rilis, template PR & issue, CODEOWNERS, Dependabot
```
