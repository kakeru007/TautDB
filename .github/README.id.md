<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="./tautdb-logo-dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="./tautdb-logo.svg">
  <img src="./tautdb-logo.svg" width="240" alt="TautDB — Open Source">
</picture>

**Studio SQL Desktop Native & Toolkit Migrasi Lintas Engine Tanpa Rusak (Lossless)**
Dibangun dengan **Rust + Tauri 2** untuk **MariaDB · MySQL · PostgreSQL · SQLite**

[English](./README.md) · **Bahasa Indonesia**

[![CI](https://github.com/kakeru007/TautDB/actions/workflows/ci.yml/badge.svg)](https://github.com/kakeru007/TautDB/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/kakeru007/TautDB?color=2E9E48&label=Release)](https://github.com/kakeru007/TautDB/releases/latest)
[![License: Apache-2.0](https://img.shields.io/badge/License-Apache--2.0-2E9E48.svg)](../LICENSE)
[![Built with: Rust & Tauri 2](https://img.shields.io/badge/Built%20with-Rust%20%26%20Tauri%202-EE7D1F.svg)](https://v2.tauri.app/)
[![Platform: macOS & Windows](https://img.shields.io/badge/Platform-macOS%20%C2%B7%20Windows%20x64-111111.svg)](https://github.com/kakeru007/TautDB/releases/latest)
[![Built with AI: Google Antigravity & Claude](https://img.shields.io/badge/Built%20with%20AI-Google%20Antigravity%20%26%20Claude-3b5b8c.svg)](#dibangun-bersama-ai)
[![Dukung di Trakteer](https://img.shields.io/badge/Dukung-Trakteer-BE1E2D.svg)](https://trakteer.id/tautDB)
[![Dukung di SociaBuzz](https://img.shields.io/badge/Dukung-SociaBuzz-6BB536.svg)](https://sociabuzz.com/tautdb/tribe)

[Unduh Rilis Terbaru](https://github.com/kakeru007/TautDB/releases/latest) · [Matriks Fitur](#matriks-fitur-per-engine) · [Benchmark 6 Arah](#benchmark-langsung-6-arah-reproducible) · [Dibangun Bersama AI](#dibangun-bersama-ai) · [README Teknis Lengkap (EN)](../tautdb/README.md) · [Dukung TautDB](#dukung-tautdb)

<img src="./screenshots/id/transfer-demo.gif" width="900" alt="TautDB mentransfer 9.000 baris dari MariaDB 10.1 ke PostgreSQL 17: pemetaan kolom, validasi penuh, konfirmasi, dan hasil Terverifikasi identik dengan checksum CRC32 per kolom yang cocok">

*MariaDB 10.1 → PostgreSQL 17: petakan kolom, validasi, transfer dalam satu transaksi, verifikasi setiap baris. Data contoh.*

</div>

---

## Kenapa TautDB?

Kebanyakan GUI SQL hanya berhenti di query ad-hoc, sementara skrip migrasi biasa sering memotong teks diam-diam, menggeser zona waktu `TIMESTAMP`, merusak urutan `AUTO_INCREMENT` / `IDENTITY`, atau menyisakan data setengah tertulis saat terjadi error.

**TautDB** menggabungkan studio desktop multi-engine harian dengan **mesin migrasi ketat, aman dalam transaksi, dan terverifikasi checksum CRC32** dalam satu aplikasi native ringan — **tanpa Electron, tanpa JVM, dan tanpa wajib Docker untuk menjalankan aplikasi**.

### Keunggulan Utama

- **Migrasi Tanpa Rusak & Transfer 6 Arah (`MariaDB ↔ MySQL ↔ PostgreSQL ↔ SQLite`)**: Membaca sumber di dalam snapshot `READ ONLY` yang konsisten, memvalidasi seluruh isi sebelum menulis (`NULL → NOT NULL`, data melebihi panjang kolom, tanggal `0000-00-00`, teks bukan angka ke kolom angka) lengkap dengan aksi cepat **Perbaiki ▾**, menulis atomik dalam mode `STRICT` + UTC, dan memverifikasi setiap kolom serta baris memakai **checksum CRC32** kanonik (`TERVERIFIKASI`).
- **Hingga 116.803 baris/detik Terverifikasi**: *Keyset chunked streaming* (`chunk_size_for_col_kinds`), batch terukur (`≤ 2.000` parameter / `≤ 2 MB`), `TCP keepalive`, dan pemulihan sesi otomatis — **dengan transaksi atomik penuh dan verifikasi CRC32 tetap aktif**.
- **Paritas Penuh PostgreSQL & MariaDB/MySQL**:
  - **DB Designer Visual**: Kolom, default, komentar, foreign key, view, materialized view, fungsi & prosedur (`▶ Jalankan` lengkap dengan parameter `OUT`/`INOUT` dan pesan server `RAISE NOTICE` PostgreSQL), serta index khusus PostgreSQL (`GIN`, `GiST`, `SP-GiST`, `BRIN`, `HASH`, parsial `WHERE`, ekspresi, `INCLUDE`, `WITH`) dan **`CREATE/DROP INDEX CONCURRENTLY` tanpa mengunci tulis**.
  - **Edit Grid Langsung di Mana Saja**: Edit baris dengan *optimistic concurrency check* nilai lama, `+ Baris`, `Hapus`, **Inspector Nilai / JSON**, serta transaksi manual (**Mulai Transaksi → Commit / Rollback**) baik di SQL Query maupun tab **Data** DB Designer.
  - **Alat Upgrade Side-by-Side**: Audit Kesiapan Upgrade, Clone Database (termasuk agregat PostgreSQL `ordered-set`/`hypothetical`, partisi & komentar partisi, tipe composite/range/enum/domain/base, sequence, trigger, GRANT, owner, dan large object), Gabung Multi-DB / Multi-Schema, Bandingkan & Sinkronkan Skema, Export/Import SQL (`.sql`/`.sql.gz` & `pg_dump` teks), Cari di Database, Monitor Server, Diagram ERD (`Export SVG`), dan Provisioner Container LTS (**Docker / Kiri / Podman / Native OS**).
- **UX Lintas Platform Native (macOS & Windows)**:
  - **Pintasan & Teks Adaptif OS**: Otomatis menampilkan pintasan `⌘`, **Touch ID**, dan **macOS Keychain** di macOS, atau `Ctrl` / `Alt` / `Shift` dan **Windows Credential Manager** di Windows.
  - **Auto-Updater Bawaan Terverifikasi**: Mengecek GitHub Releases, memverifikasi tanda tangan kriptografi **Minisign** sebelum memasang, menolak restart selama ada transaksi SQL terbuka atau pekerjaan migrasi/dump berjalan, dan tetap menjaga seluruh koneksi, sandi, query tersimpan, serta laporan audit.
  - **Antarmuka Dwibahasa Instan (`ID | EN`)** & tema Terang / Gelap / Ikuti Sistem.

### Tangkapan Layar

| Transfer lintas-engine, terverifikasi | Audit kesiapan upgrade |
| :---: | :---: |
| <img src="./screenshots/id/transfer.png" alt="Hasil transfer: Terverifikasi identik, 9.000 baris, checksum CRC32 sumber dan tujuan per kolom semuanya COCOK"> | <img src="./screenshots/id/audit.png" alt="Audit kesiapan upgrade MariaDB 10.1 ke 11.4: bisa di-upgrade dengan penyesuaian, ringkasan per database dan temuan"> |
| **Editor SQL (mode baca saja)** | **Diagram ERD** |
| <img src="./screenshots/id/query.png" alt="Editor SQL menjalankan query GROUP BY mode baca saja dengan grid hasil"> | <img src="./screenshots/id/erd.png" alt="ERD database toko contoh dengan tabel, kunci, relasi foreign key, dan view"> |

Semua tangkapan layar memakai database contoh sintetis.

---

## Arsitektur Keamanan Utama

- **Rahasia Tidak Pernah Ditulis ke File**: Password database & passphrase SSH disimpan di **macOS Keychain** atau **Windows Credential Manager** — file JSON koneksi ditulis secara atomik dengan izin `0600` di dalam direktori aplikasi `0700`.
- **Mode Read-Only Dijaga di Backend**: Koneksi bertanda Read-Only memaksa transaksi `READ ONLY` di level database (`START TRANSACTION READ ONLY` / `BEGIN TRANSACTION READ ONLY` / `PRAGMA query_only`), menolak `WITH … DELETE`, `EXPLAIN ANALYZE DELETE`, operasi tulis, DDL, dan `KILL`.
- **Kunci Aplikasi**: **Touch ID / LocalAuthentication** di macOS serta password aplikasi ber-hash PBKDF2-HMAC-SHA256 (210.000 iterasi, jeda bertingkat anti brute-force) yang ditegakkan di gerbang `dispatch()` backend.
- **OpenSSH Tunnel Native & TLS Terverifikasi**: `SSH_ASKPASS` lewat environment variable (tanpa interpolasi shell, aman dari karakter khusus di Windows & macOS), serta mode TLS `Verifikasi penuh`, `Verifikasi CA`, atau file sertifikat CA internal (PEM/DER).

---

## Matriks Fitur per Engine

| Kemampuan | MariaDB | MySQL | PostgreSQL | SQLite | Ringkasan |
| :--- | :---: | :---: | :---: | :---: | :--- |
| **Koneksi, Grup, Tag & Kunci Read-Only** | ✅ | ✅ | ✅ | ✅ | Keychain / Credential Manager, grup *drag-and-drop*, TLS & OpenSSH tunnel. |
| **Explorer, Edit Tab Data & Inspector Nilai/JSON** | ✅ | ✅ | ✅ | ✅ | *Optimistic locking*, `+ Baris`, `Commit`/`Rollback`, proteksi nilai >20 rb karakter & biner. |
| **Editor SQL Multi-Tab, Autocomplete & Formatter** | ✅ | ✅ | ✅ | ✅ | Default Baca Saja, mode Transaksi manual, Auto-commit, dukungan `DELIMITER` & `$$`. |
| **Transfer Kustom & Batch Pipeline (6 Arah)** | ✅ | ✅ | ✅ | ✅ | Gabung kolom, ekspresi SQL, `LEFT JOIN`, **Lookup** 1–2 langkah, **ValueMap**, transformasi, **verifikasi CRC32**. |
| **Ekspor & Impor CSV / Excel (`.xlsx`)** | ✅ | ✅ | ✅ | ✅ | Ekspor streaming dan impor dengan pemetaan kolom interaktif. |
| **Diagram ERD & Ekspor SVG** | ✅ | ✅ | ✅ | ✅ | Tata letak otomatis, notasi *crow's foot*, indikator FK nullable, posisi tersimpan per DB. |
| **Provisioner Server Tujuan LTS** | ✅ | ✅ | ✅ | — | Docker (Kiri/OrbStack/Docker Desktop), Podman & Native OS (*Volume* / *Bind Mount* / *Ephemeral*). |
| **DB Designer Visual & Editor Objek** | ✅ | ✅ | ✅ | ❌ | Index khusus PG + **`CONCURRENTLY`**, View/MatView/Fungsi/Prosedur + **`RAISE NOTICE`**. |
| **Audit Kesiapan Upgrade** | ✅ | ✅ | ✅ | ❌ | Cek versi, status EOL/LTS, MyISAM/tanggal 0000, ekstensi PG, pergeseran collation, tipe dihapus. |
| **Clone Database & Gabung Multi-DB/Schema** | ✅ | ✅ | ✅ | ❌ | Salin atomik, deferred FK, view/trigger/routine, agregat PG (`WITHIN GROUP`) & komentar partisi. |
| **Bandingkan & Sinkronkan Skema** | ✅ | ✅ | ✅ | ❌ | Sinkronisasi tabel urut FK, transaksi tunggal PG, konfirmasi wajib untuk perubahan berisiko. |
| **Export / Import SQL (`.sql` / `.sql.gz`)** | ✅ | ✅ | ✅ | ❌ | Dump aman `max_allowed_packet`, verifikasi checksum CRC32, impor `pg_dump` teks + `COPY`. |
| **Cari di Database & Monitor Server** | ✅ | ✅ | ✅ | ❌ | Pencarian skema/isi dan monitor query aktif (`SHOW FULL PROCESSLIST` / `pg_stat_activity`). |

---

## Benchmark Langsung 6 Arah (Reproducible)

Dijalankan dengan `--release` (`cargo test --release`) ke container **MariaDB 11.8.9**, **MySQL 8.4.13**, dan **PostgreSQL 17.12** pada Apple M4 (10 Core · 16 GB RAM · macOS `arm64` · `rustc 1.99.1` · Kiri `v0.3.0`).
Setiap pengujian mencakup pembacaan snapshot `READ ONLY` dengan *keyset chunking*, penulisan atomik per batch, dan **verifikasi checksum CRC32 tiap kolom & baris** (`TERVERIFIKASI`).

### 50.000 Baris per Skenario (`400.000` Total Baris Terverifikasi dalam `5,61 detik`)

| Arah Migrasi | Mode | Baris | Durasi | Kecepatan | Status |
| :--- | :--- | ---: | ---: | ---: | :--- |
| MariaDB 11 → MySQL 8.4 | Clone DDL + Data | 50.000 | 0,60 dtk | 83.023 baris/dtk | `TERVERIFIKASI` |
| MySQL 8.4 → MariaDB 11 | Clone DDL + Data | 50.000 | 0,47 dtk | 106.758 baris/dtk | `TERVERIFIKASI` |
| MariaDB 11 → MySQL 8.4 | Transfer Langsung | 50.000 | 0,51 dtk | 98.638 baris/dtk | `TERVERIFIKASI` |
| MySQL 8.4 → MariaDB 11 | Transfer Langsung | 50.000 | 0,44 dtk | 114.839 baris/dtk | `TERVERIFIKASI` |
| MariaDB 11 → PostgreSQL 17 | Lintas Engine | 50.000 | 1,26 dtk | 39.829 baris/dtk | `TERVERIFIKASI` |
| PostgreSQL 17 → MariaDB 11 | Lintas Engine | 50.000 | 0,43 dtk | **116.803 baris/dtk** | `TERVERIFIKASI` |
| MySQL 8.4 → PostgreSQL 17 | Lintas Engine | 50.000 | 1,18 dtk | 42.285 baris/dtk | `TERVERIFIKASI` |
| PostgreSQL 17 → MySQL 8.4 | Lintas Engine | 50.000 | 0,55 dtk | 91.618 baris/dtk | `TERVERIFIKASI` |

Jalankan simulasi 6 arah beserta benchmark `10k` / `50k` secara lokal:

```bash
cd tautdb
./scripts/simulate-6way.sh
./scripts/benchmark-6way.sh
```

---

## Instalasi & Auto-Update

Unduh installer bertanda tangan terbaru sesuai OS Anda di [**Releases**](https://github.com/kakeru007/TautDB/releases/latest):

- **macOS (Apple Silicon, macOS 11+)**: Buka `.dmg`, seret **TautDB** ke folder **Applications**. Saat pertama dibuka (belum pakai sertifikat Apple Developer ID), buka **System Settings → Privacy & Security → Open Anyway**.
- **Windows 10 / 11 (64-bit, x64)**: Jalankan `-setup.exe` (installer NSIS user-level tanpa prompt Administrator) atau `.msi`. Jika SmartScreen muncul di instalasi pertama, klik **More info → Run anyway**.
- **Update Tanpa Install Ulang**: Setelah terpasang, buka **Pengaturan → Pembaruan aplikasi → Cek Pembaruan** (atau biarkan TautDB cek otomatis saat dibuka) untuk mengunduh, memverifikasi tanda tangan, dan memperbarui aplikasi tanpa menghapus koneksi maupun sandi.

---

## Dibangun Bersama AI

TautDB dirancang dan dibangun melalui rekayasa berbasis AI (*human-directed AI engineering*) menggunakan:

- **Google Antigravity (Gemini)** — perancangan arsitektur fitur end-to-end, mesin migrasi lintas engine & paritas PostgreSQL, rekayasa UI/UX, otomasi E2E Playwright, penguatan keamanan, dan workflow rilis.
- **Claude** — tinjauan kode, audit keamanan & kelengkapan, analisis kasus tepi PostgreSQL, dan alur verifikasi otomatis.

Setiap perubahan di repositori ini wajib lolos seluruh gerbang CI otomatis sebelum masuk ke `main`:
- `cargo fmt --check` & `cargo clippy --all-targets --locked -- -D warnings`
- **196+ unit test Rust** (`cargo test --lib --locked`)
- Test integrasi **MariaDB 10.1 → 11.4 + TLS**, **PostgreSQL 13 → 17**, build & test **Windows x64**, serta **E2E UI Playwright** di CI Linux.

---

## Dukung TautDB

TautDB gratis dan open source. Kalau TautDB menghemat waktu Anda, Anda bisa mendukung pengembangannya:

- [**Trakteer**](https://trakteer.id/tautDB) — QRIS, e-wallet, transfer bank.
- [**SociaBuzz**](https://sociabuzz.com/tautdb/tribe) — untuk pendukung dari luar Indonesia; metode pembayaran yang tersedia tampil saat checkout.

Target saat ini adalah **Apple Developer ID**, agar build macOS bisa di-notarize dan terpasang tanpa langkah *Open Anyway*. Berikutnya **sertifikat code-signing Windows** untuk menghilangkan peringatan SmartScreen. Progresnya bisa dilihat di halaman donasi.

---

## Struktur Repo

```text
tautdb/
  ui/          Frontend tanpa bundler (HTML/CSS/JS, dwibahasa ID/EN & pintasan adaptif OS)
  src-tauri/   Backend Rust, driver engine, kunci kriptografi/updater, ikon desktop
  scripts/     Simulasi 6 arah, benchmark --release & skrip tanda tangan lokal macOS
  tests/       Suite uji E2E UI Playwright (MariaDB & PostgreSQL)
.github/       Workflow CI & Release (SHA-pinned), template PR/Issue, Dependabot
```

- **Dokumentasi teknis, build & test lengkap (English)**: [tautdb/README.md](../tautdb/README.md)
- **Panduan Kontribusi**: [CONTRIBUTING.md](../CONTRIBUTING.md) · **Keamanan**: [SECURITY.md](../SECURITY.md) · **Changelog**: [CHANGELOG.md](../CHANGELOG.md) · **Lisensi**: [Apache-2.0](../LICENSE) · **Nama & logo**: [TRADEMARK.md](../TRADEMARK.md)

Kodenya berlisensi Apache-2.0. Lisensi itu tidak mencakup nama dan logo **TautDB**: fork dipersilakan, tetapi mohon beri build yang dimodifikasi nama dan logo sendiri (lihat [TRADEMARK.md](../TRADEMARK.md), dalam bahasa Inggris).
