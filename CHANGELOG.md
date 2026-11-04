# Changelog

Semua perubahan penting dicatat di sini. Format mengikuti [Keep a Changelog](https://keepachangelog.com/id-ID/1.1.0/), versi mengikuti [SemVer](https://semver.org/lang/id/).

## [Belum dirilis]

### Ditambahkan
- Koneksi: penilaian siklus hidup versi server setelah Tes Koneksi — status *kritis / segera / disarankan / direkomendasikan*, skor urgensi 0–100, tanggal End Of Life, dan rekomendasi versi tujuan (MariaDB 11.4 LTS / MySQL 8.4 LTS).
- Koneksi: tombol **Detail Server** — lama aktif, ukuran & isi tiap database (tabel, non-InnoDB, view, routine, trigger, event), engine, variabel penting, temuan kesiapan, dan langkah upgrade mandiri.
- Clone Database: opsi **Salin view, routine, trigger & event** (default aktif). Dibuat setelah data terverifikasi, urut dependensi, dengan `sql_mode` asli; rujukan nama database sumber diganti; event dibuat DISABLE; DEFINER yang tidak ada di tujuan dilepas dan ditandai peringatan.

### Diperbaiki
- Transfer/clone tabel ber-BLOB/TEXT besar gagal karena satu batch INSERT melebihi `max_allowed_packet`: batch kini juga dibatasi ukuran byte (separuh `max_allowed_packet` tujuan).
- Konversi MyISAM → InnoDB pada tabel berpartisi: engine tiap partisi ikut dikonversi.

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
