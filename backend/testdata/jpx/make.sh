#!/bin/sh
# How the JPEG 2000 test files here were made (ImageMagick, OpenJPEG's
# opj_compress and img2pdf, run once; only their output is in the
# repository). Generated content only: the OCR test page and plain shapes.
#
#   letter.jp2   testdata/ocr/letter.png as an 8-bit grey JP2, lossy (1:50),
#                for the OCR
#   letter.pdf   letter.jp2 as the one page of a PDF (img2pdf keeps the JP2
#                as it is: a JPXDecode image), for the OCR of scanned PDFs
#   halves.j2k   64x32 raw codestream (no JP2 boxes), colour, lossless: left
#                half black, top right red, bottom right white
#   alpha.jp2    32x32 RGBA, lossless: left half opaque black, right half
#                transparent black (shown on white)
set -eu
cd "$(dirname "$0")"
t=$(mktemp -d)
magick ../ocr/letter.png -colorspace Gray -depth 8 "$t/letter.pgm"
opj_compress -i "$t/letter.pgm" -o letter.jp2 -r 50 >/dev/null
img2pdf --producer= --creationdate=2026-01-01 --moddate=2026-01-01 -o letter.pdf letter.jp2
magick -size 64x32 xc:white -fill black -draw "rectangle 0,0 31,31" -fill red -draw "rectangle 32,0 63,15" -depth 8 "$t/halves.ppm"
opj_compress -i "$t/halves.ppm" -o halves.j2k >/dev/null
magick -size 32x32 xc:none -fill black -draw "rectangle 0,0 15,31" -depth 8 "PNG32:$t/alpha.png"
opj_compress -i "$t/alpha.png" -o alpha.jp2 >/dev/null
rm -r "$t"
