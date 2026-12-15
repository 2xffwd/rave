# Search

Rave searches its own index as you type: mail, chats, files, contacts, events and tasks, and
the words inside attachments, scans and photos.

## What search does

- **Global search**: Ctrl+K (⌘K), `/` or the search button at the top of the side rail (the
  *Search* tab on phones) searches mail, chats, files, contacts, calendar events and tasks at once.
  The best few hits of each are grouped by product, with *Show all in …* to go on in that
  product's own search with the same words; each product's search syntax works in its group
  (mail operators for mail, `type:` for files, `label:` for tasks). Chats and folders whose names
  match show as quick jumps above the hits; commands such as *New mail* are in the command
  palette, which *Commands* at the bottom of the search opens. The arrow keys move through everything, Enter opens, Ctrl+Enter (⌘Enter) opens in a new window,
  Esc closes. A product that takes too long is left out with a note; the others still show.
  Tasks covers every task list and shared board: card titles, notes and the comments Rave keeps
  itself (a shared board's comments live in its chat room and are not searched), each hit with
  its list or board, done cards after open ones.
- **Command palette**: Ctrl+P (⌘P) lists commands by name and runs them from any view: *New mail*,
  *New event*, *New task*, *New contact*, *New chat*, a new document, spreadsheet or presentation
  and *Upload files* in Files, *Search mail*, *Search everything*, *Mark all mail as read*, dark
  mode, the shortcut list, *Go to* each product and mail folder, and each Settings section by
  name (*Settings › Accounts*, shown once you type). A command for another product goes there
  first (*Search mail* from the calendar opens Mail with the cursor in its search field). Each
  shows its key in your shortcut set; commands your server or account does not have (Files,
  chat, the demo's locked ones) are left out. Words in your language or in English find them.
- Results as you type, ranked, across all folders, from Rave's own index (Tantivy).
- Words inside PDF, Word, Excel, PowerPoint, OpenDocument, RTF and text attachments (read by Rave
  itself), and in scanned PDFs, faxes
  and photographed images (Rave's built-in OCR); a result says which attachment matched. The
  same goes for your [files](files.md): Files' search and global search find words inside them.
- The search terms are marked in the results (subject, sender, the text around a body match,
  the attachment's text) and in the message opened from them.
- The search stays while you move around a conversation in the thread view: a message of it that
  is not a hit itself shows up under the hit you came from, with the rest of the conversation
  (the messages that are not hits subdued).
- `from:`, `to:`, `cc:`, `subject:`, `has:attachment`, `filename:`, `has:invite`, `is:starred`,
  `is:unread`, `is:read`, `after:`/`before:`, `-word` to exclude, `"a phrase"`, `word*`. Saved
  searches sit in the folder list.
- Chat: messages in all your chats and chat accounts, encrypted
  chats and the text of files posted in them included, from a search field over the chat list
  and in global search; a hit opens the chat at that message. Mail search finds mail only. Rave reads older
  history into the index in the background (Settings → Chat shows how far). The index is kept on
  the server like the mail index, so it holds the text of encrypted chats too; it goes when you
  disconnect.

<p align="center">
  <img src="screenshots/global-search-desktop.webp" alt="Search everything (Ctrl+K) for Harbor, opened over Files: hits grouped under Mail, Chat and Files, the selected Word file showing the matching text from inside it" width="100%">
</p>

<p align="center">
  <img src="screenshots/desktop-search.webp" alt="Search results for invoice across all folders, with the folder of each hit and the attachment that matched" width="100%">
</p>

## Inside attachments

Rave's own search index (Tantivy) can hold the text of attachments: PDFs, Word/Excel/PowerPoint
(old and new formats), OpenDocument, RTF, plain text, CSV, HTML and attached e-mails. Since 0.18
Rave extracts that text itself, in the server process ([below](#what-rave-reads)). Scanned
PDFs and images (photographed receipts, faxes, office scanners) are read by Rave's
[built-in OCR](#built-in-ocr). Rave's index then covers the whole mailbox, and the mail server no
longer needs its own full-text index (Dovecot FTS) for Rave.

An [Apache Tika](https://tika.apache.org/) server is optional ([Tika](#optional-older-formats-tika)): it adds
the rare formats Rave does not read and a second try for files Rave's readers fail on. Up to 0.17
Tika read everything but the scans, and without it only attachment names were indexed.

## What Rave reads

| Type | Read by | What |
|---|---|---|
| PDF | Rave (hayro, in a worker process) | The text layer of every page (up to 2000), form fields included, in the order the page draws it. Invisible text (a scanner's OCR layer) counts. Pages without text go to the [built-in OCR](#built-in-ocr). |
| Word `.docx` (and `.docm`, `.dotx`) | Rave | Body, tables, text boxes, headers and footers, footnotes, endnotes, comments. Field codes and deleted text are left out. |
| Excel `.xlsx` (and `.xlsm`, `.xltx`) | Rave | Every sheet: sheet names, shared and inline strings, numbers and formula results; cell comments. |
| PowerPoint `.pptx` (and `.pptm`, `.ppsx`, `.potx`) | Rave | Every slide, speaker notes, comments. Masters and layouts ("Click to edit") are left out. |
| OpenDocument (`.odt`, `.ods`, `.odp`, `.odg`, templates) | Rave | `content.xml` (text, tables, notes, annotations) and the headers and footers in `styles.xml`. Deleted text in tracked changes is left out. |
| RTF | Rave | The text, with `\u` and code-page characters; font and style tables, pictures, objects and field instructions are left out. |
| Word 97–2003 `.doc` | Rave, best effort | The text through the piece table, fields' results without their instructions. Word 6/95 files are not read (Tika, when set up). |
| Excel 97–2003 `.xls` | Rave, best effort | Sheet names, strings, numbers and formula results (BIFF8). Excel 5/95 files are not read (Tika, when set up). |
| PowerPoint 97–2003 `.ppt` | Rave, best effort | The text of slides and notes; masters are left out. |
| Plain text, CSV, TSV, iCalendar, vCard, Markdown | Rave | As text (UTF-8, UTF-16 with a byte-order mark, otherwise Windows-1252). |
| HTML | Rave | The text, through the same path as HTML mail bodies. |
| Attached e-mail (`.eml`, `message/rfc822`) | Rave | Subject, sender, body, and the text of its own attachments of the types above but PDF (two levels deep; no OCR inside). |
| Images (JPEG, PNG, WebP, TIFF, JPEG 2000; HEIC/HEIF in builds with `heic`), scanned PDF pages | [Built-in OCR](#built-in-ocr) | Or Tika with `TIKA_OCR` when the built-in OCR is off. |
| Excel binary `.xlsb`, anything else on `TIKA_CONTENT_TYPES` | Tika only | Not read without `TIKA_URL`. |
| Encrypted files | nobody | Skipped. |

Attachments sent as `application/octet-stream` are judged by their file name (`.pdf`, `.docx`,
`.xlsx`, `.odt`, `.eml`, ...). Archives, audio and video are never read.

**Limits.** Attachments are untrusted, so Rave's readers work within fixed limits:

- at most `EXTRACT_MAX_BYTES` (default `TIKA_MAX_BYTES`, 20 MB) per attachment, and
  `EXTRACT_TIMEOUT_SECS` (30 s) per attachment;
- at most 1 MB of text per message, as before;
- two files at a time, each in a thread of its own; a reader that fails (a panic) costs that file
  only, which counts as unreadable;
- PDFs are read in a separate process, `rav-email-server ocr-worker --kind pdf-text`, with the
  limits of the [OCR worker](#built-in-ocr) (`OCR_MEMORY_MB` of address space, CPU time, no
  files written, no network where the kernel allows) and stopped when the attachment's time is up.
  A PDF over those limits fails like a timeout: it is tried again later and then given up on. This
  is in every build, with or without the `ocr` feature (the worker is the server binary itself);
  where the server cannot run itself (no `/proc/self/exe`), Rave reads no PDF text layers and
  Tika does, when `TIKA_URL` is set;
- zip-based files (OOXML, OpenDocument): at most 10,000 entries, and at most 64 MB inflated per
  part and 256 MB per file, so a zip bomb ends as a short read;
- XML is streamed: no DTDs are read and no entities expanded beyond the five predefined ones and
  character references (no "billion laughs"), and deep nesting costs no stack;
- RTF groups nest at most 512 deep.

<a id="tika-optional"></a>

## Optional: older formats (Tika)

Tika is a separate HTTP service; Rave sends it one attachment at a time. It is worth running
only for the formats in the table that Rave does not read, or as a second reader: when Rave's
reader fails on a file (damaged, an unusual variant, out of time) and the type is on Tika's list,
Tika gets the file. Rave reads first either way. The official image is enough:

```bash
docker run -d --name tika --restart unless-stopped -p 127.0.0.1:9998:9998 apache/tika
```

or next to Rave in `docker-compose.yml` (the Rave stack has this as
[`compose.tika.yml`](../deploy/stack/README.md#optional-older-formats-tika)):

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
`curl http://localhost:9998/version`. With `TIKA_OCR` and the built-in OCR off, PDFs go to Tika
whole (text layer and scans), as up to 0.17.

## Settings

| Variable | Default | Description |
|---|---|---|
| `EXTRACT_MAX_BYTES` | `TIKA_MAX_BYTES` | Largest attachment (decoded) Rave reads itself; bigger ones go to Tika if it takes them, or are skipped. |
| `EXTRACT_TIMEOUT_SECS` | `30` | How long Rave's own reader may take for one attachment. |
| `TIKA_URL` | none | Optional Tika server, e.g. `http://tika:9998` ([Tika](#optional-older-formats-tika)). |
| `TIKA_MAX_BYTES` | `20971520` (20 MB) | Largest attachment (decoded) sent to Tika; bigger ones are skipped. |
| `TIKA_TIMEOUT_SECS` | `30` | How long Tika may take for one attachment. |
| `TIKA_CONTENT_TYPES` | see below | Comma-separated content types sent to Tika; `type/prefix*` matches a prefix. |
| `TIKA_OCR` | `false` | Tika has OCR: scanned pages are read and images are sent (see [OCR in Tika](#ocr-in-tika)). Only used when the [built-in OCR](#built-in-ocr) is off. Makes `TIKA_TIMEOUT_SECS` default to 60. |
| `TIKA_MIN_IMAGE_BYTES` | `30720` (30 KB) | Smaller images are never sent (logos, signatures). |
| `TIKA_GENERATION` | `0` | Raise to read again every attachment that gave no text. |
| `SERVER_SEARCH` | `auto` | When search also asks the IMAP server (Dovecot FTS): `auto` until Rave's index covers the mailbox, `always`, or `off`. |

Tika's default types are `application/pdf`, `application/msword`, `application/vnd.ms-excel`,
`application/vnd.ms-powerpoint` (and `application/vnd.ms-word*`, `-excel*`, `-powerpoint*`),
`application/vnd.openxmlformats-officedocument.*`, `application/vnd.oasis.opendocument.*`,
`application/rtf`, `text/rtf`, `text/plain`, `text/csv`, `text/html` and `message/rfc822`. Of
these, Tika gets only what Rave does not read and the files Rave's readers failed on. Images go to
the built-in OCR, or to Tika only with `TIKA_OCR` (or when listed in `TIKA_CONTENT_TYPES`) and
the built-in OCR off, and never below `TIKA_MIN_IMAGE_BYTES`.

The settings of the built-in OCR are [below](#settings-1).

Rave reads attachments when it fetches message bodies for the index, which needs **Settings →
Search → Search indexing: Full text** (the deep indexer). It is on for new users; users who had
Rave before December 2026 and never turned it on still have it off.

## How it works

- **New mail.** The deep indexer fetches a message, caches its body, and reads the attachments
  (Rave's readers, the built-in OCR, Tika for what only Tika reads). Their text goes into the
  search index (fields `attachment_text` and `attachment_names`), at most 1 MB of text per
  message. The text is not stored in the SQLite
  cache.
- **Mail indexed before.** A background backfill goes through messages whose body is already
  cached and that have attachments, newest first, about 20 seconds per sync cycle, and only once
  the deep indexer has no bodies left (so new mail always comes first). It fetches only the
  attachment parts that are read (`BODY.PEEK[2]`, ...), not the whole message. Its progress is kept
  per message in the database (V068), so it carries on after a restart.
- **Failures.** A file Rave's reader cannot read (encrypted, damaged, not what its type says) goes
  to Tika when Tika takes its type, and is otherwise skipped for good; so is one Tika cannot read
  (HTTP 422/415). A timeout or a Tika error (500) is tried again after 15 minutes, 1 hour and 4
  hours, then given up. When Tika is unreachable (connection refused, 503), only the attachments
  that Tika alone reads wait (1 minute, doubling up to 30 minutes); everything else is still read,
  nothing is counted against the waiting messages, and the backfill picks them up when Tika is
  back.
- **Upgrading.** The index gets new fields, which Tantivy cannot add to an existing index: on
  the first start, each user's index is recreated and refilled from the cache in the background
  (Settings → Server → Status shows *Rebuilding*), then the attachment backfill reads every
  attachment again. Until the rebuild is done search may miss mail; until the backfill is done,
  attachment text is partly missing and `SERVER_SEARCH=auto` keeps asking the mail server.
- **Upgrading to 0.18** (Rave reads documents itself). The setup key changes, so Rave goes
  through each user's messages once and reads again the attachments that gave no text, such as
  Office files on a server without Tika ([Reading mail again](#ocr-in-tika)). Text Tika read
  before stays in the index. A server that had neither Tika nor the built-in OCR starts the
  attachment backfill for the first time. You can then drop Tika (on the Rave stack,
  `./rave-stack update` removes its container and says how to keep it).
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
- JPEG 2000 files (`.jp2`, `.jpf`, `.jpx`, and raw codestreams `.j2k`, `.j2c`; see
  [JPEG 2000](#jpeg-2000)), with the floor of other photos.
- HEIC/HEIF photos (what iPhones take, often sent as "Sent from my iPhone" attachments), 8 and
  10 bits, in the published image and the release tarballs (cargo feature `heic`, see
  [HEIC photos](#heic-photos)). Skipped below `OCR_MIN_IMAGE_BYTES`, as other photos.
- PDFs: only the pages without a text layer (a page whose text is just a page number or a
  scanner's stamp counts as without), and of those the images on them: JPEG (DCTDecode), raw and
  Flate-compressed images, CCITT G3/G4 (CCITTFaxDecode), JBIG2 (JBIG2Decode, which
  multifunction printers use for black and white scans) and JPEG 2000 (JPXDecode, which some
  scanners and archive PDFs use). A page's `/Rotate` is followed. Text drawn as vector shapes is
  not read: pages are not rendered, their images are decoded. Encrypted PDFs are skipped.
- At most `OCR_MAX_PAGES` (20) pages per file, and files up to `OCR_MAX_BYTES` (20 MB).

**Who reads what.** Rave's own reader takes the text layer of PDFs ([above](#what-rave-reads)),
the built-in OCR the images and scanned pages; a PDF with both kinds of pages gives both texts.
With Tika (`TIKA_URL`) as well, `TIKA_OCR` is not used (Rave logs that at start). It counts again
only when the built-in OCR is off: a build without it, `OCR_ENABLED=false`, or no language data
for `OCR_LANGS` (logged as *Built-in OCR is off*).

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
Files makes a thumbnail or the preview shows a HEIC picture as JPEG ([Files](files.md)):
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

### JPEG 2000

JPEG 2000 images, in scanned PDFs (JPXDecode) and as JP2/J2K files, are decoded by
[hayro-jpeg2000](https://crates.io/crates/hayro-jpeg2000) (MIT/Apache), pure Rust with unsafe
code forbidden: the decoder the PDF thumbnails already use, so it adds next to nothing to the
binary. Like every image, it runs only in the OCR worker, with its limits, also when Files makes a
thumbnail of a JP2 file or the preview shows one as JPEG (browsers no longer show JPEG 2000). The
decoder holds every sample as a 32-bit float while it works, so a picture is read at full size up
to 64 million samples (pixels times colour channels: a 600 dpi A4 page in grey or 300 dpi in
colour); a larger one is read at the largest of the half-size levels JPEG 2000 stores that fits,
which is still plenty for OCR. Attachments read before the upgrade are not read again for it.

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

**Reading mail again.** Each user's database notes the setup attachments were read with: Rave's
readers (their version and `EXTRACT_MAX_BYTES`), OCR on or off (built-in or in Tika, with
`OCR_LANGS`), Tika's types, `TIKA_MAX_BYTES`,
`TIKA_MIN_IMAGE_BYTES`, the built-in OCR's limits and `TIKA_GENERATION` (table
`attachment_recheck`, V073). When it differs, the background backfill first goes through the
messages with attachments, 2000 per sync cycle from the database alone (no IMAP, no Tika), and
queues again each one that was given up on, or whose attachment list holds more attachments
Rave, the built-in OCR or Tika would read now than gave text (an Office file never read, a scan
that gave none, an image that was not sent). The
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

## Files

With Files on (`FILES_ENABLED`), the text inside your own files is searchable too, read by the
same readers with the same types, size limits and OCR as attachments:

- Each file's current version is in a search index of its own (`DATA_DIR/<user>/tantivy-files/`,
  next to the mail and chat indexes). A new upload, a new version (a save, an editor save, an
  import, *Save to Files*) is read within seconds; a rename or move keeps the text; the trash
  and deletion take the file out of search. The same content is read once, whatever number of
  files have it, and the text of a file in the trash or of an older version is kept while its
  bytes are, so restoring it reads nothing again.
- **On upgrading**, the files you already have are read once in the background: one file at a
  time for the whole server, a short pause between files, users taking turns, after what users
  change themselves. It never takes more than one OCR worker; a restart goes on where it was.
  Files that fail are tried again after 15 minutes, 1 hour and 4 hours, then left; when the
  readers change (OCR turned on, other limits), files that gave no text are read again.
- In Files' search, free words match a file's name or text, name matches first; `content:` is
  the text only, `name:` the name only, and a text match shows the words around it. Global
  search's Files group does the same.

## Status

Settings → Server → Status, under Storage:

- **Attachment contents**: *Read by Rave* (a missing Tika is nothing to report), *Tika
  unreachable* (a warning: only what Tika alone reads waits), whether Tika reads the rest,
  whether OCR is on and whether Rave reads the scans itself,
  how many messages with attachments have been read, how many attachments are in the index, and
  how many failed or wait for another try. After the setup changed, also how far the look for
  attachments to read again has come (*120 of 400 messages checked, 7 queued*). With Files,
  how many of your files still wait to have their text read.
- **Mail server search**: *In use* while Rave's index is still being filled, *Not needed* once it
  covers the mailbox (with `SERVER_SEARCH=auto`).

The logs show `Attachment text read by Rave (PDF, Office, OpenDocument, RTF, text)` and `Built-in
OCR reads images and scanned PDF pages for search` (or why it is off) at start, `Attachment backfill cycle` (messages per cycle), `Attachments queued to be read again
after the attachment reading setup changed` and `Tika unreachable; attachment indexing paused`;
for Files, `Files search: files queued to have their text read, in the background`.

## Switching off Dovecot FTS

Once Rave's index covers the mailbox, the mail server's FTS only costs CPU and disk for Rave.
Before turning it off:

1. Run Rave 0.18 or later (it reads attachment text itself; `TIKA_URL` is optional). Every user
   whose search should keep working has *Search indexing: Full text* on.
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
