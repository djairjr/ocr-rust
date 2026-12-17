#!/usr/bin/env bash
# Fetch the prebuilt PDFium shared library (bblanchon/pdfium-binaries) into third_party/pdfium/.
# Pinned version and checksum: a different file is an error, not a surprise.
set -euo pipefail

VERSION="chromium/8206"                      # PDFium 161.0.8206.0
ASSET="pdfium-linux-x64.tgz"
SHA256="d9a0530e58ba813240eb699ad47c1c699e4dd6f967941b4a76ca1e9e61f38d89"

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
dest="$root/third_party/pdfium"
mkdir -p "$dest"
cd "$dest"

curl -fsSL -o "$ASSET" "https://github.com/bblanchon/pdfium-binaries/releases/download/${VERSION}/${ASSET}"
echo "${SHA256}  ${ASSET}" | sha256sum -c -
tar xzf "$ASSET"
echo "libpdfium: $dest/lib/libpdfium.so"
