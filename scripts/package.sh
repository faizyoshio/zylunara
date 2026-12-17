#!/usr/bin/env bash
# Package a Zylunara Windows release payload from prebuilt .exe files.
#
# This is the Linux/macOS counterpart of scripts/package.ps1. It does NOT
# build by default: it assembles dist/zylunara-<version>-win64/ (four exes +
# LICENSE-MIT + LICENSE-APACHE + README.md + CHANGELOG.md), zips it, and
# writes dist/SHA256SUMS.txt, using exes that already exist in either
#   target/x86_64-pc-windows-msvc/release/   (cross-built, preferred), or
#   target/release/                          (e.g. copied from Windows).
#
# Usage:
#   scripts/package.sh [--build] [version]
#     --build   first run: cargo build --release --target x86_64-pc-windows-msvc --workspace
#               (needs the MSVC target + linker set up; see docs/RELEASING.md)
#     version   defaults to 0.20.0
#
# The payload folder is also what installer/zylunara.nsi consumes (makensis
# itself normally runs on Windows; the zip is the portable artifact).
set -euo pipefail

VERSION="0.20.0"
BUILD=0
for arg in "$@"; do
  case "$arg" in
    --build) BUILD=1 ;;
    -h|--help)
      sed -n '2,20p' "$0" | sed 's/^# \{0,1\}//'
      exit 0
      ;;
    -*) echo "error: unknown option: $arg" >&2; exit 2 ;;
    *) VERSION="$arg" ;;
  esac
done

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
BINARIES=(zylunara.exe zylunara-files.exe zylunara-apps.exe zylunara-updater.exe)
DOCS=(LICENSE-MIT LICENSE-APACHE README.md CHANGELOG.md)
DIST_DIR="$REPO_ROOT/dist"
PAYLOAD_NAME="zylunara-$VERSION-win64"
PAYLOAD_DIR="$DIST_DIR/$PAYLOAD_NAME"
ZIP_PATH="$DIST_DIR/$PAYLOAD_NAME.zip"
SETUP_PATH="$DIST_DIR/zylunara-$VERSION-setup.exe"
SUMS_PATH="$DIST_DIR/SHA256SUMS.txt"

cd "$REPO_ROOT"

if [ "$BUILD" -eq 1 ]; then
  echo "Building release workspace binaries for x86_64-pc-windows-msvc..."
  cargo build --release --target x86_64-pc-windows-msvc --workspace
fi

# Locate the prebuilt exes; fail clearly (and before touching dist/) if absent.
EXE_DIR=""
for candidate in "target/x86_64-pc-windows-msvc/release" "target/release"; do
  if [ -f "$REPO_ROOT/$candidate/zylunara.exe" ]; then
    EXE_DIR="$REPO_ROOT/$candidate"
    break
  fi
done

missing=()
if [ -z "$EXE_DIR" ]; then
  for name in "${BINARIES[@]}"; do
    missing+=("target/x86_64-pc-windows-msvc/release/$name (or target/release/$name)")
  done
else
  for name in "${BINARIES[@]}"; do
    [ -f "$EXE_DIR/$name" ] || missing+=("$EXE_DIR/$name")
  done
fi
for name in "${DOCS[@]}"; do
  [ -f "$REPO_ROOT/$name" ] || missing+=("$name")
done

if [ "${#missing[@]}" -gt 0 ]; then
  {
    echo "error: cannot package Zylunara $VERSION; missing files:"
    for item in "${missing[@]}"; do
      echo "  $item"
    done
    echo
    echo "package.sh assembles prebuilt Windows exes; it does not build them"
    echo "unless you pass --build (MSVC cross target must be set up). Options:"
    echo "  1. On Windows:  .\\scripts\\package.ps1"
    echo "  2. Cross-build: scripts/package.sh --build $VERSION"
    echo "  3. Copy the four release exes into target/release/ and re-run."
  } >&2
  exit 1
fi

echo "Using prebuilt exes from: $EXE_DIR"

# Fresh payload folder (only ever inside dist/).
case "$PAYLOAD_DIR" in
  "$DIST_DIR"/*) ;;
  *) echo "error: refusing to use payload dir outside dist/: $PAYLOAD_DIR" >&2; exit 1 ;;
esac
rm -rf "$PAYLOAD_DIR"
mkdir -p "$PAYLOAD_DIR"

for name in "${BINARIES[@]}"; do
  cp "$EXE_DIR/$name" "$PAYLOAD_DIR/$name"
done
for name in "${DOCS[@]}"; do
  cp "$REPO_ROOT/$name" "$PAYLOAD_DIR/$name"
done
echo "Payload assembled: $PAYLOAD_DIR"

rm -f "$ZIP_PATH"
if command -v zip >/dev/null 2>&1; then
  (cd "$DIST_DIR" && zip -qr "$PAYLOAD_NAME.zip" "$PAYLOAD_NAME")
elif command -v python3 >/dev/null 2>&1; then
  python3 - "$DIST_DIR" "$PAYLOAD_NAME" "$ZIP_PATH" <<'PYEOF'
import os, sys, zipfile
dist, name, out = sys.argv[1], sys.argv[2], sys.argv[3]
with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as z:
    for root, _dirs, files in os.walk(os.path.join(dist, name)):
        for f in sorted(files):
            full = os.path.join(root, f)
            z.write(full, os.path.relpath(full, dist))
PYEOF
else
  echo "error: need either 'zip' or 'python3' to create the zip archive." >&2
  exit 1
fi
echo "Zip created: $ZIP_PATH"

sha256_of() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{print $1}'
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1" | awk '{print $1}'
  elif command -v python3 >/dev/null 2>&1; then
    python3 -c 'import hashlib,sys; print(hashlib.sha256(open(sys.argv[1],"rb").read()).hexdigest())' "$1"
  else
    echo "error: need sha256sum, shasum, or python3 for checksums." >&2
    exit 1
  fi
}

{
  echo "$(sha256_of "$ZIP_PATH")  $PAYLOAD_NAME.zip"
  if [ -f "$SETUP_PATH" ]; then
    echo "$(sha256_of "$SETUP_PATH")  zylunara-$VERSION-setup.exe"
  fi
} > "$SUMS_PATH"
echo "Checksums written: $SUMS_PATH"
sed 's/^/  /' "$SUMS_PATH"

echo
echo "Done. Installer (on Windows): makensis installer\\zylunara.nsi"
echo "Note: binaries are unsigned unless signed before packaging; expect a SmartScreen warning. See docs/RELEASING.md."
