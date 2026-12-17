# Build environment for ocr-rust: Debian trixie, so the binary only needs a glibc and a libstdc++
# that Debian trixie and every newer Debian or Ubuntu has. Tesseract and Leptonica are compiled
# from source by the tesseract-rs build script and linked statically.
FROM rust:1.99-trixie

RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      cmake clang libclang-dev pkg-config git ca-certificates curl \
 && rm -rf /var/lib/apt/lists/*

WORKDIR /work
