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
(cd "$TAURI" && APPLE_SIGNING_IDENTITY="$IDENTITY" cargo tauri build --target "$TARGET")

BUNDLE="$TAURI/target/$TARGET/release/bundle"
APP="$BUNDLE/macos/TautDB.app"
DMG=$(find "$BUNDLE/dmg" -maxdepth 1 -name "*_${VER}_*.dmg" 2>/dev/null | head -1)
[ -d "$APP" ] || die "Bundle .app tidak ditemukan: $APP"
[ -n "$DMG" ] || die "File .dmg versi $VER tidak ditemukan."
ARCHS=$(lipo -archs "$APP/Contents/MacOS/TautDB" 2>/dev/null || true)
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
echo "✓ Tanda tangan valid: $(echo "$REQ" | grep 'designated' | sed 's/^# *//')"

# 5. Artefak dengan nama yang sama seperti aset workflow Release (spasi → titik).
OUT="$TAURI/target/$TARGET/release/signed"
rm -rf "$OUT" && mkdir -p "$OUT"
BASE=$(basename "$DMG" .dmg | tr ' ' '.')
cp "$DMG" "$OUT/$BASE.dmg"
tar -czf "$OUT/$BASE.app.tar.gz" -C "$(dirname "$APP")" "$(basename "$APP")"
(cd "$OUT" && shasum -a 256 "$BASE.dmg" "$BASE.app.tar.gz")

# Updater: tanda tangani ulang .app.tar.gz (kunci updater, beda dengan sertifikat code signing).
# Butuh TAURI_SIGNING_PRIVATE_KEY_PATH (default ~/.tauri/tautdb.key) dan, bila berpassword, TAURI_SIGNING_PRIVATE_KEY_PASSWORD.
UPD_KEY="${TAURI_SIGNING_PRIVATE_KEY_PATH:-$HOME/.tauri/tautdb.key}"
if [ -f "$UPD_KEY" ]; then
  (cd "$TAURI" && TAURI_SIGNING_PRIVATE_KEY_PATH="$UPD_KEY" cargo tauri signer sign "$OUT/$BASE.app.tar.gz") >/dev/null || die "Gagal menandatangani $BASE.app.tar.gz untuk updater."
  [ -f "$OUT/$BASE.app.tar.gz.sig" ] || die "File .sig updater tidak terbentuk."
  echo "✓ Updater: $BASE.app.tar.gz.sig dibuat"
else
  echo "! Kunci updater $UPD_KEY tidak ada — .app.tar.gz tidak ditandatangani untuk auto-update." >&2
  [ -z "$UPLOAD_TAG" ] || die "Upload dibatalkan: tanpa .sig, pengguna macOS tidak bisa auto-update."
fi

if [ -n "$UPLOAD_TAG" ]; then
  echo "→ Mengganti aset di draf release ${UPLOAD_TAG}…"
  gh release upload "$UPLOAD_TAG" "$OUT/$BASE.dmg" "$OUT/$BASE.app.tar.gz" "$OUT/$BASE.app.tar.gz.sig" --clobber
  # Perbarui semua entri macOS (aarch64 & x86_64) di latest.json agar signature cocok dengan
  # .app.tar.gz universal hasil build lokal.
  WORK="$(mktemp -d)"; trap 'rm -rf "$WORK"' EXIT
  if gh release download "$UPLOAD_TAG" -p latest.json -D "$WORK" 2>/dev/null; then
    python3 - "$WORK/latest.json" "$OUT/$BASE.app.tar.gz.sig" <<'PY'
import json, sys
path, sigpath = sys.argv[1], sys.argv[2]
d = json.load(open(path))
sig = open(sigpath).read().strip()
n = 0
for k, v in d.get("platforms", {}).items():
    if k.startswith("darwin"):
        v["signature"] = sig
        n += 1
if n == 0:
    sys.exit("latest.json tidak punya entri darwin-*")
json.dump(d, open(path, "w"), indent=2)
PY
    gh release upload "$UPLOAD_TAG" "$WORK/latest.json" --clobber
    echo "✓ latest.json (entri macOS) diperbarui"
  else
    echo "! latest.json belum ada di draf — periksa job Windows/macOS di workflow Release." >&2
  fi
  echo "✓ Selesai. Periksa draf di GitHub, lalu klik Publish."
else
  echo "✓ Hasil: $OUT"
fi
