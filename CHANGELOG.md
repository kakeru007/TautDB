# Changelog

Semua perubahan penting **TautDB** dicatat di sini. Format mengikuti [Keep a Changelog](https://keepachangelog.com/id-ID/1.1.0/), versi mengikuti [SemVer](https://semver.org/lang/id/).

## [Belum dirilis]

## [1.0.0] — 2026-12-08

Rilis perdana **TautDB** (*open-source*, lisensi **Apache-2.0**, `dev.tautdb.studio`) — studio SQL desktop macOS Apple Silicon & toolkit migrasi database tanpa rusak (*lossless*) berbasis **Rust + Tauri 2**.

### Fitur Utama
- **Dukungan Multi-Database (MariaDB, MySQL, PostgreSQL, SQLite)**:
  - Explorer skema/database/tabel/view/routine, Data Grid interaktif (sortir, filter, paginasi, edit langsung bertransaksi dengan *optimistic locking*), **Value / JSON Inspector**, serta **SQL Query** multi-tab (mode Baca Saja / Transaksi / Auto-Commit, autocomplete `⌃Space`, dan **SQL Formatter** `⇧⌘F`).
  - **Ekspor & Impor CSV / Excel (`.xlsx`)** murni Rust dengan pemetaan kolom otomatis (`Auto-map`) dan transaksi atomik.
- **Organisasi Koneksi, Keamanan & SSH Tunnel**:
  - Profil koneksi dengan **Grup Koneksi** bergaya macOS, marker warna & rel pewarisan grup, tag kustom, *drag-and-drop*, serta mode **Read-Only** yang dijaga ketat di backend.
  - **Native OpenSSH Tunnel** (`/usr/bin/ssh`) mendukung Private Key, Password (`SSH_ASKPASS`), dan `ssh-agent` / `~/.ssh/config`, ditambah mode TLS (`verify`, `verify_ca`, `insecure`, `off`).
  - Penyimpanan seluruh kredensial di **macOS Keychain** dan kunci aplikasi **Touch ID / LocalAuthentication** + fallback PBKDF2.
- **Mesin Migrasi Tanpa Rusak & Pipeline Lintas-Engine 6 Arah**:
  - **Transfer Kustom & Batch Pipeline** lintas **MariaDB ↔ MySQL ↔ PostgreSQL ↔ SQLite**: mendukung `LEFT/INNER JOIN`, seluruh 11 transformasi, Lookup 1–2 langkah, Ganti Nilai, Kolom Terisi Pertama, Ekspresi SQL, validasi isi penuh *read-only* (`Perbaiki ▾`), lewati baris bermasalah + CSV (`0600`), `INSERT` / `INSERT IGNORE` / `UPSERT`, transaksi atomik (`ROLLBACK`), serta verifikasi **checksum CRC32 terkanonikalisasi**.
  - **Half-Duplex O(N) Keyset Chunked Streaming** (`chunk_size_for_col_kinds`, batch ≤ 2.000 parameter & ≤ 2 MB, TCP keepalive 30s, `tune_long_session`, `ensure_alive`) — mencapai hingga **116.803 baris/detik** (50.000 baris) lengkap dengan transaksi atomik dan verifikasi CRC32.
  - Modal progres **2-Bar** (keseluruhan + per tabel) dengan indikator fase, stopwatch langsung, dan heartbeat server.
- **Perangkat Upgrade & Administrasi MariaDB / MySQL**:
  - **Audit Upgrade Versi**, **Clone Database** (`MyISAM → InnoDB`, auto-fix `ERROR 1075`, `utf8mb4`, `ROW_FORMAT=DYNAMIC`, deferred FK, views/routines/triggers/events), **Gabung Multi-DB (Prefix)**, **DB Designer** visual, **Bandingkan & Sinkronkan Skema**, **Export/Import `.sql`/`.sql.gz`**, **Monitor Server**, dan **Cari di Database**.
  - **Provision LTS Multi-Runtime (`Docker` / `Kiri` / `Podman` / `Native OS`)**: katalog LTS/EOL hybrid (`endoflife.date` + fallback offline), generator Compose & CLI, peluncur container staging lokal `ads-lts-*`, serta pilihan mode penyimpanan **Named Volume**, **Bind Mount (Folder Host)** dengan pemilih folder macOS native, dan **Ephemeral**.
  - **Antarmuka Dwibahasa `ID | EN`** dengan pengalih bahasa instan & panduan pengguna lengkap kedua bahasa.
