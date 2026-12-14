#!/usr/bin/env bash
# Build Leptonica and Tesseract as static libraries for Rave's built-in OCR
# (cargo feature `ocr`, backend/src/ocr/). The Dockerfile runs this in its
# builder stage; run it yourself to build Rave with OCR outside Docker:
#
#   scripts/build-tesseract.sh /opt/rave-ocr
#   cd backend && PKG_CONFIG_PATH=/opt/rave-ocr/lib/pkgconfig cargo build --features ocr
#
# Only what Rave uses is built: Rave decodes images itself (in Rust), so
# Leptonica has no image libraries (PNG, JPEG, TIFF, ...); Tesseract has no
# OpenMP (one thread per worker), no curl, libarchive, TIFF, training tools,
# ScrollView or legacy engine (tessdata_fast holds LSTM models only), and no
# -march=native (the binaries run on any CPU of the architecture; Tesseract
# picks AVX2/FMA/NEON code at run time).
#
# Needs cmake, ninja, a C/C++ compiler and curl. Sources are checked against
# the SHA-256 sums below.
set -euo pipefail

PREFIX=${1:?usage: scripts/build-tesseract.sh PREFIX}
LEPTONICA_VERSION=1.87.0
LEPTONICA_SHA256=c73363397f96eb1295602bf44d708a994ad42046c791bf03ea0505d829bdb6a7
TESSERACT_VERSION=5.5.5
TESSERACT_SHA256=b02cf6f37cfc95be5bf7e4b2d39e51997b1ac41f7beb4e2bd16777bb67561c79

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

fetch() { # url sha256 file
    curl -fsSL --retry 3 -o "$work/$3" "$1"
    echo "$2  $work/$3" | sha256sum -c --quiet -
}
fetch "https://github.com/DanBloomberg/leptonica/releases/download/$LEPTONICA_VERSION/leptonica-$LEPTONICA_VERSION.tar.gz" \
    "$LEPTONICA_SHA256" leptonica.tar.gz
fetch "https://github.com/tesseract-ocr/tesseract/archive/refs/tags/$TESSERACT_VERSION.tar.gz" \
    "$TESSERACT_SHA256" tesseract.tar.gz
tar -xzf "$work/leptonica.tar.gz" -C "$work"
tar -xzf "$work/tesseract.tar.gz" -C "$work"

# arm64: GCC 12 (Debian 12, Rave's build image) cannot inline the SDOT
# intrinsics into the function Tesseract marks target("+dotprod") ("inlining
# failed ... target specific option mismatch"). Without that path Tesseract
# uses plain NEON, which every ARMv8 CPU has (clang before 17 does the same).
simd=$work/tesseract-$TESSERACT_VERSION/src/arch/intsimdmatrixneon.cpp
sed -i 's/^#  elif defined(__aarch64__) && defined(__GNUC__)$/& \&\& 0/' "$simd"
grep -q 'defined(__GNUC__) && 0$' "$simd" || { echo "error: the arm64 SDOT patch no longer applies" >&2; exit 1; }

common=(-G Ninja -DCMAKE_BUILD_TYPE=Release -DBUILD_SHARED_LIBS=OFF -DCMAKE_INSTALL_PREFIX="$PREFIX"
    -DCMAKE_PREFIX_PATH="$PREFIX" -DCMAKE_POSITION_INDEPENDENT_CODE=ON -DSW_BUILD=OFF)

cmake -S "$work/leptonica-$LEPTONICA_VERSION" -B "$work/lb" "${common[@]}" \
    -DBUILD_PROG=OFF -DENABLE_ZLIB=OFF -DENABLE_PNG=OFF -DENABLE_GIF=OFF -DENABLE_JPEG=OFF \
    -DENABLE_TIFF=OFF -DENABLE_WEBP=OFF -DENABLE_OPENJPEG=OFF
cmake --build "$work/lb"
cmake --install "$work/lb"

cmake -S "$work/tesseract-$TESSERACT_VERSION" -B "$work/tb" "${common[@]}" \
    -DBUILD_TRAINING_TOOLS=OFF -DBUILD_TESTS=OFF -DDISABLE_CURL=ON -DDISABLE_ARCHIVE=ON -DDISABLE_TIFF=ON \
    -DOPENMP_BUILD=OFF -DGRAPHICS_DISABLED=ON -DDISABLED_LEGACY_ENGINE=ON -DENABLE_NATIVE=OFF -DENABLE_LTO=OFF \
    -DENABLE_CCACHE=OFF -DINSTALL_CONFIGS=OFF
cmake --build "$work/tb"
cmake --install "$work/tb"

echo "Leptonica $LEPTONICA_VERSION and Tesseract $TESSERACT_VERSION installed in $PREFIX"
