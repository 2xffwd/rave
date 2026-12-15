#!/bin/sh
# How the PDF test files here were made (qpdf, run once; only their output is
# in the repository). Generated content only: plain shapes and a line of text.
#
#   page.pdf    one A4 page (595x842 pt): the top half black, a red square at
#               the bottom right, "Sample page" in Helvetica, the rest left
#               unpainted (white in a thumbnail)
#   locked.pdf  page.pdf with a user password (AES-256): cannot be opened
set -eu
cd "$(dirname "$0")"
t=$(mktemp -d)
cat > "$t/raw.pdf" <<'PDF'
%PDF-1.4
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Contents 4 0 R
  /Resources << /Font << /F1 5 0 R >> >> >> endobj
4 0 obj << >> stream
0 0 0 rg 0 421 595 421 re f
1 0 0 rg 395 40 160 160 re f
0 0 0 rg BT /F1 36 Tf 60 300 Td (Sample page) Tj ET
endstream endobj
5 0 obj << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> endobj
trailer << /Size 6 /Root 1 0 R >>
%%EOF
PDF
# qpdf writes the cross-reference table and stream lengths (exit 3: it warns
# that they were missing).
qpdf --deterministic-id "$t/raw.pdf" page.pdf || [ $? -eq 3 ]
qpdf --deterministic-id --encrypt --user-password=secret --owner-password=secret --bits=256 -- page.pdf locked.pdf 2>/dev/null \
  || qpdf --encrypt --user-password=secret --owner-password=secret --bits=256 -- page.pdf locked.pdf
rm -r "$t"
