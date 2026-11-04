# Kebijakan Keamanan

ACIDATAMA DB STUDIO terhubung ke database produksi dan menyimpan kredensial, jadi laporan keamanan diperlakukan sebagai prioritas.

## Melaporkan celah

**Jangan buka issue publik.** Laporkan secara privat lewat
[GitHub → Security → Report a vulnerability](https://github.com/adhisuranto/acidatama-db-studio/security/advisories/new).

Sertakan: versi aplikasi, langkah untuk mengulang, dampak (mis. data bisa berubah tanpa konfirmasi, kredensial terbaca), dan usulan perbaikan bila ada. Jangan sertakan data produksi asli.

Target respons: konfirmasi diterima dalam 3 hari kerja, penilaian awal dalam 7 hari kerja.

## Cakupan

Termasuk: aplikasi desktop (`acidatama-db-studio/`) dan workflow GitHub Actions.

Contoh yang dianggap celah:
- Data berubah/terhapus tanpa konfirmasi atau di luar transaksi yang dijanjikan
- Kunci aplikasi bisa dilewati, atau perintah database tetap jalan saat terkunci
- Password terbaca dari file, log, laporan, atau memori yang dibagikan
- SQL injection lewat input designer, pemetaan transfer, atau edit grid
- Verifikasi sertifikat TLS bisa dilewati pada mode "verifikasi penuh"

## Praktik keamanan yang sudah diterapkan

- Password database & password aplikasi di macOS Keychain (password aplikasi sebagai hash PBKDF2).
- Kunci aplikasi dengan Touch ID / password Mac (LocalAuthentication), ditegakkan di backend.
- TLS dengan verifikasi sertifikat (CA internal didukung).
- Sesi tulis strict mode, transaksi, konfirmasi aksi destruktif yang dicek backend.
- File lokal ditulis dengan izin `0600`.
- DMG rilis ditandatangani sertifikat code signing yang private key-nya hanya ada di Mac maintainer (tidak di CI), sehingga izin Keychain "Always Allow" hanya berlaku untuk build dari maintainer.
