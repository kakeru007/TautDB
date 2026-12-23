#!/usr/bin/env bash
# Build universal .app/.dmg (Apple Silicon + Intel) yang ditandatangani sertifikat code signing lokal
# (self-signed), lalu opsional mengganti file di draf GitHub Release yang dibuat workflow Release.
#
# Kenapa: build ad-hoc (signingIdentity "-") punya identitas yang berubah tiap build, sehingga macOS
# menanyakan izin Keychain lagi setiap versi baru. Dengan sertifikat tetap, izin "Always Allow"
# berlaku untuk semua versi berikutnya yang ditandatangani sertifikat yang sama.
#
# Private key TIDAK pernah keluar dari Mac ini (tidak diunggah ke CI). Lihat CONTRIBUTING.md → Rilis.
#
# Pemakaian:
#   scripts/build-signed.sh                 # build + verifikasi tanda tangan
#   scripts/build-signed.sh --upload v1.2.0 # + ganti .dmg & .app.tar.gz di draf release v1.2.0
# Nama sertifikat bisa diganti: ADS_SIGN_IDENTITY="Nama Lain" scripts/build-signed.sh
set -euo pipefail

IDENTITY="${TAUTDB_SIGN_IDENTITY:-${ADS_SIGN_IDENTITY:-TautDB}}"
UPLOAD_TAG=""
case "${1:-}" in
  "") ;;
  --upload) UPLOAD_TAG="${2:?Tag release wajib, mis. --upload v1.2.0}" ;;
  *) echo "Argumen tidak dikenal: $1" >&2; exit 2 ;;
esac

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
TAURI="$ROOT/src-tauri"
TARGET="universal-apple-darwin"
die() { echo "✗ $*" >&2; exit 1; }

[ "$(uname)" = "Darwin" ] || die "Script ini hanya untuk macOS."
command -v cargo >/dev/null || die "cargo tidak ditemukan."
command -v rustup >/dev/null || die "rustup tidak ditemukan."
for ARCH_TARGET in aarch64-apple-darwin x86_64-apple-darwin; do
  rustup target list --installed | grep -qx "$ARCH_TARGET" \
    || die "Target Rust $ARCH_TARGET belum terpasang. Jalankan: rustup target add aarch64-apple-darwin x86_64-apple-darwin"
done

# 1. Sertifikat code signing ada di Keychain.
if ! security find-identity -p codesigning | grep -Fq "\"$IDENTITY\""; then
  die "Sertifikat code signing \"$IDENTITY\" tidak ditemukan di Keychain.
  Buat sekali lewat Keychain Access → Certificate Assistant → Create a Certificate…
  (Name: $IDENTITY · Identity Type: Self Signed Root · Certificate Type: Code Signing).
  Langkah lengkap: CONTRIBUTING.md → Rilis → Tanda tangan lokal."
fi

# 2. Versi Cargo.toml == tauri.conf.json (== tag bila upload).
VER_CONF=$(python3 -c "import json,sys;print(json.load(open(sys.argv[1]))['version'])" "$TAURI/tauri.conf.json")
VER_CARGO=$(grep -m1 '^version' "$TAURI/Cargo.toml" | cut -d'"' -f2)
[ "$VER_CONF" = "$VER_CARGO" ] || die "Versi beda: tauri.conf.json=$VER_CONF, Cargo.toml=$VER_CARGO"
VER="$VER_CONF"
if [ -n "$UPLOAD_TAG" ]; then
  [ "$UPLOAD_TAG" = "v$VER" ] || die "Tag $UPLOAD_TAG tidak sama dengan versi aplikasi v$VER."
  command -v gh >/dev/null || die "gh (GitHub CLI) dibutuhkan untuk --upload."
  DRAFT=$(gh release view "$UPLOAD_TAG" --json isDraft --jq .isDraft 2>/dev/null) || die "Release $UPLOAD_TAG belum ada — push tag dan tunggu workflow Release selesai."
  [ "$DRAFT" = "true" ] || die "Release $UPLOAD_TAG sudah dipublikasikan; file hanya diganti saat masih draf."
fi

# 3. Build universal dengan identitas tetap (menimpa signingIdentity "-" di tauri.conf.json).
echo "→ Build universal v${VER}, ditandatangani \"$IDENTITY\"…"
# Artefak updater dibuat & ditandatangani sendiri di langkah 5; tanpa opsi ini `tauri build` ikut meminta kunci updater.
# Rust menyimpan lokasi source pustaka (di bawah $HOME) untuk pesan panic: samarkan agar username Mac tidak ikut dirilis.
BUNDLE="$TAURI/target/$TARGET/release/bundle"
build() {
  (cd "$TAURI" && APPLE_SIGNING_IDENTITY="$IDENTITY" RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$HOME=/build" \
    cargo tauri build --target "$TARGET" --config '{"bundle":{"createUpdaterArtifacts":false}}')
}
# Lepas dan hapus image sementara pembuat DMG (rw.*.dmg) di folder build ini. Gagal bila tidak ada sisa image.
bersihkan_image() {
  local img dev ada=1
  for img in "$BUNDLE"/macos/rw.*.dmg; do
    [ -e "$img" ] || continue
    ada=0
    dev=$(hdiutil info | awk -v p="$img" '$1 == "image-path" { cocok = index($0, p) } cocok && /^\/dev\/disk/ { print $1; exit }')
    [ -z "$dev" ] || hdiutil detach "$dev" -force >/dev/null || die "Image sementara $dev tidak bisa dilepas. Lepas lewat Disk Utility, lalu jalankan ulang."
    rm -f "$img"
  done
  return "$ada"
}
bersihkan_image || true
# macOS kadang menahan image sementara ("Resource busy") sehingga pembuatan DMG gagal. Hanya kasus itu yang dicoba ulang.
COBA=1
until build; do
  bersihkan_image || die "Build gagal."
  [ "$COBA" -lt 3 ] || die "Pembuatan DMG gagal $COBA kali."
  COBA=$((COBA + 1))
  echo "! Image DMG masih dipakai macOS; mencoba lagi ($COBA/3)…" >&2
  sleep 5
done

APP="$BUNDLE/macos/TautDB.app"
DMG=$(find "$BUNDLE/dmg" -maxdepth 1 -name "*_${VER}_*.dmg" 2>/dev/null | head -1)
[ -d "$APP" ] || die "Bundle .app tidak ditemukan: $APP"
[ -n "$DMG" ] || die "File .dmg versi $VER tidak ditemukan."
ARCHS=$(lipo -archs "$APP/Contents/MacOS/tautdb" 2>/dev/null || true)
echo "$ARCHS" | grep -qw x86_64 && echo "$ARCHS" | grep -qw arm64 \
  || die "Binary bukan universal (butuh x86_64 + arm64): ${ARCHS:-tidak terbaca}"
echo "✓ Binary universal: $ARCHS"

# 4. Verifikasi: tanda tangan valid & requirement berbasis sertifikat (bukan cdhash ad-hoc).
codesign --verify --strict --deep "$APP" || die "Verifikasi codesign gagal."
REQ=$(codesign -d -r- "$APP" 2>&1)
echo "$REQ" | grep -q 'identifier "dev.tautdb.studio"' || die "Identifier tanda tangan bukan dev.tautdb.studio:
$REQ"
echo "$REQ" | grep -q 'certificate' || die "Tanda tangan masih ad-hoc (requirement tanpa sertifikat):
$REQ"
if grep -raqF "$HOME/" "$APP"; then die "Aplikasi masih memuat lokasi $HOME. Build ini tidak diunggah."; fi
echo "✓ Tanda tangan valid: $(echo "$REQ" | grep 'designated' | sed 's/^# *//')"

# 5. Artefak dengan nama yang sama seperti aset workflow Release (spasi → titik).
OUT="$TAURI/target/$TARGET/release/signed"
rm -rf "$OUT" && mkdir -p "$OUT"
BASE=$(basename "$DMG" .dmg | tr ' ' '.')
cp "$DMG" "$OUT/$BASE.dmg"
# Tanpa metadata macOS (file "._*"): updater membaca entri "._TautDB.app" sebagai file biasa dan gagal memasang.
# Nama pemilik dikosongkan agar username Mac tidak ikut dirilis.
tar --no-mac-metadata --no-xattrs --uid 0 --gid 0 --uname '' --gname '' \
  -czf "$OUT/$BASE.app.tar.gz" -C "$(dirname "$APP")" "$(basename "$APP")"
# Dibaca dengan Python karena tar bawaan macOS menyembunyikan entri "._*".
python3 - "$OUT/$BASE.app.tar.gz" "$(basename "$APP")" <<'PY' || die "Isi $BASE.app.tar.gz tidak aman untuk updater."
import sys, tarfile
path, app = sys.argv[1:3]
members = tarfile.open(path).getmembers()
bad = [m.name for m in members if m.name.split("/")[0] != app or "/._" in m.name or m.uname]
if not members or bad:
    sys.exit(f"Entri bermasalah: {bad[:5]}")
PY
(cd "$OUT" && shasum -a 256 "$BASE.dmg" "$BASE.app.tar.gz")

# Updater: tanda tangani ulang .app.tar.gz (kunci updater, beda dengan sertifikat code signing).
# Butuh TAURI_SIGNING_PRIVATE_KEY_PATH (default ~/.tauri/tautdb.key) dan, bila berpassword, TAURI_SIGNING_PRIVATE_KEY_PASSWORD.
UPD_KEY="${TAURI_SIGNING_PRIVATE_KEY_PATH:-$HOME/.tauri/tautdb.key}"
if [ -f "$UPD_KEY" ]; then
  (cd "$TAURI" && env -u TAURI_SIGNING_PRIVATE_KEY TAURI_SIGNING_PRIVATE_KEY_PATH="$UPD_KEY" cargo tauri signer sign "$OUT/$BASE.app.tar.gz") >/dev/null || die "Gagal menandatangani $BASE.app.tar.gz untuk updater."
  [ -f "$OUT/$BASE.app.tar.gz.sig" ] || die "File .sig updater tidak terbentuk."
  echo "✓ Updater: $BASE.app.tar.gz.sig dibuat"
else
  echo "! Kunci updater $UPD_KEY tidak ada — .app.tar.gz tidak ditandatangani untuk auto-update." >&2
  [ -z "$UPLOAD_TAG" ] || die "Upload dibatalkan: tanpa .sig, pengguna macOS tidak bisa auto-update."
fi

if [ -n "$UPLOAD_TAG" ]; then
  WORK="$(mktemp -d)"; trap 'rm -rf "$WORK"' EXIT
  # latest.json baru lengkap setelah job macOS dan Windows di workflow Release selesai. Periksa sebelum mengganti apa pun.
  gh release download "$UPLOAD_TAG" -p latest.json -D "$WORK" || die "latest.json belum ada di draf $UPLOAD_TAG — tunggu workflow Release selesai. Draf tidak diubah."
  for os in darwin windows; do
    grep -q "\"$os-" "$WORK/latest.json" || die "latest.json belum punya entri $os — tunggu workflow Release selesai. Draf tidak diubah."
  done

  echo "→ Mengganti aset di draf release ${UPLOAD_TAG}…"
  gh release upload "$UPLOAD_TAG" "$OUT/$BASE.dmg" "$OUT/$BASE.app.tar.gz" "$OUT/$BASE.app.tar.gz.sig" --clobber \
    || die "Unggahan terputus, isi draf $UPLOAD_TAG bisa tercampur. JANGAN Publish; jalankan ulang script ini."
  # latest.json menunjuk aset lewat ID, dan --clobber membuat aset baru dengan ID baru. Signature DAN url entri
  # macOS harus diganti; kalau tidak, auto-update di Mac mengunduh alamat yang sudah tidak ada.
  asset_url() { gh release view "$UPLOAD_TAG" --json assets --jq ".assets[] | select(.name == \"$BASE.app.tar.gz\") | .apiUrl"; }
  URL=$(asset_url)
  [ -n "$URL" ] || die "Aset $BASE.app.tar.gz tidak ditemukan di draf setelah diunggah. JANGAN Publish; jalankan ulang script ini."
  python3 - "$WORK/latest.json" "$OUT/$BASE.app.tar.gz.sig" "$URL" <<'PY'
import json, sys
path, sigpath, url = sys.argv[1:4]
d = json.load(open(path))
sig = open(sigpath).read().strip()
mac = [v for k, v in d.get("platforms", {}).items() if k.startswith("darwin")]
if not mac:
    sys.exit("latest.json tidak punya entri darwin-*. JANGAN Publish draf ini.")
for v in mac:
    v["signature"], v["url"] = sig, url
json.dump(d, open(path, "w"), indent=2)
PY
  gh release upload "$UPLOAD_TAG" "$WORK/latest.json" --clobber \
    || die "Unggahan terputus, isi draf $UPLOAD_TAG bisa tercampur. JANGAN Publish; jalankan ulang script ini."

  # Periksa keadaan akhir di GitHub, bukan file lokal.
  mkdir "$WORK/cek"
  gh release download "$UPLOAD_TAG" -p latest.json -p "$BASE.app.tar.gz" -D "$WORK/cek"
  cmp -s "$WORK/cek/latest.json" "$WORK/latest.json" && cmp -s "$WORK/cek/$BASE.app.tar.gz" "$OUT/$BASE.app.tar.gz" && [ "$(asset_url)" = "$URL" ] \
    || die "Isi draf $UPLOAD_TAG tidak sama dengan hasil build ini. JANGAN Publish; jalankan ulang script ini."
  echo "✓ latest.json (entri macOS) menunjuk build bertanda tangan yang baru"
  echo "✓ Selesai. Periksa draf di GitHub, lalu klik Publish."
else
  echo "✓ Hasil: $OUT"
fi
