# Changelog

Semua perubahan penting **TautDB** dicatat di sini. Format mengikuti [Keep a Changelog](https://keepachangelog.com/id-ID/1.1.0/), versi mengikuti [SemVer](https://semver.org/lang/id/).

## [Belum dirilis]

### Diubah
- **CI**: job baru *Test PostgreSQL* dengan service PostgreSQL 13 dan 17 menjalankan seluruh test integrasi `it_pg*` (13 → 17 dan 17 → 17) serta E2E UI PostgreSQL (Designer, Clone, Audit). Test penjaga `it_pg_env_guard` (`ADS_REQUIRE_PG=1`) mencegah test dilewati diam-diam bila server tidak terjangkau. Test E2E PostgreSQL kini idempoten.
- Panduan: paragraf dukungan engine diperbarui (sebelumnya masih menyebut Audit, Clone, Monitor, dan Designer khusus MariaDB/MySQL).
- Test lama `driver::pg::it_pg_full_flow` diperbarui: Designer, Audit, Monitor, dan Find kini diuji berfungsi untuk PostgreSQL (sebelumnya menegaskan "belum didukung" dan tidak pernah berjalan di CI).

### Ditambahkan
- **Export / Import `.sql` / `.sql.gz` untuk PostgreSQL** (per schema; modul baru `dump_pg.rs`). Export dalam snapshot `REPEATABLE READ, READ ONLY`; file **tanpa nama schema** (dijalankan dengan `search_path` = schema tujuan, jadi bisa dimuat ke schema bernama lain) berisi tipe enum/domain → fungsi → tabel (rancangan sama dengan Clone) + data `INSERT` + constraint/index + posisi sequence → foreign key → view & materialized view (urut dependensi) → trigger (tidak menyala saat data dimuat). Per tabel dicatat checksum (md5 per kolom & baris, dijumlahkan) yang **diverifikasi saat import**. Import membaca streaming dengan pemecah statement PostgreSQL (string `E'..'`, `$tag$..$tag$`, komentar bersarang, `BEGIN ATOMIC`, `COPY … FROM stdin`), berjalan **atomik dalam satu transaksi** (gagal = rollback, schema tujuan tidak berubah; matikan "berhenti di error pertama" untuk melanjutkan), mencoba ulang CREATE yang menunggu dependensi, dan melewati owner, GRANT/REVOKE, `CREATE/DROP DATABASE`, perintah transaksi, serta perintah meta `psql`. File `pg_dump` teks standar dapat diimpor. UI menyesuaikan label (schema, fungsi/view/trigger, dialog atomik). Tes `it_pg_dump_*` dan E2E `tests/pg.dump.ui.test.js`.
- **Clone PostgreSQL kini menyalin tipe enum/domain, fungsi/prosedur, dan trigger.** Enum (urutan label dipertahankan) dan domain (default, NOT NULL, CHECK bertingkat, collation) dibuat lebih dulu; fungsi/prosedur dibuat sebelum tabel agar `DEFAULT`/`CHECK`/index yang memakainya bisa dipasang (yang bergantung pada tipe baris tabel dicoba lagi setelah tabel ada); trigger dipasang paling akhir sehingga tidak aktif saat data disalin, dengan status aktif/nonaktif sumber dipertahankan (termasuk `INSTEAD OF` pada view). Definisi diambil dari server (`pg_get_functiondef`/`pg_get_triggerdef`) dan dicek lintas versi (PostgreSQL 13 → 17). Isi fungsi yang menyebut nama schema sumber secara eksplisit tidak diubah dan dilaporkan bila schema tujuan berbeda. Agregat dan tipe composite/range masih dilaporkan sebagai tidak disalin. Perbaikan terkait: `CREATE TABLE` Clone kini memakai `search_path` schema tujuan (kolom bertipe enum/domain sebelumnya tidak ditemukan). Tes `it_pg_clone_functions_triggers_types` dan `it_pg_clone_function_failure_is_isolated`.
- **Bandingkan Skema (Schema Diff & Sync) untuk PostgreSQL → PostgreSQL**: membandingkan tabel, kolom, index btree, dan foreign key antar schema/server lalu menyusun DDL sinkronisasi. Semua perubahan dijalankan dalam **satu transaksi** (gagal = ROLLBACK). Penanganan khusus PostgreSQL: nama primary key tujuan dipertahankan (tidak DROP+ADD palsu), kolom *serial* tidak dianggap berbeda hanya karena nama schema/sequence-nya lain dan dibuat sebagai *identity* di tujuan, tabel baru dibuat menurut urutan foreign key, tabel partisi dilewati, ubah tipe kolom (`ALTER COLUMN ... TYPE`) dan `DROP CONSTRAINT` butuh konfirmasi. Index khusus (GIN/parsial/berekspresi) dan `CHECK` yang berbeda dilaporkan tetapi tidak disinkronkan otomatis untuk tabel yang sudah ada (pada tabel baru ikut dibuat). Test integrasi `it_pg_diff` (diuji dengan mutasi) dan langkah E2E di `tests/pg.clone.ui.test.js`.
- **Audit Upgrade untuk PostgreSQL**: membandingkan server sumber dan tujuan (versi, ekstensi yang belum tersedia di tujuan, encoding/collation), tipe yang dihapus di PostgreSQL 12+ dan tabel `WITH OIDS`, tabel tanpa primary key, pewarisan/UNLOGGED/identity `ALWAYS`, large object, hak akses, serta semua yang tidak disalin Clone (fungsi, trigger, enum/domain, sequence mandiri, partisi). Tombol *Audit Upgrade* dan *Clone Database* kini tampil di detail server PostgreSQL. Test integrasi `it_pg_audit` dan E2E di `tests/pg.clone.ui.test.js`.
- **Clone Database PostgreSQL → PostgreSQL** (mis. upgrade 13 → 17): menyalin satu schema — tabel, data (verifikasi checksum CRC32 per kolom & baris), constraint unique/check/exclusion dan index sekunder persis seperti sumber (GIN, parsial, berekspresi), foreign key dipasang setelah semua data masuk (termasuk `DEFERRABLE`), kolom *serial* menjadi *identity*, sequence dimajukan, serta view & materialized view sesuai urutan dependensi. Sequence mandiri, tabel partisi, dan hak akses **tidak** disalin dan dilaporkan sebagai peringatan (fungsi, trigger, dan tipe enum/domain: lihat di bawah). Opsi khusus MariaDB/MySQL disembunyikan di antarmuka untuk sumber PostgreSQL. Clone lintas engine ditolak dengan pesan yang jelas. Test integrasi `it_pg_clone` dan E2E `tests/pg.clone.ui.test.js` (aktif bila `ADS_PG` diset).
- **Backend DB Designer untuk PostgreSQL** (`designer_meta/load/plan/apply`, buat/hapus schema, hapus tabel): baca struktur lewat `pg_catalog` (kolom, identity, default, generated, komentar, index btree, FK), susun CREATE/ALTER, dan terapkan dalam **satu transaksi** (gagal = ROLLBACK, `lock_timeout` 15 dtk). Perubahan tipe, hapus kolom, dan ubah PRIMARY KEY butuh konfirmasi; `DROP SCHEMA` tanpa `CASCADE`. Index non-btree/berekspresi/parsial tidak ditampilkan dan tidak disentuh.
- **DB Designer untuk PostgreSQL di antarmuka**: editor kolom (tipe PostgreSQL, identity, default `now()`, komentar), index btree, foreign key (`NO ACTION`/`SET DEFAULT`), tombol *+ Schema* / *+ Tabel*, hapus schema/tabel, dan SQL pratinjau satu transaksi. Opsi khusus MySQL (Unsigned, ON UPDATE, Engine, Collation tabel, pindah urutan kolom, FULLTEXT/SPATIAL) tidak ditampilkan. E2E baru `tests/pg.ui.test.js` (aktif bila `ADS_PG` diset).
- **Cari di Database** dan **Monitor Server** kini mendukung **PostgreSQL**: pencarian skema (tabel, view, kolom + komentar, fungsi/prosedur) dan isi data per schema dalam transaksi `READ ONLY`; monitor memakai `pg_stat_activity` (proses, lama berjalan, wait event) dengan tombol *Batalkan Query* (`pg_cancel_backend`) dan *Putuskan Koneksi* (`pg_terminate_backend`). SQLite tetap tidak didukung (tidak ada server).
### Diperbaiki
- Transfer ke **PostgreSQL**: sequence identity/serial kini dimajukan ke `max(kolom)+1` setelah baris disalin dengan id eksplisit. Sebelumnya `INSERT` tanpa id di server tujuan gagal `duplicate key` (mis. setelah upgrade PostgreSQL 13 → 17). Berjalan dalam transaksi yang sama bila atomik; sequence tidak pernah dimundurkan; kegagalan hanya menjadi peringatan di laporan.
- **Clone PostgreSQL** kini membawa opsi sequence sumber (`START`, `INCREMENT`, `MINVALUE`/`MAXVALUE`, `CYCLE`, `CACHE`) dan posisinya: identity `START 1000 INCREMENT 5` yang sudah memberi 1000–1010 melanjutkan ke 1015 di tujuan, dan sequence serial yang sudah di 5000 melanjutkan ke 5001 (sebelumnya mulai dari `max(id)+1` dengan opsi bawaan). Kolom bertipe `"char"` (tipe internal berkutip) tidak lagi diubah menjadi `CHAR` oleh Designer/Clone.
- Sequence PostgreSQL yang belum pernah dipakai kini mulai dari `START` miliknya (mis. 1000) setelah Transfer/Clone, bukan di-reset ke 1; sequence dengan increment negatif tidak lagi dimajukan ke arah yang salah. Opsi sequence diterapkan dengan `RESTART` agar `START` baru berlaku. Tes baru `it_pg_clone_sequence_unusual` (belum terpakai, di batas maksimum, siklik, increment negatif, smallint, dan jalur gagal).

## [1.1.1] — 2026-12-09

### Diubah
- Rilis kecil untuk menguji alur pembaruan otomatis 1.1.0 → 1.1.1 (tidak ada perubahan perilaku).

## [1.1.0] — 2026-12-09

### Ditambahkan
- **Pembaruan otomatis** (macOS & Windows, `tauri-plugin-updater`): Pengaturan → *Pembaruan aplikasi* (cek manual, cek otomatis saat buka yang bisa dimatikan, `Pasang & Restart` dengan progres). Artefak diverifikasi minisign dengan public key tertanam. Pemasangan ditolak saat terkunci, ada transaksi SQL terbuka, atau transfer/clone berjalan. Workflow Release menandatangani artefak updater dan menerbitkan `latest.json`; `build-signed.sh` menandatangani ulang `.app.tar.gz` dan memperbarui entri macOS.
- **Tab Data di DB Designer bisa diedit** (MariaDB/MySQL, PostgreSQL, SQLite): ubah sel, `+ Baris`, hapus baris, dengan WHERE kunci + nilai lama dalam satu transaksi. Sel generated, biner, dan teks lebih dari 20.000 karakter terkunci (nilai besar dipotong di server, tidak diunduh utuh).
- **Transaksi manual di tab Data** (`🔒 Mulai Transaksi` → `Commit` / `Rollback`, command backend `tx_begin`). Perubahan grid dijalankan di dalam transaksi lewat `SAVEPOINT`, jadi batch yang gagal tidak membatalkan transaksi. Menyimpan struktur atau menghapus tabel/database meminta transaksi diselesaikan dulu agar tidak menunggu lock.
- Edit grid di **SQL Query** kini bisa dilakukan saat transaksi terbuka (`Terapkan ke Transaksi`).
- Peringatan di form koneksi bila host remote dipakai tanpa TLS maupun SSH Tunnel.
- **Diagram ERD** (menu **Alat** → *Diagram ERD*, atau klik kanan database/tabel di explorer): pratinjau tabel, kolom, primary key, dan relasi foreign key satu database untuk MariaDB, MySQL, PostgreSQL (per skema), dan SQLite. Tata letak otomatis berdasarkan ketergantungan FK, notasi *crow's foot* (garis putus-putus = FK boleh NULL), FK komposit & FK ke tabel sendiri, klik untuk menyorot relasi, seret tabel (posisi tersimpan per database), cari & fokus tabel, mode *hanya kolom kunci*, serta **Export SVG**. Hanya membaca metadata — isi tabel tidak disentuh.

### Diubah
- Koneksi **Read-Only** di SQL Query selalu dijalankan dalam transaksi `READ ONLY` di level database, apa pun mode yang dipilih (`auto`/`tx`).
- Classifier SQL menandai `WITH … INSERT/UPDATE/DELETE` dan `EXPLAIN ANALYZE <DML>` sebagai perintah tulis (butuh konfirmasi, ditolak di Read-Only). `EXPLAIN ANALYZE SELECT` tetap dianggap baca.
- Folder data aplikasi `0700`, file laporan `0600`. `write_private` menulis lewat file sementara + `rename` sehingga `connections.json` dan file lain tidak bisa setengah tertulis.
- Mutex yang *poisoned* tidak lagi membuat fitur macet sampai aplikasi di-restart.

### Diperbaiki
- Celah keamanan: profil Read-Only bisa dilewati lewat `WITH … DELETE` (PostgreSQL/MySQL 8), `EXPLAIN ANALYZE DELETE`, atau fungsi yang menulis data di mode `auto`/`tx`.
- Windows: helper `SSH_ASKPASS` tidak lagi memakai `echo %VAR%`. Password berisi `& | < > ^` sebelumnya gagal dan bisa menjalankan perintah; password non-ASCII kini dikirim sebagai UTF-8.
- `read_report` menolak path absolut/`\`/`:` di Windows.
- `ui_bridge` (alat test E2E) menolak request dengan Host/Origin selain loopback (mencegah DNS rebinding/CSRF).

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
