# Changelog

Semua perubahan penting dicatat di sini. Format mengikuti [Keep a Changelog](https://keepachangelog.com/id-ID/1.1.0/), versi mengikuti [SemVer](https://semver.org/lang/id/).

## [Belum dirilis]

## [2.0.0] — 2026-12-07

### Ditambahkan
- **Rebrand ke TautDB (`dev.tautdb.studio`) & Lisensi Apache-2.0**: pembaruan identitas penuh pada crate Rust, konfigurasi Tauri, UI, dokumentasi GitHub berbahasa Inggris (`README.md`), `LICENSE`, skrip penandatanganan lokal (`scripts/build-signed.sh`), serta workflow rilis GitHub.
- **Native OpenSSH Tunnel (`src-tauri/src/ssh.rs`)**: terintegrasi ke koneksi MariaDB, MySQL, dan PostgreSQL lengkap dengan pilihan mode autentikasi, validasi anti flag-injection, dan resolusi endpoint otomatis.
- **SQL Formatter (`⇧⌘F`) & Value/JSON Inspector**: pemformat SQL bawaan (`ui/sql_format.js`) pada editor SQL Query serta laci inspeksi nilai panjang / JSON (`#val-drawer`) pada Data Grid & hasil query.
- **Antarmuka Dwibahasa `ID | EN` (`ui/i18n.js`, `ui/help_en.js`)**: pengalih bahasa langsung di bilah atas beserta dokumentasi bantuan bahasa Inggris.
- **Organisasi Koneksi & Keamanan Akses**: grup koneksi, penanda warna dengan pewarisan grup & rel gaya macOS (`.conn-rail`), tag koneksi, mode **Read-Only** yang dijaga di backend, drag-and-drop pointer antar grup, serta dropdown koneksi collapsible di sidebar.
- **Pintasan Upgrade ke LTS & Modal Progres 2-Bar**: tombol cepat konteks *Upgrade ke LTS* di Detail Server, Provision LTS, Audit Upgrade, dan Clone Database, serta modal progres dengan bilah keseluruhan + per tabel, indikator fase (`1. Analisis → 2. Salin data → 3. Verifikasi`), stopwatch langsung, dan heartbeat server.
- **Provision LTS Multi-Runtime & Mode Penyimpanan Data (`provision.rs`, UI Provision)**:
  - Filter jenis penyediaan: **Docker** (deteksi otomatis via `PATH`, **Kiri**, OrbStack, Rancher Desktop, dan Docker Desktop), **Podman** (`compose.yml`, `podman run`, serta cek status & jalankan/hentikan container `ads-lts-*`), dan **Native OS** (`apt` / `dnf` / Homebrew tanpa container).
  - 3 mode penyimpanan data container: **Named Volume** (nama otomatis atau kustom), **Bind Mount (Folder Host / On Mounting)** dengan pemilih folder macOS native (`Pilih Folder…`) + pembuatan folder otomatis (`create_dir_all`), dan **Ephemeral** (sementara tanpa `-v`).
  - Penyesuaian path data engine (`MariaDB`/`MySQL` `/var/lib/mysql`, `PostgreSQL ≤ 17` `/var/lib/postgresql/data`, `PostgreSQL ≥ 18` `/var/lib/postgresql`), validasi keamanan anti *flag-injection* & *path traversal*, kolom *Mount / Volume* pada daftar container aktif, serta perlindungan agar volume/folder host tidak ikut terhapus saat container dihentikan.
- **Simulasi & Benchmark 6 Arah (`scripts/simulate-6way.sh`, `scripts/benchmark-6way.sh`)**: matriks pengujian & tolok ukur otomatis lintas MariaDB 11 ↔ MySQL 8.4 ↔ PostgreSQL 17, mencapai hingga **116.803 baris/detik** (50.000 baris) dengan transaksi atomik dan verifikasi checksum CRC32 terkanonikalisasi.

### Diubah
- **Penyelarasan UI & Toolbar**: tinggi seragam `30px` pada kontrol bilah atas (`Cari… ⌘K`, `ID | EN`, pemilih tema) serta bilah aksi checklist dan form grid berlabel `.hint`.

### Diperbaiki
- **Half-Duplex O(N) Keyset Chunked Streaming & Stabilitas Sesi Panjang (`transfer.rs`, `xtransfer.rs`, `db.rs`, `clone.rs`, `merge.rs`, `provision.rs`)**: membaca sumber secara bertahap dengan keyset cursor dan menguras buffer sumber sebelum menulis ke tujuan (`chunk_size_for_col_kinds` adaptif untuk BLOB/TEXT/JSON/standar, batas batch ≤ 2.000 parameter & ≤ 2 MB) untuk mencegah deadlock/putus koneksi `max_allowed_packet` maupun macet I/O container VM (termasuk Kiri/Docker), disertai TCP keepalive 30 detik, `tune_long_session()`, `ensure_alive()`, dan argumen tuning container staging Docker LTS.

## [1.9.0] — 2026-12-01

### Ditambahkan
- **Dukungan Multi-Database (MariaDB, MySQL, PostgreSQL, SQLite)**:
  - Profil koneksi kini memiliki pilihan jenis database (`mariadb` default, `mysql`, `postgres`, `sqlite`) dengan abstraksi driver & dialek SQL (`src-tauri/src/driver/`), port default otomatis (`3306`/`5432`), pemilih file lokal `.db`/`.sqlite` (dibuka dengan `SQLITE_OPEN_READ_WRITE` agar typo path tidak membuat file kosong), dukungan TLS untuk PostgreSQL (`native-tls` + CA kustom), dan jadwal siklus hidup EOL resmi PostgreSQL (11–18).
  - Untuk **PostgreSQL** dan **SQLite**, kini tersedia: Tes Koneksi & Detail Server, Explorer schema/database/tabel/view/kolom, pratinjau Data Grid (sortir, filter, paginasi) & DDL read-only, **SQL Query** multi-tab (mode Baca saja / Transaksi / Auto-commit, dollar-quoting `$$...$$`, `PRAGMA`, pembatalan query), **edit grid langsung** bertransaksi (`grid_apply` dengan optimistic locking), serta **Export & Import CSV / Excel (`.xlsx`)**.
  - **Transfer Kustom & Batch Pipeline Lintas-Engine** (`src-tauri/src/xtransfer.rs`): kini mendukung seluruh kombinasi antara **MariaDB**, **MySQL**, **PostgreSQL**, dan **SQLite**, lengkap dengan validasi pratinjau, `LEFT/INNER JOIN`, seluruh 11 transformasi, Lookup 1–2 langkah, Ganti Nilai (`distinct_values`), Pilih Kolom Terisi Pertama, opsi lewati baris bermasalah + CSV (`export_skipped`), `INSERT` / `INSERT IGNORE` / `UPSERT`, transaksi atomik (`ROLLBACK`), penanganan deadlock file SQLite yang sama, dan verifikasi checksum CRC32 terkanonikalisasi.
  - Penjaga eksplisit (`require_mysql_family`) tetap berlaku pada alat migrasi & DDL yang masih khusus MariaDB/MySQL (*DB Designer*, *Audit Upgrade*, *Clone*, *Gabung*, *Export/Import SQL*, *Bandingkan Skema*, *Monitor Server*, *Cari di Database*).
- **Pembaruan Katalog LTS/EOL Hybrid & Penyiapan Server Tujuan LTS (`src-tauri/src/lifecycle.rs`, `src-tauri/src/provision.rs`)**:
  - **Pengaturan → Jadwal Versi LTS & EOL**: mendukung pembaruan jadwal EOL/LTS MariaDB, MySQL, dan PostgreSQL secara daring dari `endoflife.date` maupun URL katalog JSON / mirror kustom (disimpan lokal di `lifecycle_cache.json`), tombol kembalikan ke katalog bawaan offline, serta pemilihan target LTS terbaik otomatis.
  - **🚀 Siapkan Server Tujuan LTS…** (dari halaman **Koneksi** maupun **Detail Server**): membuat rancangan *side-by-side* (`docker-compose.yml`, perintah `docker run`, serta panduan repositori resmi Ubuntu/Debian `apt`, RHEL/Rocky `dnf`, macOS `brew`) sekaligus mengelola **Staging Docker Lokal** aman (khusus prefix `ads-lts-*`, hanya terikat ke `127.0.0.1`, password acak 20 karakter, menunggu kesiapan server, serta opsi simpan otomatis ke daftar koneksi sebagai `Tujuan · Staging`).

## [1.8.0] — 2026-11-30

### Ditambahkan
- Transfer Kustom: dukungan **gabung tabel sumber (`LEFT JOIN` / `INNER JOIN`)** di DB asal (`+ Tambah LEFT JOIN`), mendukung multi-tabel berantai (`j1`, `j2`, …), multi-kunci `ON`, saran kunci `ON` otomatis, opsi pencocokan *Abaikan spasi & huruf*, pemakaian seluruh kolom join (`j1.kolom`) di semua mode pemetaan (**1 kolom**, **Gabung multi-kolom**, **Ekspresi SQL**, **Ganti nilai**, **Lookup**, dan **Kolom terisi pertama**), ikut tersimpan di **Pemetaan Tersimpan** & **Batch Pipeline**, kualifikasi otomatis kolom (`s.`/`j1.`) agar kolom bernama sama tidak ambigu, deteksi otomatis *fan-out* (baris ganda) saat Validasi Penuh, serta verifikasi checksum penuh.
- Transfer Kustom: **`VIEW` di database sumber** kini dapat dipilih langsung pada dropdown sumber **Tabel / View**.

### Diperbaiki
- Perbaikan ekspansi variabel `${UPLOAD_TAG}` dan `${VER}` di `acidatama-db-studio/scripts/build-signed.sh` agar kompatibel dengan Bash 3.2 bawaan macOS.

## [1.7.0] — 2026-11-27

### Ditambahkan
- **Batch Pipeline** (**Migrasi → Batch Pipeline**): jalankan banyak **Pemetaan Tersimpan** secara berurutan dalam satu antrean, lengkap dengan *Preflight semua langkah*, opsi *Hentikan pipeline jika ada langkah gagal* (`stop_on_error`), pembatalan aman di tengah proses, serta laporan gabungan tersimpan di folder `reports/`.
- **Data Grid Interaktif** (tab Data pada **DB Designer**): sortir klik header kolom (`ASC`/`DESC`/`reset`), filter kolom dengan berbagai operator (`mengandung`, `diawali`, `=`, `!=`, `>`, `<`, `IS NULL`, `IS NOT NULL`) & hitung total cocok, serta ubah lebar kolom dengan menyeret pembatas header.
- **Cari di Database** (**Alat → Cari di Database**): pencarian cepat lintas skema (tabel, view, kolom, routine) dan isi data seluruh tabel dalam 1 database secara `READ ONLY`, dilengkapi tautan langsung ke struktur tabel atau tab Data terfilter.
- **Export / Import CSV & Excel (`.xlsx`)** (**Alat → CSV & Excel (.xlsx)**, juga dari tombol cepat di tab Data & hasil **SQL Query**): ekspor ke `.xlsx` murni Rust (header tebal, baris atas *freeze*, nilai string seperti NIP berawal nol `00123` terjaga) maupun `.csv` (pemisah koma/titik koma/tab, UTF-8 BOM opsional), serta impor `.xlsx`/`.csv` dengan pemilih sheet/pemisah, pemetaan kolom otomatis (`Auto-map`), pratinjau sampel, dan mode `INSERT` / `INSERT IGNORE` / `UPSERT` atomik.
- **Bandingkan & Sinkronkan Skema / Structure Sync** (**Alat → Bandingkan Skema**): bandingkan tabel, kolom, index, dan foreign key antara dua database/server dengan opsi *Abaikan perbedaan collation*, *Abaikan perbedaan engine*, *Sertakan perintah DROP*, pratinjau DDL gabungan, dan konfirmasi eksplisit pada perintah destruktif atau koneksi `PRODUKSI`.
- **Monitor Server** (**Alat → Monitor Server**): pantau statistik beban server (`Threads_connected`, `Threads_running`, `Slow_queries`, `Innodb_row_lock_current_waits`, `Uptime`) dan daftar proses `SHOW FULL PROCESSLIST` dengan auto-refresh (`3/5/10 dtk`), inspeksi SQL penuh, serta aksi `Stop Query` (`KILL QUERY`) & `Putus` (`KILL CONNECTION`) (sesi monitor sendiri dan proses sistem terlindungi).
- **Command Palette (`⌘K`)**, **menu klik kanan Explorer** (tabel & database), **penanda lingkungan koneksi** (`PRODUKSI` / `STAGING` / `LOKAL/DEV`), **Explorer sidebar resizable**, serta **chip filter & sticky action bar** di Transfer Kustom.

### Diubah
- Navigasi bar atas memakai set ikon SVG monoline yang konsisten dan menambahkan tombol langsung **Designer** serta dropdown **Alat ▾** tanpa mengubah pintasan `⌘1..⌘9`; dukungan `@media (prefers-reduced-motion: reduce)` ditambahkan di stylesheet.

## [1.6.0] — 2026-11-23

### Ditambahkan
- Transfer Kustom: mode pemetaan **Ekspresi SQL** (`mode: "expr"`) per kolom tujuan untuk ekspresi SQL kustom dan referensi kolom sumber lain (mis. `COALESCE(NULLIF(tg2, '0000-00-00'), tgl)` dan `CASE WHEN ckd = 'Y' THEN 1 ELSE 0 END`), lengkap dengan validasi keamanan ekspresi SQL, evaluasi hasil di *Contoh hasil 10 baris pertama* & *Validasi Penuh*, serta verifikasi checksum.
- Transfer Kustom: transformasi **Boolean teks (Y/N, Ya/Tidak, true/false → 1/0)** (`bool_to_01`) di menu **Transformasi (`+ tambah ▾`)**, dan opsi cepat baru di **Perbaiki ▾**: **Ambil dari kolom sumber lain (fallback)…** (untuk error `null`/`tanggal`, termasuk menangani `'0000-00-00'` dan teks kosong), **Konversi boolean teks (Y/N, Ya/Tidak, true/false → 1/0)** (untuk error `angka` pada `tinyint(1)`/`bit(1)`/`bool`), **Tulis ekspresi SQL kustom…**, serta tampilan contoh baris pada error `tanggal` dan `angka`.

## [1.5.0] — 2026-11-17

### Ditambahkan
- Transfer Kustom: opsi **Potong sesuai panjang kolom (`LEFT`)** / **`> N karakter → potong (N)`** di menu **Transformasi (`+ tambah ▾`)**, di bawah transformasi kolom teks yang berbatas panjang, dan sebagai aksi 1 klik **Potong sesuai panjang kolom** pada tombol **Perbaiki ▾** error `panjang` (termasuk untuk kolom `NOT NULL`). Nilai yang melebihi kapasitas kolom tujuan dipotong secara eksplisit ke panjang kolom tujuan, dilaporkan sebagai peringatan berisi jumlah serta contoh barisnya di Validasi Penuh, dan tetap diverifikasi checksum.

## [1.4.0] — 2026-11-16

### Ditambahkan
- Transfer Kustom, Validasi Penuh: **Bantuan perbaikan error (`Perbaiki ▾`) & lewati baris bermasalah**. Tiap temuan error/peringatan menampilkan penjelasan singkat dan aksi perbaikan 1 klik yang sesuai konteks kolom tujuan (*Isi nilai pengganti (default)…* untuk mengisi baris NULL/kosong/`0000-00-00` agar tetap bisa masuk ke kolom NOT NULL dan bisa diterapkan sekaligus ke kolom sejenis lainnya, *Ubah format kunci MMYYYY → YYYYMM (032025 → 202503)* / *YYYYMM → MMYYYY (202503 → 032025)* — juga tersedia di menu Transformasi untuk mode 1 kolom, gabungan, dan Lookup, *Lewati baris yang bermasalah*, *Pakai pencocokan persis*, *Tambahkan nilai-nilai ini ke daftar*, *Isi NULL untuk nilai tak terdaftar*, *Biarkan nilai apa adanya*, *Isi NULL bila terlalu panjang*, *Hapus selain angka*, *Tanggal 0000-00-00 → NULL*, *Pakai kolom pertama pada urutan*) serta tombol **Ke kolom ini** untuk menyorot baris kolom di editor pemetaan. Opsi **Lewati baris yang bermasalah** menyaring baris sumber yang gagal di kolom tersebut (mis. kunci Lookup `employee_id` yang tidak ada di `users.nip`, NULL di kolom NOT NULL, terlalu panjang, tanggal 0000, bukan angka) tanpa mengubah database asal; baris yang lolos tetap ditransfer dan diverifikasi checksum, eksekusi mewajibkan konfirmasi eksplisit yang diperiksa backend, dan daftar baris yang dilewati (kunci primer, kolom tujuan, alasan, nilai asal) bisa diekspor ke file CSV (**Simpan daftar (CSV)…**, izin 0600, rumus spreadsheet dinetralkan).
- Tombol **↻ Segarkan** per koneksi (di explorer dan di tiap baris halaman Koneksi) serta per database (di samping kotak cari tabel): memuat ulang daftar database & tabel dari server tanpa menutup aplikasi, misalnya setelah tabel baru dibuat oleh migrasi Laravel. Aplikasi melaporkan tabel/database yang baru atau hilang, dan pilihan di Transfer Kustom, Clone, Gabung, Audit, Export/Import, serta SQL Query ikut diperbarui tanpa menghapus pilihan/centangan. Bila server tidak terjangkau, daftar lama tetap dipakai.
- **Pemetaan Tersimpan** (submenu Migrasi): halaman khusus untuk melihat daftar pemetaan kolom Transfer Kustom yang tersimpan, dengan pencarian (nama, tabel, database, koneksi), rincian koneksi/opsi transfer/kolom tujuan beserta cara mengisinya (termasuk Lookup, Ganti nilai, dan Kolom terisi pertama), **ganti nama**, **hapus**, ekspor/impor, dan tombol **Buka di Transfer Kustom**. Ganti nama hanya mengubah nama; nama tidak boleh kosong atau sama dengan pemetaan lain.

### Diubah
- **Pilihan nama kolom dan tabel kini bisa dicari** di editor pemetaan Transfer Kustom (kolom asal, kunci gabungan, tabel & kolom Lookup, kolom Ganti nilai, kolom Terisi pertama) dan di DB Designer (**+ kolom** pada Index/Foreign Key, tabel referensi, kolom referensi). Klik, ketik sebagian nama, ↑/↓ lalu Enter. Daftar tidak lagi terpotong di dalam tabel yang bisa digulir.
- Menghapus pemetaan tersimpan yang sudah tidak ada kini menampilkan pesan *tidak ditemukan*, tidak lagi diam-diam dianggap berhasil.

## [1.3.0] — 2026-11-12

### Ditambahkan
- **Export / Import Database** (submenu Migrasi). **Export** database ke file `.sql` atau `.sql.gz` dengan dialog simpan macOS: pilih tabel, struktur, data, view/routine/trigger/event, dan opsional `DROP TABLE IF EXISTS`. Data dibaca dalam snapshot konsisten `READ ONLY`; foreign key ditulis setelah semua data; objek program paling akhir (DEFINER dilepas, event DISABLE, rujukan nama database asal dibuang). Tiap tabel mendapat catatan jumlah baris + checksum per kolom & per baris. File ditulis ke `.part` dengan izin 0600 lalu di-rename, dan file yang sudah ada hanya ditimpa setelah konfirmasi. **Import** file `.sql`/`.sql.gz` (hasil export ini, mysqldump, atau alat lain) ke database pilihan secara streaming: **Pratinjau file** menunjukkan statement berisiko, tabel yang sudah ada, dan statement yang dilewati (`USE`, `CREATE/DROP/ALTER DATABASE`). Sesi tujuan strict + `foreign_key_checks=1` (strict dipasang lagi bila file mengubah `sql_mode`; file yang mematikan FK check diberi peringatan). Statement berisiko butuh konfirmasi yang dicek backend. View/routine yang dependensinya belum ada dicoba ulang di akhir, dan file hasil export diverifikasi per tabel terhadap checksum di file. Laporan berlabel EXPORT / IMPORT.
- Transfer Kustom, **Pemetaan tersimpan**: tombol **Ekspor…** menulis pemetaan pilihan ke file `.json` (cadangan atau untuk dipakai di Mac lain) dan **Impor…** menambahkan pemetaan dari file itu ke daftar. Pemetaan hasil impor mendapat ID baru; nama yang sudah ada diberi akhiran *(impor)* sehingga tidak ada yang tertimpa. ID koneksi yang tidak dikenal di Mac lain diabaikan dan koneksi yang sedang dipilih yang dipakai.

## [1.2.0] — 2026-11-09

### Ditambahkan
- Transfer Kustom: **Pemetaan tersimpan** (`mappings.json`) untuk menyimpan, memuat ulang, memperbarui, menyimpan baru, atau menghapus konfigurasi pemetaan kolom (semua mode pemetaan, transformasi, aturan bentrok, opsi `> N karakter → NULL`, pasangan database/tabel sumber & tujuan, serta filter WHERE dan opsi transfer) dengan tombol **Simpan Pemetaan** (`⌘S` / `⇧⌘S`) dan **Terapkan ke Tabel Ini**.
- Transfer Kustom: opsi per kolom **> N karakter → NULL** untuk kolom tujuan teks yang boleh NULL. Nilai yang lebih panjang dari kolom tujuan diisi NULL (tidak dipotong) alih-alih memblokir transfer, dicatat sebagai peringatan dengan jumlah dan contoh barisnya, dan tetap diverifikasi checksum.
- Transfer Kustom, Validasi Penuh: error **panjang** (data melebihi kapasitas kolom tujuan) dan **NULL di kolom NOT NULL** kini menampilkan jumlah baris yang bermasalah dan hingga 5 contoh (kunci primer, nama kolom, nilai hasil pemetaan, dan panjangnya), sehingga tidak perlu mencari barisnya lewat query sendiri.
- Transfer Kustom, **Ganti nilai**: opsi **Nilai kosong → NULL**, aktif otomatis bila kolom tujuan boleh NULL. Teks kosong tidak perlu didaftarkan dan tidak lagi memblokir.
- Transfer Kustom: transformasi **Hapus selain angka** (mis. NIK yang berisi titik/spasi).
- Transfer Kustom, **Lookup**: "Nilai kosong → NULL" juga aktif untuk pemetaan yang tersimpan sebelum opsi itu ada (bila kolom tujuan boleh NULL). Kolom asal/pencocok yang dipilih dua kali (mis. `code+code`) ditolak dengan pesan yang jelas.
- Transfer Kustom, **Pilih kolom terisi pertama**: tabel *Baris dengan lebih dari satu kolom terisi* di Validasi Penuh, per kombinasi kolom (mis. `tgk + tgp`), dengan jumlah baris dan contoh berisi kunci primer serta nama kolom (`id=12, tgk=2012-02-09, tgp=2012-02-09`). Untuk tiap kombinasi bisa dipilih kolom yang diakui; pilihan berlaku sekaligus untuk semua kolom tujuan bersumber sama (mis. `exit_type` dan `exit_date`).
- Transfer Kustom, **Lookup**: opsi **Nilai kosong → NULL**, sehingga teks kosong/spasi tidak lagi dianggap "tidak ketemu", sedangkan kode lain yang tidak ada tetap memblokir. Aktif otomatis untuk kolom tujuan yang boleh NULL.
- Transfer Kustom: mode pemetaan **Pilih kolom terisi pertama** untuk menyatukan beberapa kolom lama menjadi satu kolom baru (mis. kolom tanggal `tgk`/`tgp`/`tph` → `exit_date` dan `exit_type` bernilai `resigned`/`retired`/`terminated`). Urutan kolom adalah prioritas; hasilnya bisa nilai kolom yang terisi atau label yang Anda tetapkan per kolom. NULL, teks kosong/spasi, dan tanggal `0000-00-00` dianggap kosong. Baris dengan lebih dari satu kolom terisi memblokir transfer (default, dengan jumlah dan contoh) atau memakai kolom pertama. Hasil diverifikasi checksum seperti kolom biasa.
- Transfer Kustom: mode pemetaan **Ganti nilai (kode → nilai)** untuk kode lama yang pasangannya tidak ada di tabel (mis. kode agama → `islam` untuk enum PHP yang disimpan di kolom `varchar`). Tombol **Ambil nilai dari data** mengisi daftar nilai yang dipakai di tabel asal beserta jumlah barisnya. Pencocokan abaikan spasi tepi & huruf (default) atau persis. Nilai tak terdaftar memblokir transfer (default, dengan contoh & jumlah baris di Validasi Penuh), diisi NULL, atau dibiarkan. Hasil diverifikasi checksum seperti kolom biasa.
- Transfer Kustom: mode pemetaan **Lookup (cari id/nilai)** untuk migrasi ke tabel ber-`id` (mis. Laravel). Kolom tujuan diisi hasil pencarian di tabel DB asal atau tujuan, 1–2 langkah yang bisa dirantai (mis. id lama → keterangan → id baru), termasuk kunci gabungan. Pencocokan default mengabaikan spasi tepi & huruf besar/kecil, opsi persis. Nilai yang tidak ketemu memblokir transfer (default) atau diisi NULL; nilai ambigu selalu memblokir. Setelah transfer, id di tujuan dipetakan balik ke kuncinya dan dibandingkan per kolom & per baris. Kolom `xxx_id` mendapat saran tabel `xxx`/`xxxs` di DB tujuan.
- **Gabung Database** (submenu Migrasi): satukan beberapa database menjadi satu database dengan prefix per database sumber (mis. `iac_hrd.peg` → `hrd_peg`), seperti skrip CLI konsolidasi. Prefix disarankan otomatis dan bisa diubah. **Pratinjau pemetaan** memblokir eksekusi bila ada bentrok nama, nama > 64 karakter, atau tabrakan tabel/view di tujuan. Tiap tabel disalin dalam 1 transaksi + verifikasi checksum. FK dipasang setelah data semua database masuk, dengan nama constraint & tabel rujukan berprefix (termasuk FK antar-database yang digabung). View & trigger ikut diberi prefix dan rujukannya ditulis ulang. Badan routine/trigger/event yang menyebut tabel tanpa nama database ditandai peringatan. Laporan berlabel GABUNG.
- SQL Query: **ganti nama tab** dengan klik dua kali tab. Tab yang sudah tersimpan ikut mengganti nama query tersimpannya; nama tab yang belum disimpan ikut tersimpan di sesi dan dipakai sebagai nama default saat klik Simpan.
- **Jalankan & pratinjau Function / Procedure** di DB Designer (tab **▶ Jalankan**): form parameter otomatis dari `information_schema.PARAMETERS` (IN/OUT/INOUT, tombol NULL), hasil semua result set dalam tab, nilai parameter OUT/INOUT, salin SQL/hasil, dan **Buka di SQL Query**. Mode **Baca saja** (default) menjalankan di sesi `READ ONLY` lalu ROLLBACK, dan menolak routine (termasuk procedure yang dipanggilnya) yang bisa mengubah sesi menjadi READ WRITE. Mode **Auto-commit** wajib konfirmasi yang diperiksa backend. Nilai parameter dikirim sebagai literal, bukan ekspresi SQL. Setiap eksekusi tercatat di riwayat query.
- SQL Query: `CALL` procedure yang menghasilkan beberapa result set kini menampilkan **semua** result set (tab `· set 2`, `· set 3`, … hanya baca), tidak hanya yang pertama.

### Diubah
- DMG rilis kini ditandatangani sertifikat tetap (bukan ad-hoc), sehingga dialog izin Keychain *"…wants to use your confidential information…"* cukup dijawab **Always Allow** sekali dan tidak muncul lagi di setiap versi baru. Maintainer memakai `scripts/build-signed.sh` untuk build & mengganti file di draf release; private key tidak disimpan di CI.

### Diperbaiki
- SQL Query: hasil SELECT lebih dari "Maks. baris tampil" (mis. 100) kini bisa dilihat lewat tombol **‹ Sebelumnya / Berikutnya ›**; sebelumnya hanya N baris pertama yang bisa diakses. Nomor baris mengikuti halaman, dan penyimpanan dari grid tetap memuat ulang halaman yang sama.
- SQL Query: nomor tab tidak lagi terus bertambah — menutup *Query 1* lalu membuka tab baru kembali memberi *Query 1* (nomor terkecil yang kosong).

## [1.1.0] — 2026-11-04

### Ditambahkan
- Tab query ganda di SQL Query, explorer database di sisi kiri, dan saran otomatis (nama tabel/kolom) saat mengetik. Kontribusi aldomarcelino.

### Diubah
- Bar navigasi atas lebih ringkas: Audit Upgrade, Clone Database, Transfer Kustom, dan Laporan digabung dalam submenu **Migrasi** (bisa dibuka dengan klik atau keyboard ↓ / Esc). Pintasan ⌘5–⌘8 tetap berlaku.
- Explorer database memberi ruang lebih untuk daftar tabel: setelah database dipilih, daftar database diciutkan menjadi satu baris pemilih (klik atau ⌘⇧D untuk ganti database, Esc untuk menutup). Tab Tabel/View/Fungsi/Proc kini satu baris, kotak cari bersebelahan dengan tombol **+ Tabel**, dan baris daftar lebih rapat.

### Diperbaiki
- Memuat ulang daftar tabel tidak lagi mengosongkan cache view/fungsi/procedure di explorer.
- Menyembunyikan explorer database (tombol panel di kiri atas / ⌘B) tidak lagi menjepit konten halaman ke kolom selebar 0. Tombolnya kini berikon panel sidebar dan menunjukkan status tampil/tersembunyi.

## [1.0.0] — 2026-11-03

Rilis pertama ACIDATAMA DB STUDIO.

### Ditambahkan
- Koneksi dengan password di macOS Keychain dan TLS terverifikasi (CA internal, verifikasi CA saja).
- DB Designer: database, tabel, kolom, index, foreign key, view, function, procedure; pratinjau SQL sebelum dijalankan.
- SQL Query: mode baca saja / transaksi / auto-commit, konfirmasi statement berisiko, peringatan tabel non-transaksional, edit data langsung di grid, query tersimpan & riwayat.
- Audit upgrade, clone database (MyISAM → InnoDB, tanggal 0000 → NULL, perbaikan error 1075), transfer kustom multi-kolom dengan verifikasi checksum.
- Kunci aplikasi dengan Touch ID / password Mac dan password aplikasi opsional.
- Tema terang / gelap / ikuti sistem; logo & palet brand Acidatama.
- Tab Data & grid hasil query yang rapi: satu baris per record, tipe kolom, angka rata kanan, pilihan baris per halaman, salin halaman.
- Alur kerja GitHub: CI (lint, unit & integration test MariaDB 10.1 & 11.4, test TLS, E2E UI), workflow rilis macOS, template PR & issue, CODEOWNERS, Dependabot, CONTRIBUTING.md, SECURITY.md.

### Catatan
- Build untuk Apple Silicon (M1/M2/M3/M4) dan belum ditandatangani Apple Developer ID / dinotarisasi — macOS menampilkan peringatan saat pertama dibuka (lihat petunjuk instalasi di halaman Release).
