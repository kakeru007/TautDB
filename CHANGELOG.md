# Changelog

Semua perubahan penting dicatat di sini. Format mengikuti [Keep a Changelog](https://keepachangelog.com/id-ID/1.1.0/), versi mengikuti [SemVer](https://semver.org/lang/id/).

## [Belum dirilis]

### Ditambahkan
- Alur kerja GitHub: CI (lint, unit & integration test MariaDB 10.1 & 11.4, test TLS, E2E UI), workflow rilis macOS, template PR & issue, CODEOWNERS, Dependabot, CONTRIBUTING.md, SECURITY.md.

### Diubah
- Kode Rust dirapikan dengan `rustfmt` dan lolos `clippy -D warnings`.
- Repo kini hanya berisi aplikasi (`acidatama-db-studio/`) dan file alur kerja; tooling migrasi dump tidak lagi dilacak git.

## [1.0.0] — 2026-11-03

Rilis pertama ACIDATAMA DB STUDIO.

### Ditambahkan
- Koneksi dengan password di macOS Keychain dan TLS terverifikasi (CA internal, verifikasi CA saja).
- DB Designer: database, tabel, kolom, index, foreign key, view, function, procedure; pratinjau SQL sebelum dijalankan.
- SQL Query: mode baca saja / transaksi / auto-commit, konfirmasi statement berisiko, peringatan tabel non-transaksional, edit data langsung di grid, query tersimpan & riwayat.
- Audit upgrade, clone database (MyISAM → InnoDB, tanggal 0000 → NULL, perbaikan error 1075), transfer kustom multi-kolom dengan verifikasi checksum.
- Kunci aplikasi dengan Touch ID / password Mac dan password aplikasi opsional.
- Tema terang / gelap / ikuti sistem; logo & palet brand Acidatama.
