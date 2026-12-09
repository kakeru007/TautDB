# Panduan Kontribusi

Terima kasih ingin membantu TautDB. Aplikasi ini mengubah data database produksi, jadi alur kerjanya mengutamakan **review** dan **test otomatis** sebelum kode masuk ke `main`.

## Alur kerja singkat (GitHub Flow)

```
issue  →  branch  →  commit  →  Pull Request  →  CI hijau + review  →  squash merge ke main  →  tag rilis
```

1. **Mulai dari issue.** Cari atau buat issue (template *Laporan bug* / *Usulan fitur*). Untuk perubahan besar, diskusikan desainnya di issue dulu.
2. **Buat branch dari `main` terbaru**, satu branch untuk satu topik:

   | Awalan | Untuk | Contoh |
   | :--- | :--- | :--- |
   | `feat/` | fitur baru | `feat/export-csv` |
   | `fix/` | perbaikan bug | `fix/grid-null-decimal` |
   | `docs/` | dokumentasi | `docs/panduan-tls` |
   | `refactor/`, `chore/` | perapian, CI, dependensi | `chore/update-tauri` |

   ```bash
   git switch main && git pull
   git switch -c feat/export-csv
   ```
3. **Commit kecil dan jelas.** Kalimat pertama ≤ 72 karakter, kata kerja di awal, bahasa Indonesia atau Inggris konsisten dalam satu PR:
   `Tambah ekspor hasil query ke CSV` · `Perbaiki NULL pada kolom DECIMAL di grid`
4. **Jalankan pemeriksaan lokal** (lihat di bawah) sebelum push.
5. **Buka Pull Request ke `main`** dan isi template PR. Tandai *Draft* bila belum siap di-review.
6. **CI harus hijau** dan **minimal 1 approval** (perubahan di jalur tulis data wajib di-review pemilik kode, lihat `.github/CODEOWNERS`).
7. **Squash merge.** Branch otomatis terhapus setelah merge.
8. **Rilis** dibuat dengan tag versi (bagian *Rilis* di bawah).

> `main` selalu dalam keadaan bisa dirilis. Jangan push langsung ke `main`.

## Menyiapkan lingkungan

Kebutuhan: macOS, [Rust](https://rustup.rs) (stable), Node.js 20+, Docker.

```bash
cd tautdb/src-tauri
cargo install tauri-cli --version "^2" --locked   # sekali saja
cargo tauri dev                                  # jalankan aplikasi
```

## Pemeriksaan sebelum push

Semua ini juga dijalankan CI (`.github/workflows/ci.yml`) di setiap PR.

```bash
cd tautdb/src-tauri
cargo fmt                                   # rapikan format
cargo clippy --all-targets -- -D warnings   # lint, warning = error
cargo test --lib                            # unit test

# Integration test terhadap MariaDB sungguhan (10.1 sumber, 11.4 tujuan)
docker run -d --name ads_test_src101 -e MYSQL_ROOT_PASSWORD=testpw -p 127.0.0.1:3391:3306 mariadb:10.1.38
docker run -d --name ads_test_tgt114 -e MARIADB_ROOT_PASSWORD=testpw -p 127.0.0.1:3392:3306 mariadb:11.4
ADS_IT=1 ADS_SRC=127.0.0.1:3391 ADS_TGT=127.0.0.1:3392 ADS_PW=testpw cargo test --lib -- --test-threads=1

# Test UI end-to-end (setelah integration test di atas)
cargo run --example ui_bridge -- 1430 &
cd ../tests && npm ci && npx playwright-core install chromium && npm test

# Integration test PostgreSQL (13 sumber, 17 tujuan; CI menjalankannya sebagai job "Test PostgreSQL")
docker run -d --name ads_pg13 -e POSTGRES_PASSWORD=testpw -e POSTGRES_DB=appdb -p 127.0.0.1:5413:5432 postgres:13-alpine
docker run -d --name ads_pg17 -e POSTGRES_PASSWORD=testpw -e POSTGRES_DB=appdb -p 127.0.0.1:5417:5432 postgres:17-alpine
ADS_REQUIRE_PG=1 ADS_PG=127.0.0.1:5413 ADS_PG_TGT=127.0.0.1:5417 ADS_PW=testpw cargo test --lib it_pg -- --test-threads=1   # 13 → 17
ADS_REQUIRE_PG=1 ADS_PG=127.0.0.1:5417 ADS_PW=testpw cargo test --lib it_pg -- --test-threads=1                              # 17 → 17
# E2E UI PostgreSQL (Designer, Clone, Audit); pastikan tidak ada ui_bridge lama di port itu (`lsof -ti tcp:1437`)
cargo run --example ui_bridge -- 1437 &
cd ../tests && ADS_PG=127.0.0.1:5417 ADS_PW=testpw BRIDGE_PORT=1437 node pg.ui.test.js && ADS_PG=127.0.0.1:5417 ADS_PW=testpw BRIDGE_PORT=1437 node pg.clone.ui.test.js
```

Tanpa `ADS_PG` test PostgreSQL dilewati. `ADS_REQUIRE_PG=1` membuat test penjaga gagal bila server tidak terjangkau, agar tidak ada test yang dilewati diam-diam.

## Aturan keamanan data (wajib untuk perubahan di jalur tulis)

File `transfer.rs`, `clone.rs`, `designer.rs`, `grid.rs`, `query.rs`, dan `lock.rs` menjaga data produksi. Perubahan di sana **tidak boleh melemahkan** jaminan berikut, dan harus disertai test:

- Data sumber hanya dibaca, dalam transaksi `READ ONLY` / snapshot konsisten.
- Sesi tulis selalu `STRICT_ALL_TABLES` dan `foreign_key_checks=1` — data tidak valid ditolak, bukan dipotong.
- Perubahan data atomik: gagal di tengah → `ROLLBACK`; hasil transfer diverifikasi checksum.
- Aksi destruktif (DROP, TRUNCATE, DELETE tanpa WHERE, hapus kolom) butuh konfirmasi eksplisit **yang dicek di backend**, bukan hanya di UI.
- SQL dari pengguna/desain dibangun dengan identifier ber-quote dan nilai sebagai parameter; input yang masuk ke SQL divalidasi.
- Saat aplikasi terkunci, `dispatch` menolak semua perintah kecuali buka kunci.
- Password hanya di macOS Keychain; tidak pernah ditulis ke file, log, laporan, atau test.

## Data & rahasia

- Jangan commit file `.env`, dump SQL, backup database, password, atau IP/hostname produksi. `.gitignore` memakai pola whitelist: file baru di root repo tidak ikut git kecuali didaftarkan di sana.
- Gunakan data contoh buatan di test. Samarkan data sensitif di screenshot dan lampiran issue.
- Temukan celah keamanan? Ikuti [SECURITY.md](SECURITY.md), jangan buka issue publik.

## Rilis (maintainer)

Versi mengikuti [SemVer](https://semver.org): `MAJOR.MINOR.PATCH`.

1. Buat PR `chore/release-x.y.z` yang:
   - menaikkan `version` di `tautdb/src-tauri/Cargo.toml` **dan** `tauri.conf.json`,
   - memindahkan isi *Belum dirilis* di `CHANGELOG.md` ke bagian versi baru.
2. Setelah merge: `git tag vX.Y.Z && git push origin vX.Y.Z`.
3. Workflow *Release* membuat draf GitHub Release berisi `.dmg` (tanda tangan ad-hoc).
4. Di Mac maintainer: `tautdb/scripts/build-signed.sh --upload vX.Y.Z`. Script ini mem-build ulang dengan sertifikat tanda tangan lokal, memverifikasinya, lalu mengganti `.dmg` & `.app.tar.gz` di draf. Periksa draf, lalu klik *Publish*.

### Tanda tangan lokal

Build ad-hoc (`signingIdentity: "-"`) punya identitas yang berubah setiap build, sehingga macOS menanyakan izin Keychain (*"…wants to use your confidential information stored in dev.tautdb.studio"*) lagi di setiap versi baru. Rilis ditandatangani sertifikat self-signed yang tetap. Pengguna cukup memilih **Always Allow** sekali; versi berikutnya yang ditandatangani sertifikat yang sama tidak ditanya lagi.

Buat sertifikat **sekali** di Mac maintainer:

1. Buka **Keychain Access** → menu *Keychain Access* → *Certificate Assistant* → *Create a Certificate…*
2. Name: `TautDB` · Identity Type: *Self Signed Root* · Certificate Type: *Code Signing* → *Create*.
3. Bila `codesign` menolak sertifikat yang belum dipercaya: klik dua kali sertifikat itu → *Trust* → *Code Signing: Always Trust*.
4. Cek: `security find-identity -p codesigning` menampilkan `"TautDB"`.

Aturan keamanan untuk private key sertifikat ini:

- **Jangan diekspor dan jangan diunggah** ke GitHub Secrets atau CI. Siapa pun yang memegang key ini bisa membuat aplikasi yang membaca password koneksi pengguna tanpa dialog Keychain. Karena itu penandatanganan hanya dilakukan di Mac maintainer, bukan di workflow.
- Bila key bocor atau Mac hilang: hapus sertifikat, buat sertifikat baru, rilis ulang, dan umumkan agar pengguna mencabut izin lama. Caranya: Keychain Access → item `dev.tautdb.studio` → *Access Control* → hapus aplikasi lama.
- Sertifikat ini tidak menggantikan Apple Developer ID: Gatekeeper tetap memperingatkan saat aplikasi pertama kali dibuka.

### Pembaruan otomatis

Aplikasi membaca `latest.json` dari GitHub Release terbaru dan memverifikasi artefak dengan public key di `tauri.conf.json` (`plugins.updater.pubkey`). Ini **kunci berbeda** dari sertifikat code signing di atas.

- Kunci dibuat sekali: `cargo tauri signer generate -w ~/.tauri/tautdb.key`. Private key tidak pernah di-commit; kehilangannya berarti pengguna lama tidak bisa diperbarui otomatis.
- Simpan di GitHub Actions secrets `TAURI_SIGNING_PRIVATE_KEY` (isi file) dan `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` (kosong bila tanpa password).
- `build-signed.sh` memakai `~/.tauri/tautdb.key` (atau `TAURI_SIGNING_PRIVATE_KEY_PATH`) untuk menandatangani ulang `.app.tar.gz` dan memperbarui entri `darwin-*` di `latest.json` pada draf. Draf harus dipublikasikan agar `releases/latest/download/latest.json` melayaninya.
- Repo harus public agar endpoint tanpa token bisa diakses.

## Review

Reviewer memeriksa: kebenaran, keamanan data (checklist di template PR), test yang memadai, kejelasan UI & pesan error (bahasa Indonesia), dan dokumentasi/Panduan ikut diperbarui. Beri komentar yang spesifik dan usulkan perbaikannya.
