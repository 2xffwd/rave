# Searching inside attachments

Rave's own search index (Tantivy) can hold the text of attachments: PDFs, Word/Excel/PowerPoint
(old and new formats), OpenDocument, RTF, plain text, CSV, HTML and attached e-mails. The text is
extracted by an [Apache Tika](https://tika.apache.org/) server that Rave calls itself. Scanned
PDFs and images (photographed receipts, faxes, office scanners) are read by Rave's
[built-in OCR](#built-in-ocr), with or without Tika. With both, Rave's index covers the whole
mailbox, and the mail server no longer needs its own full-text index (Dovecot FTS) for Rave.

Without `TIKA_URL`, attachment **names** are still indexed, and with the built-in OCR the text of
images and scanned PDF pages; the contents of other attachments are not, and search keeps asking
the mail server (Dovecot FTS) for what Rave's index lacks.

## Running Tika

Tika is a separate HTTP service; Rave sends it one attachment at a time. The official image is
enough (scanned pages are read by the [built-in OCR](#built-in-ocr)):

```bash
docker run -d --name tika --restart unless-stopped -p 127.0.0.1:9998:9998 apache/tika
```

or next to Rave in `docker-compose.yml`:

```yaml
services:
  tika:
    image: apache/tika
    restart: unless-stopped
    # No ports: only Rave talks to it, over the compose network.
  rave:
    environment:
      TIKA_URL: http://tika:9998
```

Keep Tika off the internet: it parses untrusted files and has no authentication. Check it with
`curl http://localhost:9998/version`.

## Settings

| Variable | Default | Description |
|---|---|---|
| `TIKA_URL` | none | Tika server, e.g. `http://tika:9998`. Unset: attachment contents are not indexed. |
| `TIKA_MAX_BYTES` | `20971520` (20 MB) | Largest attachment (decoded) sent to Tika; bigger ones are skipped. |
| `TIKA_TIMEOUT_SECS` | `30` | How long Tika may take for one attachment. |
| `TIKA_CONTENT_TYPES` | see below | Comma-separated content types sent to Tika; `type/prefix*` matches a prefix. |
| `TIKA_OCR` | `false` | Tika has OCR: scanned pages are read and images are sent (see [OCR in Tika](#ocr-in-tika)). Only used when the [built-in OCR](#built-in-ocr) is off. Makes `TIKA_TIMEOUT_SECS` default to 60. |
| `TIKA_MIN_IMAGE_BYTES` | `30720` (30 KB) | Smaller images are never sent (logos, signatures). |
| `TIKA_GENERATION` | `0` | Raise to read again every attachment that gave no text. |
| `SERVER_SEARCH` | `auto` | When search also asks the IMAP server (Dovecot FTS): `auto` until Rave's index covers the mailbox, `always`, or `off`. |

The default types are `application/pdf`, `application/msword`, `application/vnd.ms-excel`,
`application/vnd.ms-powerpoint` (and `application/vnd.ms-word*`, `-excel*`, `-powerpoint*`),
`application/vnd.openxmlformats-officedocument.*`, `application/vnd.oasis.opendocument.*`,
`application/rtf`, `text/rtf`, `text/plain`, `text/csv`, `text/html` and `message/rfc822`.
Attachments sent as `application/octet-stream` are judged by their file name (`.pdf`, `.docx`,
`.xlsx`, `.odt`, `.eml`, ...). Archives, audio and video are never sent; images go to the
built-in OCR, or to Tika only with `TIKA_OCR` (or when listed in `TIKA_CONTENT_TYPES`) and the
built-in OCR off, and never below `TIKA_MIN_IMAGE_BYTES`.

The settings of the built-in OCR are [below](#settings-1).

Rave reads attachments when it fetches message bodies for the index, which needs **Settings →
Search → Search indexing: Full text** (the deep indexer). It is on for new users; users who had
Rave before December 2026 and never turned it on still have it off.

## How it works

- **New mail.** The deep indexer fetches a message, caches its body, and sends the attachments on
  the allow-list to Tika. Their text goes into the search index (fields `attachment_text` and
  `attachment_names`), at most 1 MB of text per message. The text is not stored in the SQLite
  cache.
- **Mail indexed before.** A background backfill goes through messages whose body is already
  cached and that have attachments, newest first, about 20 seconds per sync cycle, and only once
  the deep indexer has no bodies left (so new mail always comes first). It fetches only the
  attachment parts Tika reads (`BODY.PEEK[2]`, ...), not the whole message. Its progress is kept
  per message in the database (V068), so it carries on after a restart.
- **Failures.** A file Tika cannot read (encrypted, corrupt: HTTP 422/415) is skipped for good.
  A timeout or a Tika error (500) is tried again after 15 minutes, 1 hour and 4 hours, then given
  up. When Tika is unreachable (connection refused, 503), attachment reading pauses for everyone
  (1 minute, doubling up to 30 minutes) while bodies are still indexed; nothing is counted
  against the messages, and the backfill picks them up when Tika is back.
- **Upgrading.** The index gets new fields, which Tantivy cannot add to an existing index: on
  the first start, each user's index is recreated and refilled from the cache in the background
  (Settings → Server → Status shows *Rebuilding*), then the attachment backfill reads every
  attachment again. Until the rebuild is done search may miss mail; until the backfill is done,
  attachment text is partly missing and `SERVER_SEARCH=auto` keeps asking the mail server.
- **Rebuild search index** (Settings → Server → Status) clears the index, refills it from the
  cache (attachment names included) and starts the attachment backfill over.

## Built-in OCR

A PDF from a scanner, a fax or a photographed receipt has no text layer. Rave reads them itself:
[Tesseract](https://github.com/tesseract-ocr/tesseract) 5 is built into the server (the published
image, the release tarballs and so the LXC install; a plain `cargo build` has it only with
`--features ocr`, see [development](development.md)). No Tika and no extra service is needed.

**What it reads.**

- Images: JPEG, PNG, WebP and TIFF, every page of a multi-page TIFF, including the black and
  white CCITT Group 3 and Group 4 (fax) compression office scanners and fax servers use. JPEG,
  PNG and WebP below `OCR_MIN_IMAGE_BYTES` (30 KB) are skipped as logos and signatures; TIFFs are
  always read. GIF and BMP are not read.
- HEIC/HEIF photos (what iPhones take, often sent as "Sent from my iPhone" attachments), 8 and
  10 bits, in the published image and the release tarballs (cargo feature `heic`, see
  [HEIC photos](#heic-photos)). Skipped below `OCR_MIN_IMAGE_BYTES`, as other photos.
- PDFs: only the pages without a text layer (a page whose text is just a page number or a
  scanner's stamp counts as without), and of those the images on them: JPEG (DCTDecode), raw and
  Flate-compressed images, CCITT G3/G4 (CCITTFaxDecode) and JBIG2 (JBIG2Decode, which
  multifunction printers use for black and white scans). A page's `/Rotate` is followed.
  JPEG 2000 images (JPXDecode) and text drawn as vector shapes are not read: pages are not
  rendered, their images are decoded. Encrypted PDFs are skipped.
- At most `OCR_MAX_PAGES` (20) pages per file, and files up to `OCR_MAX_BYTES` (20 MB).

**Who reads what.** With Tika (`TIKA_URL`) as well, Tika reads the text layer of PDFs and all the
other types, with OCR skipped, and the built-in OCR the images and scanned pages; a PDF with both
kinds of pages gives both texts. `TIKA_OCR` is then not used (Rave logs that at start). It counts
again only when the built-in OCR is off: a build without it, `OCR_ENABLED=false`, or no language
data for `OCR_LANGS` (logged as *Built-in OCR is off*). Without Tika, the text layer of PDFs and
Office files is not read; the built-in OCR still reads images and scanned pages.

**How.** Each file is read by a separate process, `rav-email-server ocr-worker`, which Rave
starts with limits: `OCR_MEMORY_MB` of address space, CPU time and wall time
(`OCR_TIMEOUT_SECS`), no files written, few open files, low priority, none of Rave's environment,
no privileges gained through exec (`no_new_privs`), and killed with Rave. Where the kernel lets an
unprivileged process have its own user and network namespaces (most plain Linux hosts and LXC
containers; Docker's default seccomp profile does not), the worker also has no network. A damaged
or hostile file can crash or exhaust only that process; Rave notes the attachment as failed and
tries it again later (15 minutes, 1 hour, 4 hours, then gives up). Waiting for a free worker is
not a failure: `OCR_TIMEOUT_SECS` starts when the worker does.

These are limits, not a sandbox. The worker runs as Rave's user, so a memory-safety bug in
Tesseract or Leptonica that a crafted image could exploit would run code that can read what Rave
can read (`DATA_DIR`) and, without the network namespace, open connections. If that matters for
your server, set `OCR_ENABLED=false`, or run Rave in a container with a strict seccomp or
AppArmor profile.

`OCR_CONCURRENCY` files are read at a time (default 1: one CPU core). Images are decoded in Rust;
the page is deskewed and its background evened out (Leptonica), read with Tesseract's automatic
layout, and read again as a single block when that found little text for the ink on the page
(rotated or noisy scans, where automatic layout can drop whole lines); the words only the second
reading found are added.

**Quality and cost** (49 test pages with known text: Swedish and English prose, receipts,
invoices, letters and two-column pages, clean, scanned and photographed, and real scans of a
book and a court decision; issue [#98](https://github.com/henrikekblad/rave/issues/98)):

| | Words found | Words with å/ä/ö found | Time per page (one core) |
|---|---|---|---|
| Built-in OCR | 97.8 % | 94.5 % | 0.6 s |
| Tika with Tesseract | 91.4 % | 88.7 % | 0.8 s, plus a JVM |

A worker uses about 100 MB while it reads a 300 dpi page. The first pass over an old archive
with many scans keeps one core busy for a while (at low priority).

### HEIC photos

HEIC/HEIF pictures are decoded by two pure-Rust decoders, [zune-heic](https://crates.io/crates/zune-heic)
(MIT/Apache/Zlib) and, for what it does not decode (10-bit pictures), [heic-rs](https://crates.io/crates/heic-rs)
(MIT/Apache); no libheif or libde265. They run only in the OCR worker, with its limits, also when
Files makes a thumbnail or the preview shows a HEIC picture as JPEG ([Files](features.md#files)):
the server process never decodes one.

After the upgrade to a version that reads HEIC, only the messages with a HEIC or HEIF
attachment are read again (not every attachment that gave no text before): one pass over the
cached attachment lists, then the backfill as usual. HEIC pictures already in the chat index (found by
their type or name) are queued once per chat account and read the same way. The size is checked from the file's headers first (at most 64
megapixels and 100 000 pixels a side), and the rotation and crop the file stores are applied.
The chat index reads HEIC pictures sent in chats the same way.

HEIC pictures are coded with HEVC (H.265), for which patents are claimed in some countries.
Rave's code and the decoders are under open-source licences, but those do not grant patent
rights: whoever distributes or uses a build with the `heic` feature decides whether that matters
to them. A build without it (`--build-arg CARGO_FEATURES="matrix ocr"`, or a plain `cargo build`)
leaves HEIC unread, as before.

### Settings

| Variable | Default | Description |
|---|---|---|
| `OCR_ENABLED` | `true` | `false` turns the built-in OCR off (then `TIKA_OCR` decides, as before). |
| `OCR_LANGS` | English and the users' languages | Tesseract languages, joined with `+`. Each needs `<code>.traineddata` in the language data directory. Unset: English plus the interface languages of this server's users, at most four ([Languages](#languages)). Fewer languages read faster and better. |
| `OCR_TESSDATA` | see below | Directory with the language data. |
| `OCR_CONCURRENCY` | `1` | Files read at the same time (one CPU core each), from all users. |
| `OCR_TIMEOUT_SECS` | `60` | Seconds one file may take; no new page is started after three quarters of it, and what was read is kept. |
| `OCR_MEMORY_MB` | `1024` | Address space of one worker. |
| `OCR_MAX_PAGES` | `20` | Pages read per file (TIFF pages, scanned PDF pages). |
| `OCR_MAX_BYTES` | `20971520` (20 MB) | Largest file read. |
| `OCR_MIN_IMAGE_BYTES` | `30720` (30 KB) | Smaller JPEG, PNG and WebP images are skipped (logos, signatures). |

### Languages

The image and the release tarball ship the tessdata_fast data of Rave's 12 interface languages:
`eng`, `swe`, `dan`, `deu`, `spa`, `fin`, `fra`, `ita`, `nor` (Norwegian Bokmål), `nld`, `por`
and `rus` (42 MB), in `/usr/share/rave/tessdata` in the image and `share/rave/tessdata` next to
`bin/` in the tarball, where Rave finds them by itself.

**Which ones are read.** Without `OCR_LANGS`, Rave reads English plus the interface languages
this server's users use, at most four in all: each language makes every page slower, and an
unused one only adds misreadings. A user's language is the one chosen in Settings, or with *Auto*
the browser's (the first of Rave's languages in its `Accept-Language`), which Rave learns when the
user next opens it. A language joins the list as soon as one user reads Rave in it and leaves only
after nobody has for 30 days, so someone with a Swedish phone and an English laptop does not make
the list change back and forth; a restart keeps it. When more languages are wanted than fit, those
already on the list stay. The list is worked out at start and every 10 minutes; Settings → Server
→ Status shows it (*OCR languages: eng, swe*) and the log says `Built-in OCR languages` when it
changes. Users who are disabled or about to be deleted do not count.

`OCR_LANGS` fixes the list instead (`swe+eng+deu`), for example on a server whose users read
in one language but get mail in another, or to have the right languages from the first start
(users on *Auto* count only once they have opened Rave after the upgrade; until then a scan is
read with the languages known by then, and a text that came out is kept).

**Other languages.** Put the `.traineddata` files of
[tessdata_fast](https://github.com/tesseract-ocr/tessdata_fast) (not `tessdata_best`: 30 %
slower for 0.1 point) in a directory of your own, together with English, point `OCR_TESSDATA` at
it and list them in `OCR_LANGS`:

```bash
mkdir -p /srv/rave/tessdata
scripts/fetch-tessdata.sh /srv/rave/tessdata                # Rave's 12, SHA-256 checked
curl -fLo /srv/rave/tessdata/pol.traineddata \
  https://raw.githubusercontent.com/tesseract-ocr/tessdata_fast/4.1.0/pol.traineddata
```

```yaml
  rave:
    volumes:
      - /srv/rave/tessdata:/srv/tessdata:ro
    environment:
      OCR_TESSDATA: /srv/tessdata
      OCR_LANGS: eng+swe+pol
```

Debian's and Ubuntu's `tesseract-ocr-<code>` packages are the same files
(`/usr/share/tesseract-ocr/5/tessdata`); the [LXC install](../deploy/lxc/README.md) installs them
for Rave's 12 languages and `RAVE_OCR_LANGS` with `RAVE_OCR=1`. When building the image
yourself, `--build-arg OCR_LANGUAGES="eng swe"` ships fewer (a derived list only takes languages
whose data is there).

**Reading mail again.** The OCR's setup (on, its languages, the size and page limits) is part of
what Rave notes about how attachments were read (below): turning the built-in OCR on, as the
upgrade to 0.18 does, or a language added reads again the attachments that gave no text, such as
scanned PDFs and photos, once, in the background and at low priority. A language dropped reads
nothing again. Attachments that gave text are kept as they are.

## OCR in Tika

When the built-in OCR is off, a Tika with Tesseract (the
`apache/tika:<version>-full` image, plus language data) can read scanned pages instead. The Rave stack has this as
an option, with Swedish and the other languages installed at build time: see
[deploy/stack/README.md, "OCR for scanned attachments"](../deploy/stack/README.md#ocr-for-scanned-attachments).
With your own Tika, give it a config like the stack's `tika/tika-config-ocr.xml` (PDF
`ocrStrategy=auto`, the Tesseract languages) and set `TIKA_OCR=true` for Rave.

What `TIKA_OCR` changes in Rave:

- Rave no longer sends `X-Tika-OCRskipOcr: true`, so Tika runs OCR on PDF pages without text.
- JPEG, PNG and TIFF attachments (`.jpg`, `.png`, `.tif` when sent as `application/octet-stream`)
  go to Tika from `TIKA_MIN_IMAGE_BYTES` up. Images shown inline that are large enough go too:
  phones and Apple Mail put attached photos inline. WebP is not sent (Tika has no OCR for it).
- `TIKA_TIMEOUT_SECS` defaults to 60: a scanned page takes Tesseract about 2 s.

It is one switch rather than image types in `TIKA_CONTENT_TYPES` because the OCR header has to
change with it, that list replaces the defaults (you would repeat them all), and Rave keys
"read again" on it (below).

Plan for the memory: Tesseract runs outside Tika's Java heap; the stack gives the Tika container
2.5 GB with OCR (1.5 GB was not enough on large scans).

**Reading mail again.** Each user's database notes the setup attachments were read with: OCR on
or off (built-in or in Tika, with `OCR_LANGS`), the types, `TIKA_MAX_BYTES`,
`TIKA_MIN_IMAGE_BYTES`, the built-in OCR's limits and `TIKA_GENERATION` (table
`attachment_recheck`, V073). When it differs, the background backfill first goes through the
messages with attachments, 2000 per sync cycle from the database alone (no IMAP, no Tika), and
queues again each one that was given up on, or whose attachment list holds more attachments
Tika or the built-in OCR would read now than gave text (a scan that gave none, an image that was
not sent). The
place is kept, so it resumes after a restart; with the setup unchanged it does nothing. The
backfill then reads those messages like any other, but attachments that already have text in the
index keep it and are not fetched or sent again. A database from before this change counts as
read without OCR, so upgrading and turning OCR on at once works too. Text PDFs whose scanned
pages gave nothing (the PDF as a whole gave text) are not found this way; *Rebuild search index*
reads everything again.

## Searching

- A plain word matches attachment text and names as well as subject, body and addresses (an
  attachment hit ranks below a hit in the message itself).
- `filename:offert` finds attachments by name only (`filename:"offert 2024"` for several words).
  It is answered from Rave's index alone.
- A result that matched in an attachment says so: *Match in attachment: offert.pdf* (Swedish:
  *Träff i bilaga: offert.pdf*), with the text around the match and the search terms marked.
  That text comes from an untrusted file and is shown as plain text: the server sends the marks
  as ranges over the text, never as HTML.

## Status

Settings → Server → Status, under Storage:

- **Attachment contents**: *Tika connected* / *Tika unreachable* / *Built-in OCR* (no Tika) /
  *Off*, whether OCR is on and whether Rave reads the scans itself,
  how many messages with attachments have been read, how many attachments are in the index, and
  how many failed or wait for another try. After the setup changed, also how far the look for
  attachments to read again has come (*120 of 400 messages checked, 7 queued*).
- **Mail server search**: *In use* while Rave's index is still being filled, *Not needed* once it
  covers the mailbox (with `SERVER_SEARCH=auto`).

The logs show `Built-in OCR reads images and scanned PDF pages for search` (or why it is off) at
start, `Attachment backfill cycle` (messages per cycle), `Attachments queued to be read again
after the attachment reading setup changed` and `Tika unreachable; attachment indexing paused`.

## Switching off Dovecot FTS

Once Rave's index covers the mailbox, the mail server's FTS only costs CPU and disk for Rave.
Before turning it off:

1. Set `TIKA_URL` and restart Rave. Every user whose search should keep working has *Search
   indexing: Full text* on.
2. Wait for Settings → Server → Status to show **Mail server search: Not needed** for each user
   (all bodies indexed, every message with attachments read; a few may be listed as *could not
   be read*). In the logs, `Attachment backfill cycle` lines stop.
3. Search for a word that only occurs inside a PDF and check that the result says *Match in
   attachment*.

Then, in Dovecot (2.4 syntax, see [mail-server.md](mail-server.md)):

```
mail_plugins {
  # fts = yes            <- remove
  # fts_flatcurve = yes  <- remove
}
# fts_autoindex = yes            <- remove
# fts_search_add_missing = yes   <- remove
# fts flatcurve { }              <- remove
# fts_decoder_driver = tika      <- remove (and fts_decoder_tika { })
```

`doveadm reload` (or restart Dovecot), then remove the index files, which live in each mailbox's
index directory as `fts-flatcurve` folders:

```bash
doveadm fts flatcurve remove -A '*'      # while the plugin is still loaded, or:
find /var/vmail -type d -name 'fts-flatcurve' -prune -exec rm -rf {} +
```

(adjust the path to your `mail_location`/`mail_index_path`; check what the `find` matches without
`-exec` first).

With `SERVER_SEARCH=auto` Rave stops asking the server by itself; `SERVER_SEARCH=off` makes sure
it never does (useful if a user has *Headers only* indexing, where Rave would otherwise fall back
to the server's now unindexed, slow search).

**What other mail programs lose.** Dovecot then answers `SEARCH BODY`/`TEXT` by reading every
message: Thunderbird's or a phone's server-side search becomes slow on a large mailbox, and
nothing searches inside attachments any more. Programs that search their own local copy
(Thunderbird with offline folders, Apple Mail) are not affected. Keep FTS if other clients rely on
server search.
