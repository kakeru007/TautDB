#!/usr/bin/env bash
# Build .app/.dmg yang ditandatangani sertifikat code signing lokal (self-signed), lalu opsional
# mengganti file di draf GitHub Release yang dibuat workflow Release.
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

IDENTITY="${ADS_SIGN_IDENTITY:-ACIDATAMA DB Studio}"
UPLOAD_TAG=""
case "${1:-}" in
  "") ;;
  --upload) UPLOAD_TAG="${2:?Tag release wajib, mis. --upload v1.2.0}" ;;
  *) echo "Argumen tidak dikenal: $1" >&2; exit 2 ;;
esac

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
TAURI="$ROOT/src-tauri"
die() { echo "✗ $*" >&2; exit 1; }

[ "$(uname)" = "Darwin" ] || die "Script ini hanya untuk macOS."
command -v cargo >/dev/null || die "cargo tidak ditemukan."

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

# 3. Build dengan identitas tetap (menimpa signingIdentity "-" di tauri.conf.json).
echo "→ Build v${VER}, ditandatangani \"$IDENTITY\"…"
(cd "$TAURI" && APPLE_SIGNING_IDENTITY="$IDENTITY" cargo tauri build)

APP="$TAURI/target/release/bundle/macos/ACIDATAMA DB STUDIO.app"
DMG=$(find "$TAURI/target/release/bundle/dmg" -maxdepth 1 -name "*_${VER}_*.dmg" 2>/dev/null | head -1)
[ -d "$APP" ] || die "Bundle .app tidak ditemukan: $APP"
[ -n "$DMG" ] || die "File .dmg versi $VER tidak ditemukan."

# 4. Verifikasi: tanda tangan valid & requirement berbasis sertifikat (bukan cdhash ad-hoc).
codesign --verify --strict --deep "$APP" || die "Verifikasi codesign gagal."
REQ=$(codesign -d -r- "$APP" 2>&1)
echo "$REQ" | grep -q 'identifier "id.acidatama.dbstudio"' || die "Identifier tanda tangan bukan id.acidatama.dbstudio:
$REQ"
echo "$REQ" | grep -q 'certificate' || die "Tanda tangan masih ad-hoc (requirement tanpa sertifikat):
$REQ"
echo "✓ Tanda tangan valid: $(echo "$REQ" | grep 'designated' | sed 's/^# *//')"

# 5. Artefak dengan nama yang sama seperti aset workflow Release (spasi → titik).
OUT="$TAURI/target/release/signed"
rm -rf "$OUT" && mkdir -p "$OUT"
BASE=$(basename "$DMG" .dmg | tr ' ' '.')
cp "$DMG" "$OUT/$BASE.dmg"
tar -czf "$OUT/$BASE.app.tar.gz" -C "$(dirname "$APP")" "$(basename "$APP")"
(cd "$OUT" && shasum -a 256 "$BASE.dmg" "$BASE.app.tar.gz")

if [ -n "$UPLOAD_TAG" ]; then
  echo "→ Mengganti aset di draf release ${UPLOAD_TAG}…"
  gh release upload "$UPLOAD_TAG" "$OUT/$BASE.dmg" "$OUT/$BASE.app.tar.gz" --clobber
  echo "✓ Selesai. Periksa draf di GitHub, lalu klik Publish."
else
  echo "✓ Hasil: $OUT"
fi
