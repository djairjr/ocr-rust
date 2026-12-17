#!/usr/bin/env bash
# Build the release binary inside a Debian trixie container (never on the host toolchain), into
# target-docker/ so it cannot be mixed up with the host's target/.
#
# Usage: bash scripts/build-release.sh
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

IMAGE=ocr-rust-build:trixie
docker build -q -t "$IMAGE" -f packaging/Dockerfile packaging >/dev/null

# As the host user, so nothing in the tree ends up owned by root. The cargo registry lives in the
# tree (git-ignored) so a second build does not download everything again.
docker run --rm \
    -u "$(id -u):$(id -g)" \
    -e HOME=/tmp \
    -e CARGO_HOME=/work/.cargo-docker \
    -e CARGO_TARGET_DIR=/work/target-docker \
    -v "$PWD:/work" \
    "$IMAGE" \
    cargo build --release --locked

BIN=target-docker/release/ocr-rust
echo "== built =="
ls -la "$BIN"
echo "== dynamic dependencies (Tesseract and Leptonica must not appear) =="
ldd "$BIN" | awk '{print $1}'
