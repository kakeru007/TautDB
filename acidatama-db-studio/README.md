# ACIDATAMA DB STUDIO

Aplikasi desktop macOS (Rust + Tauri 2) untuk **manajemen multi-database** (**MariaDB**, **MySQL**, **PostgreSQL**, dan **SQLite**), **upgrade versi MariaDB**, dan **transfer data tanpa rusak**, dengan pemetaan kolom kustom (termasuk multi-kolom) dan verifikasi checksum setelah transfer.

## Menu

Audit Upgrade, Clone Database, Gabung Database, Transfer Kustom, Export / Import, dan Laporan dikelompokkan di submenu **Migrasi** pada bar menu atas.

| Menu | Fungsi |
| :--- | :--- |
| **Beranda** | Langkah kerja, status koneksi, laporan terakhir. |
| **Koneksi** | Simpan profil server sumber/tujuan. Password disimpan di **macOS Keychain**, bukan di file. Enkripsi TLS: **verifikasi penuh** (CA + nama host, CA internal PEM/DER opsional), **verifikasi CA saja**, tanpa verifikasi (ditandai tidak aman), atau mati. Tes koneksi menampilkan versi, `sql_mode`, charset, dan hak akses (`SHOW GRANTS`). Tersedia dialog **🚀 Siapkan Server Tujuan LTS…** untuk membuat konfigurasi *side-by-side* (`docker-compose.yml`, `docker run`, repo resmi OS) dan menjalankan container staging Docker lokal (`ads-lts-*` di `127.0.0.1`). |
| **Explorer database** | Sidebar kiri di semua halaman: pilih koneksi → database → tabel/view/fungsi/prosedur. Setelah database dipilih, daftar database diciutkan jadi satu baris pemilih (klik atau ⌘⇧D untuk ganti, Esc menutup) agar daftar tabel mendapat ruang penuh; ⌘B menyembunyikan/menampilkan sidebar. Tombol **↻** menyegarkan daftar database & tabel dari server (tabel baru dari luar aplikasi langsung terlihat, tanpa menutup aplikasi); tombol yang sama ada di tiap baris halaman Koneksi. |
| **DB Designer** | Seperti Navicat: buat/hapus database; buat/ubah/hapus tabel, kolom (tipe, panjang, unsigned, null, default, AI, PK, komentar, urutan), index, foreign key, engine/collation. Pratinjau SQL sebelum dijalankan; perubahan berisiko butuh konfirmasi; tab DDL & Data. Tab **View / Fungsi / Prosedur**: lihat, edit, buat, hapus — disimpan dengan `CREATE OR REPLACE` sehingga definisi yang salah ditolak dan objek lama tetap utuh. Tab **▶ Jalankan** untuk fungsi/prosedur: form parameter (IN/OUT/INOUT), pratinjau semua result set dan nilai OUT; mode **Baca saja** (sesi READ ONLY + ROLLBACK) atau **Auto-commit** dengan konfirmasi. |
| **SQL Query** | Editor SQL berwarna; **banyak tab query** (⌘T; klik dua kali tab untuk ganti nama, penomoran memakai nomor kosong terkecil; tiap tab punya koneksi, mode, sesi server, dan hasil sendiri), **saran otomatis** saat mengetik (tabel, kolom, alias, kata kunci); jalankan pilihan/semua (⌘↵ / ⇧⌘↵), banyak statement & `DELIMITER`. Mode **Baca saja** (default, READ ONLY), **Transaksi** (Commit/Rollback manual), **Auto-commit**. Statement berisiko (UPDATE/DELETE tanpa WHERE, DROP, TRUNCATE, tabel MyISAM non-transaksional) wajib dikonfirmasi. Query tersimpan & 200 riwayat terakhir disimpan lokal (`queries.json`, `history.json`). **Edit data langsung di grid** (ubah sel, tambah/hapus baris) untuk hasil SELECT satu tabel ber-PRIMARY KEY: satu transaksi, WHERE kunci + nilai lama (deteksi diubah orang lain), strict mode. |
| **Pengaturan** | **Kunci aplikasi**: Touch ID (atau password login Mac bila Touch ID belum diatur) lewat LocalAuthentication, password aplikasi opsional (PBKDF2 di Keychain, jeda bertingkat bila salah), kunci otomatis saat tidak aktif, ⌃⌘L. Saat terkunci backend menolak semua perintah. Tersedia pula kartu **Jadwal Versi LTS & EOL** untuk memperbarui jadwal rilis LTS dari `endoflife.date` atau URL katalog JSON kustom (atau mengembalikan ke tabel bawaan offline). |
| **Audit Upgrade** | Hanya membaca. Memeriksa engine non-InnoDB, tanggal `0000-00-00`, tabel tanpa PK, reserved word versi baru, DEFINER yatim, charset lama, versi tujuan < sumber, dan jumlah view/routine/trigger/event. |
| **Clone Database** | Menyalin struktur & data semua tabel ke server versi baru. Opsional: MyISAM→InnoDB, tanggal 0000→NULL, `ROW_FORMAT=DYNAMIC`, utf8mb4, serta salin view/routine/trigger/event (setelah data; event dibuat DISABLE). Tiap tabel ditransfer dalam 1 transaksi lalu diverifikasi. Foreign key dipasang **setelah** semua data masuk sehingga server ikut memvalidasi integritas referensial. |
| **Gabung Database** | Menyatukan beberapa database menjadi satu database dengan **prefix per database sumber** (mis. `iac_hrd.peg` → `iac.hrd_peg`). Prefix disarankan otomatis (database induk tanpa prefix, `iac_hrd` → `hrd_`) dan bisa diubah. **Pratinjau pemetaan** memblokir eksekusi bila ada bentrok nama, nama > 64 karakter, atau tabrakan tabel/view di tujuan. Tabel diproses seperti Clone (1 transaksi + verifikasi checksum); nama constraint & tabel rujukan FK ikut diberi prefix, termasuk FK antar-database yang digabung. View & trigger diberi prefix dan rujukan `` `db`.`objek` `` ditulis ulang; badan routine/trigger/event yang menyebut tabel tanpa nama database ditandai PERINGATAN. |
| **Pemetaan Tersimpan** | Halaman untuk mengelola pemetaan kolom Transfer Kustom yang disimpan di Mac ini (`mappings.json`): cari, lihat rincian per kolom tujuan (sumber, Lookup, Ganti nilai, Kolom terisi pertama, opsi), **ganti nama**, **hapus** setelah konfirmasi, ekspor/impor `.json`, dan **Buka di Transfer Kustom**. |
| **Transfer Kustom** | Tabel asal → tabel tujuan (**lintas server & lintas jenis database**: MariaDB, MySQL, PostgreSQL, SQLite). Per kolom tujuan bisa diisi dari 1 kolom, **gabungan beberapa kolom** (`CONCAT_WS` dengan pemisah), nilai tetap, NULL, atau **Ekspresi SQL** kustom (mendukung referensi kolom sumber lain seperti `COALESCE(NULLIF(tg2, '0000-00-00'), tgl)` dan `CASE WHEN ...`), ditambah transformasi (TRIM, kosong→NULL, tanggal 0000→NULL, hapus HTML, upper/lower, hapus selain angka, periode MMYYYY↔YYYYMM, **boolean teks Y/N, Ya/Tidak, true/false → 1/0**, potong sesuai panjang kolom) dan opsi **> N karakter → NULL** atau **> N karakter → potong (N)**. Ada filter WHERE, limit, dan mode INSERT / INSERT IGNORE / UPSERT. **Pemetaan tersimpan** (`mappings.json`, ⌘S / ⇧⌘S) menyimpan seluruh pemetaan kolom & opsi transfer agar bisa dimuat ulang kapan saja atau diterapkan ke pasangan tabel lain tanpa mengatur ulang kolom satu per satu. Pemetaan bisa di-**ekspor/impor** sebagai file `.json` untuk cadangan atau dipakai di Mac lain. **Lookup** mengisi kolom dari tabel lain di DB asal atau tujuan (1–2 langkah, bisa dirantai, kunci gabungan), mis. kunci teks atau id lama → `id` baru tabel Laravel. Pencocokan longgar (spasi & huruf diabaikan) atau persis; nilai tak ketemu/ambigu memblokir transfer atau diisi NULL; hasilnya diverifikasi balik per baris. **Ganti nilai** mengganti kode lama dengan nilai baru lewat daftar yang diisi sendiri (mis. kode agama → `islam` untuk enum di kode aplikasi): daftar nilai diambil dari data sumber beserta jumlah barisnya, pencocokan longgar/persis, dan nilai tak terdaftar memblokir, diisi NULL, atau dibiarkan. **Pilih kolom terisi pertama** menyatukan beberapa kolom lama jadi satu (mis. `tgk`/`tgp`/`tph` → `exit_date` berisi tanggal kolom yang terisi dan `exit_type` berisi label kolom itu): urutan = prioritas, NULL/kosong/`0000-00-00` dianggap kosong, baris dengan lebih dari satu kolom terisi memblokir, memakai yang pertama, atau mengikuti **kolom yang Anda akui** per kombinasi (mis. `tgk + tgp` → `tgp`) dari tabel bentrok di Validasi Penuh. **Bantuan perbaikan error (`Perbaiki ▾`) & lewati baris bermasalah**: tiap temuan di Validasi Penuh menjelaskan artinya dan menyediakan aksi 1 klik sesuai jenis masalah (mis. *Isi nilai pengganti (default)…*, *Ambil dari kolom sumber lain (fallback)…*, *Konversi boolean teks (Y/N, Ya/Tidak, true/false → 1/0)*, *Tulis ekspresi SQL kustom…*, *Lewati baris yang bermasalah*, *Hapus selain angka*, *Isi NULL bila terlalu panjang*, *Potong sesuai panjang kolom*, *Tanggal 0000-00-00 → NULL*, *Tambahkan nilai-nilai ini ke daftar*, *Pakai pencocokan persis*) serta tombol **Ke kolom ini**. Baris yang dilewati tidak dimigrasikan (database asal tidak berubah), sisa baris tetap diverifikasi checksum, eksekusi wajib konfirmasi jumlah baris yang dilewati, dan daftarnya bisa disimpan ke CSV (**Simpan daftar (CSV)…**, izin 0600). Lookup punya opsi **Nilai kosong → NULL** agar teks kosong tidak dianggap "tidak ketemu". Pilihan nama kolom dan tabel di editor pemetaan (kolom asal, gabungan, Lookup, Ganti nilai, Kolom terisi) bisa dicari dengan mengetik, begitu juga **+ kolom** dan tabel referensi di DB Designer. |
| **Export / Import** | **Export** database ke file `.sql` atau `.sql.gz` (pilih tabel; struktur, data, view/routine/trigger/event, opsional `DROP TABLE IF EXISTS`). Data dibaca dalam snapshot `READ ONLY`; FK ditulis sebagai `ALTER TABLE … ADD` setelah semua data; objek program paling akhir (DEFINER dilepas, event DISABLE). Tiap tabel diberi catatan `-- ADS-VERIFY` berisi jumlah baris + checksum per kolom & per baris. File ditulis ke `.part` (izin 0600) lalu di-rename; file lama hanya ditimpa setelah konfirmasi. **Import** file `.sql`/`.sql.gz` (export aplikasi ini, mysqldump, dll.) ke database pilihan secara streaming: **Pratinjau** menampilkan statement berisiko, tabel bentrok, dan statement yang dilewati (`USE`, `CREATE/DROP/ALTER DATABASE`); sesi strict + `foreign_key_checks=1` (strict dipasang lagi bila file mengubah `sql_mode`); statement berisiko butuh konfirmasi yang dicek backend; hasil diverifikasi terhadap checksum di file. Import tidak atomik — gunakan database kosong. |
| **Panduan** | Panduan lengkap di dalam aplikasi (tombol ? di setiap halaman). |
| **Laporan** | Setiap audit/clone/gabung/transfer/export/import (termasuk yang gagal) tersimpan sebagai JSON di `~/Library/Application Support/AcidatamaDBStudio/reports/`. |

## Jaminan keamanan data

1. **Validasi struktur** — kolom tujuan wajib (NOT NULL tanpa default) harus terpetakan; kolom yang dirujuk harus ada; kompatibilitas tipe diperiksa.
2. **Analisis isi data** dalam snapshot konsisten `READ ONLY` di sumber: NULL ke kolom NOT NULL, data lebih panjang dari kapasitas kolom tujuan, tanggal `0000-00-00`, teks non-angka ke kolom angka. Bila ada **error**, transfer tidak dijalankan.
3. **Penulisan aman** — sesi tujuan dipaksa `STRICT_ALL_TABLES` dan `foreign_key_checks=1`, sehingga server menolak (bukan memotong diam-diam) data yang tidak valid. Mode atomik (default) = 1 transaksi; error di baris mana pun berarti **ROLLBACK** total. Kedua sesi memakai `time_zone='+00:00'` agar nilai TIMESTAMP tidak bergeser.
4. **Verifikasi** — jumlah baris, checksum CRC32 per kolom, dan checksum per baris (semua kolom) dihitung di sumber (pada snapshot yang sama) dan di tujuan, lalu dibandingkan. Hasilnya `TERVERIFIKASI`, `TERVERIFIKASI_KONVERSI` (beda hanya pada kolom yang dikonversi tipe), `JUMLAH_SAJA` (tujuan tidak kosong / UPSERT), atau `TIDAK_COCOK`.
5. Operasi destruktif (kosongkan tabel tujuan, DROP tabel saat clone, statement berisiko di file import, menimpa file export) butuh centang konfirmasi eksplisit, dan backend menolaknya tanpa flag konfirmasi.

Batasan: user & hak akses (GRANT) tidak ikut disalin — buat ulang di server baru. Aplikasi tidak mengganti versi server itu sendiri (butuh akses ke mesin server); upgrade dilakukan side-by-side ke server versi baru. Untuk tabel sumber MyISAM tidak ada snapshot konsisten, jadi hentikan penulisan ke tabel asal selama transfer (aplikasi menampilkan peringatan ini).

## Build & jalankan

Butuh Rust (`rustup`) dan Tauri CLI (`cargo install tauri-cli --version "^2" --locked`).

```bash
cd acidatama-db-studio/src-tauri
cargo tauri dev        # jalankan dalam mode pengembangan
cargo tauri build      # hasil: target/release/bundle/macos/*.app dan bundle/dmg/*.dmg
../scripts/build-signed.sh   # build rilis bertanda tangan sertifikat lokal (lihat CONTRIBUTING.md → Rilis)
```

**Dialog izin Keychain:** build biasa memakai tanda tangan ad-hoc yang berubah setiap build, sehingga macOS menanyakan izin Keychain lagi setiap versi baru. DMG rilis ditandatangani sertifikat tetap: pilih **Always Allow** sekali, dan versi berikutnya tidak ditanya lagi.

**Izin Local Network (macOS 15+):** saat pertama kali konek ke server LAN (mis. `192.168.1.10`), macOS menampilkan dialog izin. Pilih *Allow*. Bila ditolak, koneksi gagal dengan `No route to host (os error 65)` walaupun server bisa di-ping dari Terminal. Aktifkan ulang di *System Settings → Privacy & Security → Local Network*. `Info.plist` berisi `NSLocalNetworkUsageDescription`, dan `bundle.macOS.signingIdentity = "-"` membuat identifier tanda tangan tetap `id.acidatama.dbstudio`, sehingga izin tidak hilang setiap kali build ulang.

Frontend berupa HTML/CSS/JS biasa di `ui/` (tanpa build step, memakai `window.__TAURI__`).

## Test

Test UI end-to-end (Playwright) menjalankan backend asli lewat bridge HTTP khusus test (`examples/ui_bridge.rs`, tidak ikut ter-bundle; password hanya di memori):

```bash
cd src-tauri && cargo run --example ui_bridge -- 1430 &        # lalu, dengan container test di atas berjalan:
PLAYWRIGHT_CORE=/path/ke/node_modules/playwright-core CHROME_PATH=/path/ke/chrome node ../tests/ui.test.js
```


```bash
cd acidatama-db-studio/src-tauri
cargo test                         # unit test

# Integration test terhadap MariaDB sungguhan (10.1.38 -> 11.4):
docker run -d --name ads_test_src101 -e MYSQL_ROOT_PASSWORD=testpw -p 127.0.0.1:3391:3306 mariadb:10.1.38
docker run -d --name ads_test_tgt114 -e MARIADB_ROOT_PASSWORD=testpw -p 127.0.0.1:3392:3306 mariadb:11.4
ADS_IT=1 ADS_SRC=127.0.0.1:3391 ADS_TGT=127.0.0.1:3392 ADS_PW=testpw cargo test -- --test-threads=1 --nocapture
```

Test TLS (`it_tls_modes`) butuh `ADS_TLS_DIR` berisi `ca.pem`/`other-ca.pem` dan dua server MariaDB ber-TLS di port 3393 (sertifikat untuk 127.0.0.1) & 3394 (sertifikat untuk nama host lain).

Integration test (`src/it_tests.rs`) mencakup audit, clone MyISAM/latin1 dengan zero date + BLOB + FK, transfer multi-kolom, pemblokiran data yang akan terpotong atau NULL, ROLLBACK atomik saat duplikat di tengah transfer, deteksi perubahan data oleh trigger di tujuan, INSERT IGNORE, salin view/routine/trigger/event (dependensi, DEFINER yatim, event DISABLE), gabung dua database dengan prefix (bentrok nama memblokir, FK lintas database, view/trigger berprefix), lookup Transfer Kustom (teks/id lama → id baru, rantai asal→tujuan, kunci gabungan, nilai tak ketemu/ambigu memblokir, mode NULL), ganti nilai (kode → enum kode aplikasi, nilai tak terdaftar, daftar nilai per byte), pilih kolom terisi pertama (3 kolom tanggal → jenis + tanggal, tanggal nol dianggap kosong, baris bentrok), BLOB ±40 MB melewati `max_allowed_packet`, dan detail server/siklus hidup versi. Test ini memakai registry koneksi di memori dan folder temp, jadi tidak menyentuh Keychain.

## Struktur kode (`src-tauri/src/`)

- `lib.rs` — `dispatch()` semua command (dipakai Tauri `call` & bridge test), event `progress`, pembatas 1 job tulis.
- `query.rs` — pemecah statement (DELIMITER), klasifikasi risiko, sesi per editor (read/tx/auto), cek engine non-transaksional, query tersimpan & riwayat.
- `objects.rs` — View/Function/Procedure: daftar, SHOW CREATE, simpan via CREATE OR REPLACE, rename, drop; jalankan routine (parameter, result set, OUT) dengan mode baca saja/auto-commit.
- `grid.rs` — syarat bisa-edit dari metadata kolom (satu tabel, kunci, bukan JOIN/VIEW/agregat), penerapan perubahan bertransaksi.
- `lock.rs` — kunci aplikasi (LocalAuthentication, password PBKDF2, rate limit), pengaturan `settings.json`.
- `designer.rs` — muat struktur, diff → CREATE/ALTER, validasi input, eksekusi strict.
- `store.rs` — profil koneksi (`engine`, JSON) + Keychain, penyimpanan laporan.
- `driver/` — abstraksi engine & dialek SQL (`mod.rs`), driver PostgreSQL (`pg.rs`), dan driver SQLite (`sqlite.rs`).
- `db.rs` — koneksi MariaDB/MySQL, quoting, metadata `information_schema`, strict mode.
- `audit.rs` — audit kompatibilitas upgrade.
- `transfer.rs` — pemetaan → SQL, preflight/analisis, eksekusi batch, verifikasi checksum.
- `clone.rs` — penyesuaian DDL (FK dilepas lalu dipasang ulang) dan clone per tabel.
- `dump.rs` — export ke file `.sql`/`.sql.gz` (snapshot, FK terakhir, catatan checksum) dan import streaming (pembaca statement DELIMITER-aware, strict, konfirmasi statement berisiko, verifikasi).
- `objcopy.rs` — salin view/routine/trigger/event setelah data (opsional dengan prefix nama).
- `merge.rs` — gabung beberapa database ke satu database: pemetaan prefix, deteksi bentrok, penulisan ulang nama di DDL/FK/view/trigger.
- `lifecycle.rs` — tabel EOL/LTS MariaDB & MySQL dan penilaian urgensi upgrade.
- `serverinfo.rs` — detail server untuk panel Koneksi.
