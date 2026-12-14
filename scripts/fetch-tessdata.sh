#!/usr/bin/env bash
# Download Tesseract language data (tessdata_fast 4.1.0) for Rave's built-in
# OCR into DIR, checked against the SHA-256 sums below. The Dockerfile ships
# Rave's 12 interface languages this way (build argument OCR_LANGUAGES); run
# it yourself for a directory of your own, then point OCR_TESSDATA at DIR
# (docs/attachment-search.md):
#
#   scripts/fetch-tessdata.sh /var/lib/rave/tessdata swe eng deu
#
# The languages below are the ones Rave's interface is translated to; for
# any other, download <lang>.traineddata from
# https://github.com/tesseract-ocr/tessdata_fast yourself.
set -euo pipefail

DIR=${1:?usage: scripts/fetch-tessdata.sh DIR LANG...}
shift
# No languages given: Rave's 12 interface languages, as the image ships.
[[ $# -gt 0 ]] || set -- eng swe dan deu spa fin fra ita nor nld por rus
BASE=https://raw.githubusercontent.com/tesseract-ocr/tessdata_fast/4.1.0

sha256_of() {
    case $1 in
        dan) echo acb1fd074487a31d1294fcdfd7d7c673467ffd8aeacb2ccd61ebcbf04eb4e2fa ;;
        deu) echo 19d219bbb6672c869d20a9636c6816a81eb9a71796cb93ebe0cb1530e2cdb22d ;;
        eng) echo 7d4322bd2a7749724879683fc3912cb542f19906c83bcc1a52132556427170b2 ;;
        fin) echo 61a04cd62b507c3d9ae0e1cda399e6715ebf49dea9df47897c8acdcd3bd3e13c ;;
        fra) echo ced037562e8c80c13122dece28dd477d399af80911a28791a66a63ac1e3445ca ;;
        ita) echo b8f89e1e785118dac4d51ae042c029a64edb5c3ee42ef73027a6d412748d8827 ;;
        nld) echo ced0e5e046a84c908a6aa7accbef9a232c4a5d9a8276691b81c6ee64d02963f6 ;;
        nor) echo 0451eb4f8049ae78196806bf878a389a2f40f1386fe038568cf4441226ba6ef2 ;;
        por) echo c4932b937207a9514b7514d518b931a99938c02a28a5a5a553f8599ed58b7deb ;;
        rus) echo e16e5e036cce1d9ec2b00063cf8b54472625b9e14d893a169e2b0dedeb4df225 ;;
        spa) echo 6f2e04d02774a18f01bed44b1111f2cd7f3ba7ac9dc4373cd3f898a40ea6b464 ;;
        swe) echo f7304988d41f833efebcc2d529df54b1903ecebbc3da1faabd19a0fddd4fe586 ;;
        *) return 1 ;;
    esac
}

mkdir -p "$DIR"
for lang in "$@"; do
    sum=$(sha256_of "$lang") || { echo "error: no checksum for '$lang' here; download it from $BASE yourself" >&2; exit 1; }
    tmp="$DIR/.$lang.traineddata.part"
    curl -fsSL --retry 3 -o "$tmp" "$BASE/$lang.traineddata"
    if ! echo "$sum  $tmp" | sha256sum -c --quiet - >/dev/null 2>&1; then
        rm -f "$tmp"
        echo "error: $lang.traineddata does not match its SHA-256 sum" >&2
        exit 1
    fi
    mv "$tmp" "$DIR/$lang.traineddata"
    echo "$lang.traineddata"
done
