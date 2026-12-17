#!/usr/bin/env bash
# Build a .deb for ocr-rust from the release binary built in the container.
#
# Language data is intentionally NOT bundled: the Debian packages tesseract-ocr-<lang> carry it, and
# the package recommends the common ones.
#
# Usage: bash scripts/build-release.sh && bash scripts/fetch-pdfium.sh && bash packaging/build-deb.sh
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

VERSION=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
BIN=target-docker/release/ocr-rust
PDFIUM=third_party/pdfium/lib/libpdfium.so
[ -x "$BIN" ] || { echo "error: $BIN missing -- run: bash scripts/build-release.sh" >&2; exit 1; }
[ -f "$PDFIUM" ] || { echo "error: $PDFIUM missing -- run: bash scripts/fetch-pdfium.sh" >&2; exit 1; }

# Read from the binary, never typed by hand: a package labelled amd64 holding an arm64 binary is
# worse than no package at all.
case "$(LC_ALL=C readelf -h "$BIN" | awk -F: '/Machine/{gsub(/^ +/,"",$2); print $2}')" in
    "Advanced Micro Devices X86-64") ARCH=amd64 ;;
    "AArch64") ARCH=arm64 ;;
    *) echo "error: unknown machine in $BIN" >&2; exit 1 ;;
esac
PKG="ocr-rust_${VERSION}_${ARCH}"

# The README must cite the package being built, and no other version (Cargo.toml is the truth).
grep -q "ocr-rust_${VERSION}_" README.md || { echo "error: README.md does not cite ${PKG}.deb" >&2; exit 1; }
stale=$(grep -HoE "ocr-rust_[0-9]+\.[0-9]+\.[0-9]+" README.md | grep -v "$VERSION" || true)
[ -z "$stale" ] || { echo "error: README cites another version:" >&2; echo "$stale" >&2; exit 1; }

STAGE=$(mktemp -d "${TMPDIR:-/tmp}/ocr-rust-deb.XXXXXX")
trap 'rm -rf "$STAGE"' EXIT

install -Dm755 "$BIN" "$STAGE/usr/bin/ocr-rust"
install -Dm644 "$PDFIUM" "$STAGE/usr/lib/ocr-rust/libpdfium.so"
# A user unit: the service reads the user's PDFs and writes the user's data directory.
install -Dm644 packaging/ocr-rust.service "$STAGE/usr/lib/systemd/user/ocr-rust.service"
install -Dm644 README.md "$STAGE/usr/share/doc/ocr-rust/README.md"
install -Dm644 LICENSE "$STAGE/usr/share/doc/ocr-rust/LICENSE"
install -Dm644 packaging/copyright "$STAGE/usr/share/doc/ocr-rust/copyright"
install -Dm644 packaging/config.example.json "$STAGE/usr/share/doc/ocr-rust/config.example.json"
install -Dm644 docs/design.md "$STAGE/usr/share/doc/ocr-rust/design.md"
for f in third_party/pdfium/licenses/*; do
    install -Dm644 "$f" "$STAGE/usr/share/doc/ocr-rust/pdfium-licenses/$(basename "$f")"
done

mkdir -p "$STAGE/DEBIAN"
SIZE=$(du -sk "$STAGE/usr" | cut -f1)
cat > "$STAGE/DEBIAN/control" <<EOT
Package: ocr-rust
Version: ${VERSION}
Section: utils
Priority: optional
Architecture: ${ARCH}
Installed-Size: ${SIZE}
Depends: libc6, libstdc++6, libgcc-s1
Recommends: tesseract-ocr-eng, tesseract-ocr-por, tesseract-ocr-script-latn
Maintainer: Djair Guilherme da Silva Junior <djair.jr@gmail.com>
Description: PDF to text for agents: the text layer first, Tesseract OCR where needed
 Reads a PDF page by page: pages with a good text layer are extracted, scanned
 pages are read with Tesseract. Writes txt, md or json with page numbers, and
 serves the same work over MCP (submit, status, result, cancel).
 .
 Tesseract and Leptonica are linked statically; PDFium is installed in
 /usr/lib/ocr-rust. Language data comes from the tesseract-ocr-<lang> packages.
EOT

dpkg-deb --root-owner-group --build "$STAGE" "$PKG.deb"
sha256sum "$PKG.deb" > "$PKG.deb.sha256"
echo "== built =="
ls -la "$PKG.deb"
dpkg-deb --info "$PKG.deb"
echo "== contents =="
dpkg-deb --contents "$PKG.deb" | awk '{print $1, $3, $6}'
