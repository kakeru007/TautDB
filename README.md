# Panduan Upgrade Database MariaDB 10.1.38 ke MariaDB 10.11 LTS (Zero Data Loss — Siap Laravel 13)

Dokumen ini menjelaskan proses migrasi dan upgrade database dari file dump **`all_databases_2026-10-27.sql` (6.88 GB / 7.385.940.289 bytes)** hasil `mysqldump --all-databases` **MariaDB 10.1.38** menuju **MariaDB 10.11 LTS** dengan jaminan **Zero Data Loss** untuk digunakan pada ekosistem **Laravel 13**.

---

## 1. Konsolidasi 23 Database Menjadi 1 Database Tunggal (`iac`)

Berdasarkan pemindaian menyeluruh oleh `process_dump.php`, seluruh **23 Database Aplikasi** di dalam `all_databases_2026-10-27.sql` dikonsolidasikan menjadi **1 Database Tunggal bernama `iac`** menggunakan aturan prefix modul (**0 bentrokan nama** pada seluruh 1.265 tabel, 52 views, 4.417 routines, dan 11 triggers):

| Database Asal | Prefix Objek di Database `iac` | Tabel | Views | Stored Procedures | Stored Functions | Triggers |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| `iac` | *(tanpa prefix)* | 150 | 22 | 573 | 28 | 7 |
| `iac_acc` | `acc_` | 197 | 9 | 658 | 51 | 4 |
| `iac_agr` | `agr_` | 110 | 0 | 0 | 0 | 0 |
| `iac_agro` | `agro_` | 47 | 1 | 0 | 0 | 0 |
| `iac_che` | `che_` | 12 | 0 | 42 | 1 | 0 |
| `iac_clog` | `clog_` | 29 | 2 | 179 | 7 | 0 |
| `iac_doc` | `doc_` | 14 | 0 | 14 | 1 | 0 |
| `iac_edp` | `edp_` | 20 | 0 | 25 | 2 | 0 |
| `iac_evap` | `evap_` | 1 | 0 | 0 | 0 | 0 |
| `iac_gaf` | `gaf_` | 13 | 0 | 61 | 2 | 0 |
| `iac_hrd` | `hrd_` | 245 | 1 | 737 | 72 | 0 |
| `iac_lab` | `lab_` | 15 | 0 | 75 | 3 | 0 |
| `iac_mka` | `mka_` | 16 | 0 | 0 | 0 | 0 |
| `iac_mkt` | `mkt_` | 127 | 13 | 657 | 36 | 0 |
| `iac_mpc` | `mpc_` | 82 | 0 | 267 | 20 | 0 |
| `iac_produksi` | `produksi_` | 49 | 0 | 312 | 15 | 0 |
| `iac_tbg` | `tbg_` | 3 | 0 | 169 | 0 | 0 |
| `iac_tts` | `tts_` | 78 | 0 | 186 | 18 | 0 |
| `iac_utl` | `utl_` | 45 | 4 | 206 | 0 | 0 |
| `koperasi0726` | `koperasi0726_` | 1 | 0 | 0 | 0 | 0 |
| `koperasi0826` | `koperasi0826_` | 2 | 0 | 0 | 0 | 0 |
| `koperasi1026` | `koperasi1026_` | 1 | 0 | 0 | 0 | 0 |
| `wilayah` | `wilayah_` | 8 | 0 | 0 | 0 | 0 |
| **Total di `iac`** | **1 Database (`iac`)** | **1.265** | **52** | **4.161** | **256** | **11** |

### Transformasi Otomatis untuk Ekosistem Laravel 13

1. **Konsolidasi 23 Database $\rightarrow$ 1 Database Tunggal (`iac`)**:
   - Seluruh referensi tabel, *Foreign Key constraints*, *Triggers*, *Views*, dan *Stored Procedures/Functions* otomatis ditulis ulang ke dalam 1 database `iac` sesuai prefix modul di atas.
2. **Konversi 100% Tabel ke `ENGINE=InnoDB` (`990` Tabel MyISAM $\rightarrow$ InnoDB)**:
   - Seluruh **1.265 tabel** di database `iac` menggunakan `ENGINE=InnoDB` dan `ROW_FORMAT=DYNAMIC` (mendukung penuh `DB::transaction()`, *row-level locking*, dan *foreign key*).
   - **Auto-Fix Composite `AUTO_INCREMENT` Key**: Pada 4 tabel eks-MyISAM yang menaruh kolom `AUTO_INCREMENT` di urutan kedua/keempat pada *composite primary key* (`iac.pbjk`, `iac.pbk_copy2`, `iac.hrd_ptkp`, `iac.mkt_oek`), tool otomatis menambahkan index `KEY idx_auto_<col> (<col>)` agar tidak gagal dengan `ERROR 1075` di InnoDB.
3. **Normalisasi Kolom `DATE` / `DATETIME` / `TIMESTAMP` & `'0000-00-00'` $\rightarrow$ `NULL`**:
   - Sebanyak **3.004 kolom tanggal non-PK** diubah dari `NOT NULL` / `DEFAULT '0000-00-00'` menjadi **`NULL DEFAULT NULL`**.
   - Saat proses *streaming* data (`restore-dump`), seluruh nilai `'0000-00-00'` dan `'0000-00-00 00:00:00'` pada baris data otomatis diubah menjadi **`NULL`** secara *on-the-fly* sehingga 100% kompatibel dengan Carbon/Eloquent dan *Strict SQL Mode* di Laravel 13.
4. **Konversi 13 Kolom Berisi Data JSON Menjadi Tipe Data Native `JSON` di Database `iac`**:
   - `iac.agro_activity_log.properties` (`json DEFAULT NULL`)
   - `iac.agro_agro_customers.files` (`json DEFAULT NULL`)
   - `iac.doc_doa.mta` (`json DEFAULT NULL`)
   - `iac.doc_doc.dep` (`json DEFAULT NULL`)
   - `iac.doc_doc.mjd` (`json DEFAULT NULL`)
   - `iac.doc_log.old` (`json DEFAULT NULL`)
   - `iac.doc_log.new` (`json DEFAULT NULL`)
   - `iac.doc_mjs.nip` (`json NOT NULL`)
   - `iac.hrd_kpi_details.score_rules` (`json DEFAULT NULL`)
   - `iac.hrd_t_absensi_userinfo_cache.userinfo_data` (`json NOT NULL`)
   - `iac.mkt_ar.ar_address` (`json DEFAULT NULL`)
   - `iac.mkt_invoice_handover.marketing_checklist` (`json DEFAULT NULL`)
   - `iac.utl_powr_pln_rencana.detail_json` (`json DEFAULT NULL`)
   *(Catatan: Kolom `iac.acc_bgtk.ctt` tetap dipertahankan sebagai `LONGTEXT` karena berisi campuran 221 baris catatan teks biasa dan 240 baris JSON agar tidak ada baris teks yang tertolak oleh constraint `json_valid` MariaDB 10.11).*

---

## 2. Mengapa File `all_databases_2026-10-27.sql` Tidak Boleh Di-Import Mentah (`mysql < dump.sql`) ke MariaDB 10.11?

Jika file `all_databases_2026-10-27.sql` di-import secara mentah ke MariaDB 10.11, akan terjadi **4 masalah fatal**:

1. **Kerusakan Tabel Sistem `mysql` (`mysql.user` & `mysql.proc`)**:
   - Baris `60703–61601` di dalam dump memuat `DROP TABLE IF EXISTS user; CREATE TABLE user ...` dan `DROP TABLE IF EXISTS proc; CREATE TABLE proc ...` milik MariaDB 10.1.38.
   - Di MariaDB 10.4+, autentikasi berpindah ke `mysql.global_priv` (dan `mysql.user` adalah `VIEW`), serta tabel `mysql.proc` di MariaDB 10.11 memiliki **21 kolom** (tambahan kolom `aggregate`), sedangkan di 10.1.38 hanya **20 kolom**.
   - **Solusi Otomatis**: `process_dump.php` mengisolasi blok sistem `mysql` agar tidak merusak MariaDB 10.11, lalu mengekstrak seluruh **4.417 Stored Procedures & Functions** dari `mysql.proc` menjadi statement DDL standar `CREATE PROCEDURE` / `CREATE FUNCTION` di `backups/prepared_dump/03_routines.sql` (beserta fallback 21-kolom di `03b_proc_table_1011.sql`).
2. **Kegagalan Pembuatan Cross-Database View yang Memanggil Stored Function**:
   - Beberapa View (seperti `iac.view_hpp_get_bb`) memanggil Stored Function lintas database (`iac_edp.get_periode`).
   - **Solusi Otomatis**: `migrate_mariadb.sh restore-dump` memasang seluruh 4.417 Stored Functions & Procedures **sebelum** mengeksekusi `04_views.sql` (2-pass).
3. **Trigger Terpanggil Ganda Saat Pemuatan Data**:
   - Terdapat 11 Trigger (seperti `insert_pbj` pada `iac.pbj_loc` yang otomatis menambah `saldo_qti` dan `saldo_jrp` pada tabel `iac.inv`).
   - **Solusi Otomatis**: Seluruh Trigger dipisahkan ke `05_triggers.sql` dan baru dipasang **paling akhir** setelah seluruh data selesai di-stream.
4. **Hemat Ruang Disk (Streaming Langsung Tanpa Duplikasi File 7.4 GB)**:
   - Seluruh artefak skema di `backups/prepared_dump/` hanya berukuran **~13 MB**, sedangkan data 7.4 GB dialirkan (*streamed*) langsung dari `all_databases_2026-10-27.sql` ke MariaDB 10.11 tanpa membuat file duplikat di disk.

---

## 3. Artefak Migrasi 1 Database (`iac`) yang Sudah Disiapkan (`backups/prepared_dump/`)

Proses ekstraksi (`./migrate_mariadb.sh prepare-dump`) **sudah dijalankan** dan menghasilkan file siap pakai di `backups/prepared_dump/`:

- `01_databases.sql` : Pembuatan **1 database tunggal `iac`** dengan `utf8mb4_general_ci`.
- `02_schemas_no_data.sql` : Seluruh 1.265 `CREATE TABLE` di dalam database `iac` (`ENGINE=InnoDB`, `ROW_FORMAT=DYNAMIC`, kolom tanggal `NULL DEFAULT NULL`, dan 13 kolom `JSON` native).
- `02b_normalize_zero_dates.sql` : Skrip pengaman tambahan pasca-impor untuk memastikan tidak ada tanggal `'0000-00-00'` yang tersisa di 669 tabel.
- `03_routines.sql` : Seluruh **4.417 Stored Procedures & Functions** yang telah dikonsolidasikan ke dalam database `iac`.
- `03b_proc_table_1011.sql` : Fallback 21-kolom `mysql.proc` khusus MariaDB 10.11 untuk database `iac`.
- `04_views.sql` : Seluruh **52 Views** yang telah dikonsolidasikan ke dalam database `iac`.
- `05_triggers.sql` : Seluruh **11 Triggers** di dalam database `iac` yang dipasang setelah data selesai dimuat.
- `06_users_grants.sql` : Akun `Server_Iac` dan `readonly_user` dengan hak akses penuh ke database `iac`.
- `manifest.json` & `audit_dump_report.txt` : Manifest lengkap untuk verifikasi **Zero Data Loss**.

---

## 4. Cara Menjalankan Restore & Verifikasi ke MariaDB 10.11 LTS

### Langkah 1: Pastikan Container Target MariaDB 10.11 LTS Menyala
```bash
cd /Volumes/Project/mariadb-migration-tool
docker compose -f docker-compose.mariadb1011.yml up -d
```

### Langkah 2: Jalankan Restore dari Dump & Verifikasi Zero Data Loss
```bash
# Menjalankan Restore 6 Tahap ke 1 Database Tunggal `iac`
./migrate_mariadb.sh restore-dump

# Menjalankan Verifikasi Integritas 100% terhadap manifest dump
./migrate_mariadb.sh verify-dump
```

---

## 5. Konfigurasi Koneksi Tunggal di Laravel 13 (`config/database.php` / `.env`)

Karena seluruh 23 database telah digabungkan ke dalam **1 database tunggal `iac`**, konfigurasi di **Laravel 13** menjadi jauh lebih sederhana (cukup 1 koneksi utama yang mendukung penuh `DB::transaction()`, Eloquent Relationships lintas modul, dan Carbon/JSON casting):

```ini
DB_CONNECTION=mariadb
DB_HOST=127.0.0.1
DB_PORT=3311
DB_DATABASE=iac
DB_USERNAME=root
DB_PASSWORD=toor
```

---

## Kontribusi & Alur Kerja

Perubahan masuk ke `main` lewat **Pull Request** yang lolos CI dan di-review. Lihat [CONTRIBUTING.md](CONTRIBUTING.md) untuk alur lengkap, [SECURITY.md](SECURITY.md) untuk melaporkan celah keamanan, dan [CHANGELOG.md](CHANGELOG.md) untuk riwayat rilis. Aplikasi desktop: [acidatama-db-studio/README.md](acidatama-db-studio/README.md).
