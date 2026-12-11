## Ringkasan
<!-- Apa yang berubah dan kenapa. Tautkan issue: "Closes #123" -->


## Jenis perubahan
- [ ] Perbaikan bug (`fix`)
- [ ] Fitur baru (`feat`)
- [ ] Refactor / perapian tanpa perubahan perilaku (`refactor` / `chore`)
- [ ] Dokumentasi (`docs`)
- [ ] **Breaking change** — perilaku lama berubah (jelaskan migrasinya di bawah)

## Cara menguji
<!-- Langkah yang reviewer bisa ulangi. Sebutkan versi MariaDB yang dipakai. -->
1.
2.

## Tangkapan layar (bila ada perubahan UI)
<!-- Sebelum / sesudah, terang & gelap -->

## Checklist
- [ ] CI hijau (lint, unit & integration test MariaDB 10.1 & 11.4, E2E UI)
- [ ] Test baru/diubah untuk perilaku yang berubah
- [ ] Panduan di aplikasi (`ui/index.html` → Panduan) dan README diperbarui bila perilaku berubah
- [ ] Tidak ada kredensial, IP produksi, atau data pelanggan di kode, test, maupun screenshot
- [ ] Setiap commit memuat `Signed-off-by` (`git commit -s`, lihat DCO di CONTRIBUTING.md)

## Keamanan data (wajib bila menyentuh `transfer`, `clone`, `designer`, `query`, `grid`)
- [ ] Sumber tetap dibaca dalam transaksi `READ ONLY`
- [ ] Sesi tulis tetap `STRICT_ALL_TABLES` + `foreign_key_checks=1`
- [ ] Aksi destruktif tetap butuh konfirmasi eksplisit yang divalidasi di backend
- [ ] Perubahan data tetap atomik (ROLLBACK bila gagal) dan terverifikasi
- [ ] Tidak berlaku — PR ini tidak menyentuh jalur tulis data
