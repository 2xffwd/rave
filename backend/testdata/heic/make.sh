#!/bin/sh
# How the HEIC test files here were made (ImageMagick and libheif's heif-enc
# with x265, run once; only their output is in the repository). Generated
# content only: the OCR test page and plain shapes.
#
#   letter.heic   testdata/ocr/letter.png as colour 4:2:0 in 512 px grid tiles
#                 (as an iPhone stores its photos), for the OCR
#   rotated.heic  64x32: left half black, top right red, bottom right white;
#                 stored with a crop (clap) and a 90 degree turn (irot), shown 32x64
#   tenbit.heic   48x32 red-to-blue gradient, 10 bits (zune-heic leaves it to heic-rs)
set -eu
cd "$(dirname "$0")"
t=$(mktemp -d)
magick ../ocr/letter.png -type TrueColor "PNG24:$t/letter.png"
heif-enc -q 60 --cut-tiles 512 -o letter.heic "$t/letter.png"
magick -size 64x32 xc:white -fill black -draw "rectangle 0,0 31,31" -fill red -draw "rectangle 32,0 63,15" "$t/halves.png"
heif-enc -q 90 --rotate-cw 90 -o rotated.heic "$t/halves.png"
magick -size 48x32 gradient:red-blue -depth 16 "$t/deep16.png"
heif-enc -b 10 -q 90 -o tenbit.heic "$t/deep16.png"
rm -r "$t"
