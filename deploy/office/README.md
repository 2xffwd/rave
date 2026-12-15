# rave-office: document editors and Word/PowerPoint/Excel previews (beta)

An optional image for Rave's **Files** ([#79](https://github.com/henrikekblad/rave/issues/79)):

- **Editors.** nginx serving [ArtCraft](https://github.com/storytold)'s web apps (WordCraft,
  GridCraft, DeckCraft, PdfCraft, PhotoCraft) and Rave's `bridge.html`. Rave frames the bridge
  page from this image's own origin (`OFFICE_EDITOR_URL`) and sends it the bytes of the one file
  being edited; what comes back is saved as a new version. The editors' pages cannot use Rave's
  session (Rave refuses them its WebSocket, and its API answers them nothing they can read or
  change), only Rave's origin (`RAVE_ORIGIN`) may
  frame them, and they can reach nothing but their own origin (see *What the editors may reach*).
- **Converter.** `rave-office-convert`, a small HTTP server that turns `.doc`, `.docx`, `.odt`,
  `.rtf`, `.ppt`, `.pptx`, `.xlsx`, `.xlsm`, `.xltx`, `.xltm` and `.ods` into PDF with ArtCraft's
  `wordcraft-cli` (Word, OpenDocument text, RTF), `deckcraft-cli` (PowerPoint) and
  `gridcraft-cli` (Excel, OpenDocument spreadsheets). It answers Gotenberg's LibreOffice route,
  so Rave's office previews use it with `OFFICE_CLI_URL` (5–20× faster than LibreOffice on the
  files tried); `.xls` and `.odp` stay on Gotenberg (`OFFICE_CONVERTER_URL`), which also takes
  over when the CLIs fail, and goes first for `.ods` (see *Spreadsheets* below).

Both roles are the same image: the default command is the editors' nginx on port 8080,
`convert` runs the converter on port 3000.

```
 browser ── Rave page ── iframe ──▶ office:8080/bridge.html ── iframe ──▶ /<app>/<version>/ (same origin)
                 postMessage: ready, open {name, bytes, readOnly, format}, dirty, save {bytes}, saved {etag}, conflict
 Rave server ── POST /forms/libreoffice/convert ──▶ office-convert:3000 ──▶ wordcraft-cli / deckcraft-cli / gridcraft-cli
```

## Running it

With the Docker stack: [`deploy/stack/compose.convert.yml`](../stack/compose.convert.yml) for
the converter alone (previews, no second host name; README, *Office previews*), or
[`deploy/stack/compose.editors.yml`](../stack/compose.editors.yml) for the editors and the
converter (README, *Document editors*). The editors' file needs a second host name for the
editors (`RAVE_OFFICE_DOMAIN`), best under the same domain as Rave's (`office.example.com` beside `mail.example.com`), and Files
on (`FILES_ENABLED=true`).

On its own, beside any Rave:

The image is published with each Rave release as `ghcr.io/henrikekblad/rave-office:<version>`
(amd64, arm64); use the version of your Rave. Or build it (below, `rave-office`):

```sh
docker build -t rave-office deploy/office            # about 470 MB; downloads ~800 MB of releases

# The editors: published, behind your HTTPS proxy at e.g. https://office.example.com
docker run -d --name rave-office --restart unless-stopped \
  --read-only --tmpfs /tmp:size=16m --cap-drop ALL --security-opt no-new-privileges:true \
  -e RAVE_ORIGIN=https://mail.example.com -p 127.0.0.1:3002:8080 rave-office

# The converter: no published port, on a network without a way out that Rave joins
docker network create --internal rave-office-cli
docker run -d --name rave-office-convert --restart unless-stopped --network rave-office-cli \
  --read-only --tmpfs /tmp:size=512m --cap-drop ALL --security-opt no-new-privileges:true \
  --memory 1g --cpus 1 --pids-limit 128 rave-office convert
docker network connect rave-office-cli rave
```

Then in Rave's environment: `OFFICE_EDITOR_URL=https://office.example.com`,
`OFFICE_CLI_URL=http://rave-office-convert:3000` (see [configuration](../../docs/configuration.md)).

| Variable | Default | |
|---|---|---|
| `RAVE_ORIGIN` | required | Rave's origin, `scheme://host[:port]` (several separated by spaces). Goes into `Content-Security-Policy: frame-ancestors`; anything else stops the container. |
| `CONVERT_HOST` | `0.0.0.0` | The address the converter listens on: all of them in a container; `127.0.0.1` where Rave runs on the same host (the health check follows it). |
| `CONVERT_PORT` | `3000` | The converter's port. |
| `CONVERT_MAX_MB` | `30` | Largest file the converter takes (keep it above Rave's `OFFICE_PREVIEW_MAX_MB`, 25). |
| `CONVERT_TIMEOUT_SECS` | `60` | Time per conversion; then the CLI and its process group are killed (504). They are killed as soon as the client hangs up too (Rave gave up), which frees the slot. |
| `CONVERT_CONCURRENCY` | `2` | Conversions at a time; more get 503 at once (Rave then asks Gotenberg, if it has one). Keep it at least Rave's `OFFICE_PREVIEW_CONCURRENCY` (2), which shares the slots out between users. |
| `CONVERT_MAX_PAGES` | `1000` | Most pages a spreadsheet may print to; the count is asked for before the PDF is drawn, and a larger one is refused (422; Rave then asks Gotenberg, if it has one). GridCraft itself stops at 2000. |
| `CONVERT_CLI_THREADS` | `2` | Worker threads one CLI may start (passed as `RAYON_NUM_THREADS`, 1–16). `deckcraft-cli` otherwise starts one per CPU of the host (13 on a 12-CPU host), which on a large host would exceed the 128 processes and threads the container allows; the stack caps the converter at one CPU anyway. |

### Spreadsheets

A spreadsheet previews as Excel prints the entire workbook: every visible sheet in order, each
with its own page setup (print area, print titles, orientation, paper, margins, scaling and
fit to page, gridlines and headings, headers and footers), as `gridcraft-cli run` with
`file.exportPdf {"sheets": "all"}`. The file is opened read-only, so a workbook with a password
to modify previews too; one with a password to open does not (422). Macros (`.xlsm`, `.xltm`)
never run. Hidden sheets and sheets left out of workbook printing are skipped; cells that only
carry formatting do not add pages (W10).

Compared with LibreOffice on generic test workbooks the page counts match or are close
(GridCraft's default row height puts a few rows fewer on a page: 400 data rows on 10 pages
instead of 9), and a conversion takes tens of milliseconds instead of a few hundred.

- **`.ods`**: GridCraft reads an OpenDocument spreadsheet's values and formulas but not its
  styles, page setup or hidden sheets (storytold/gridcraft#4868, #4442). Rave therefore sends
  `.ods` to Gotenberg first and to this converter only when there is no Gotenberg or it fails:
  a plain grid of the data rather than no preview.
- **`.xls`** is not taken: GridCraft's import drops the page setup (storytold/gridcraft#4508).
  It stays on Gotenberg, or downloads without it.
- **`.csv`** is not taken either: it has no page setup, and Rave shows it as text.

## The editors' address

The editors need an origin of their own: they run third-party WebAssembly on untrusted
documents, so they must never share Rave's origin, and with it Rave's session and cookies.

**Recommended: a subdomain** next to Rave's, such as `office.example.com` beside
`mail.example.com`: one more DNS record (or a wildcard) pointing at your reverse proxy, and a
certificate for it. Same site, different origin: that also avoids the high-density drawing issue
under *Known issues*. Then set `RAVE_ORIGIN=https://mail.example.com` on rave-office and
`OFFICE_EDITOR_URL=https://office.example.com` on Rave, and restart Rave.

**Nginx Proxy Manager**

1. *Hosts → Proxy Hosts → Add Proxy Host*.
2. *Domain Names*: `office.example.com`.
3. *Scheme* `http`, *Forward Hostname / IP*: the host running rave-office, *Forward Port*: the
   port its editors are published on (e.g. `3104`; `3002` with the stack's
   `compose.editors.yml`). No WebSocket support or other options needed.
4. *SSL* tab: request a new Let's Encrypt certificate (or choose one you have, a wildcard works),
   tick *Force SSL* and *HTTP/2 Support*, save.
5. On Rave: `OFFICE_EDITOR_URL=https://office.example.com`, then restart Rave. Check that
   `https://office.example.com/health` answers `ok`.

**Caddy**: the Docker stack's `--profile caddy` does it for you with `Caddyfile.editors` once
`RAVE_OFFICE_DOMAIN=office.example.com` is set; elsewhere a site block
`office.example.com { reverse_proxy <host>:3104 }`.

**Traefik**: a router for the subdomain to the editors' port, e.g. labels on the `office`
container: ``traefik.http.routers.rave-office.rule=Host(`office.example.com`)``,
`...routers.rave-office.tls.certresolver=<yours>` and
`traefik.http.services.rave-office.loadbalancer.server.port=8080`.

**No new DNS record possible?** A different port on Rave's own host name is also its own origin:
`https://example.com:8443`, with your proxy listening on 8443 with TLS and forwarding to the
editors, and `OFFICE_EDITOR_URL=https://example.com:8443`. Nginx Proxy Manager's interface only
serves ports 80 and 443; for another port add a `server { listen 8443 ssl; ... }` block in
`/data/nginx/custom/http.conf` (its custom-config include) and publish that port from the NPM
container. Prefer the subdomain: cookies ignore ports, so the browser sends Rave's cookies along
to the editors' server here (its nginx neither logs nor uses them, and no script can read them,
as they are HttpOnly), whereas a subdomain gets none.

Rave's own origin is refused: an `OFFICE_EDITOR_URL` on the origin of `WEBAUTHN_RP_ORIGIN` (such
as `https://mail.example.com/editors`) is logged as an error and leaves the editors off, and the
web app refuses one on the page's own origin.

Same site, different origin is what the editors need, and it means the browser sends Rave's
(`SameSite=Strict`) cookies with requests from the editors' pages to Rave. Rave therefore
refuses its WebSocket (the live event stream, which has no CORS) to every page of another origin,
by the browser's `Sec-Fetch-Site` and by `Origin`, and always to `OFFICE_EDITOR_URL`'s origin;
its API answers other origins without CORS headers (nothing readable) and needs
`X-Requested-With` on every change (which a page of another origin cannot send without CORS).

## What it does with files

- **Editors**: nothing is stored. `bridge.html` gets the file's bytes from Rave by
  `postMessage` (origin checked both ways), hands them to the app in a same-origin frame, and
  posts the app's saved document back, in the format Rave asked for (see *Formats*). Exports
  from inside an app (PDF, PNG, another format) stay plain downloads in the browser.
- **Converter**: the request body is read up to the limit, must be a form with one file named
  `.doc`, `.docx`, `.odt`, `.rtf`, `.ppt` or `.pptx` whose first bytes match the format (ZIP for
  `.docx`/`.pptx`, OLE or `{\rtf` for `.doc`, OLE for `.ppt`, `{\rtf` for `.rtf`, and for `.odt` a
  ZIP whose first entry is the stored `mimetype` `application/vnd.oasis.opendocument.text`, as
  the OpenDocument standard has it; Rave sends an `.odt` that is not laid out that way to
  Gotenberg instead), and is written as `document.<ext>` into a fresh directory under `/tmp` (a tmpfs),
  removed afterwards. The CLI runs with an empty environment, that directory as its home, no
  stdin, in its own process group. The reply must be a PDF (`%PDF-`, at most 60 MB). Logs say
  format, size, status and time, never names or content. In the stack the converter has no
  network at all except Rave's, a read-only file system, 1 GB of memory, one CPU and 128
  processes.

## Formats

Which files the editors open, and in which format Rave saves them, is
[`formats.json`](formats.json): one row per extension with the app, the MIME type and the
format it is saved in (its own: a new version; another: a new file next to the original; `null`:
opened read-only). None of the ArtCraft apps publishes this as data (no `formats` command, the
CLIs' `commands` lists give formats only in free text, no manifest in the web zips), so the table
is checked by hand against the code of the pinned versions, linked under `sources`.
`node deploy/office/gen-formats.mjs` writes Rave's copy (`frontend/src/lib/editorFormats.ts`);
the frontend tests fail when that copy is stale or when the `Dockerfile` pins versions other
than the table's `reviewed`. The image serves the table as `/formats.json` too.

Rave sends the format with the file (`open { format }`); the bridge asks each app for it the way
that app can write it ([`save-plan.mjs`](save-plan.mjs)), and an app's own Save in another format
(GridCraft's Save button in a CSV) is saved again in the right one. A bridge from before this
answers `ready` without `formats`; Rave then edits only the first formats (Word, Excel,
PowerPoint, PDF, PNG/JPEG/WebP/GIF/HEIC) and says the image is too old for the others.

| App (pinned) | Saved as itself | Saved as another, beside the original | Read-only | Opens, not offered by Rave |
|---|---|---|---|---|
| WordCraft 0.21.0 | docx, docm, dotx, dotm, odt, ott, fodt, rtf (Save with the file's name) | doc, dot → docx | | md, txt, html, mht, tex (WordCraft writes them only as a lossy export; on its main branch they go to .docx), xml, json |
| GridCraft 0.20.0 | xlsx (Save); xlsm, xltx, xltm, csv, tsv (`file.saveBytes`; a CSV/TSV is the shown sheet only) | xls, xlt, xlsb, ods, slk → xlsx | | txt, html, json |
| DeckCraft 0.20.0 | pptx, potx, ppsx (Save) | ppt, pot, pps → pptx (`file.saveBytes`: its Save gives `.deckcraft`) | | txt, md, rtf (as an outline), .deckcraft |
| PdfCraft 0.23.2 | pdf | | | images and .txt (converted to a new PDF; images go to PhotoCraft) |
| PhotoCraft 0.24.6 | png (Quick Export), jpg, jpeg, webp (Quick Export, re-encoded in the browser), psd (File › Save, layers kept) | gif, heic, heif, hif, bmp, dib, tga, ico, qoi, pcx, dds, xpm, pbm, pgm, ppm, pnm, pam, iff, lbm, ilbm → png; psb, psdt, pcraft, ora, xcf, tif, tiff, exr, hdr, pfm, dpx, cin, fits, fit, fts, dcm, dicom, dng, cr2, cr3, nef, nrw, arw, pef, orf, rw2, raf → psd; kra, krz → ora; pdn → pcraft (File › Save) | af, afdesign, afphoto, afpub (PhotoCraft does not write Affinity files) | svg, tx, raw, presets (abr, grd, asl, aco, act, ase, kys) |

What each app writes and does not, at these versions:

- **WordCraft** writes docx, docm, dotx, dotm, odt, ott, fodt, rtf, Flat OPC xml, json and, lossy,
  md, html, tex, txt; never doc, dot or mht. Its host Save sends the opened name back for all but
  .doc/.dot (then `<name>.docx`); the bridge passes the name (`file.save { path }`), which picks
  the writer.
- **GridCraft** writes the XLSX family (xlsx, xlsm with its VBA, xltx, xltm), csv and tsv (the
  active sheet), json and html; xls, xlsb, ods and slk only import. Its Save on the web always
  hands over `<title>.xlsx` (`<name> (imported).xlsx` after an import), so anything else comes
  from `file.saveBytes`, followed by its Save (whose file the bridge drops) so it counts the
  document as saved and signals the next change.
- **DeckCraft** writes pptx, potx, ppsx and .deckcraft (and pdf, png, jpeg, gif, txt, rtf as
  exports); ppt, pot and pps only import, and its Save sends them back as `<title>.deckcraft`.
  Before this a `.ppt`'s save never reached Rave (the bridge took the `.deckcraft` for an
  export).
- **PdfCraft** saves PDF only; its exports (page images, text) reach the bridge as downloads.
- **PhotoCraft** on the web has no save dialog: File › Save of a document opened from bytes
  always downloads `<name>.psd` (`.pcraft` for Paint.NET, `.ora` for Krita files), and Quick
  Export only PNG. JPEG, TIFF, layered TIFF and the other formats it writes on the desktop
  cannot be asked for without a command API (storytold/photocraft#6450). Rave therefore saves a
  PSD as itself and other layered or deep pictures as a PSD next to them, never as a flattened
  PNG.

## What the editors may reach

The editors run third-party WebAssembly on documents from anyone, so both sides restrict them:

- **The editors' nginx** sends a `Content-Security-Policy` that keeps everything on its own origin:
  `default-src 'self'`, scripts from itself (`'unsafe-inline'` because every app's entry page
  starts its WebAssembly with an inline module script, and PhotoCraft's loader adds one;
  `'wasm-unsafe-eval'` for WebAssembly), `connect-src`, `img-src`, `font-src` and `media-src`
  `'self'` plus `data:`/`blob:` (what the apps make in the browser), `object-src 'none'`,
  `base-uri 'none'`, `form-action 'none'`, and `frame-ancestors` as above. A document that took
  over an app cannot send the open file elsewhere, load code from elsewhere or post a form. The
  strings of the five web builds (0.21.0, 0.20.0, 0.20.0, 0.23.2, 0.24.6) name no other host
  the apps fetch from; WordCraft, GridCraft, DeckCraft and PhotoCraft were opened and saved
  through the bridge under this policy and the sandbox below in headless Chrome without a
  violation (PdfCraft loads, but its commands need a visible tab, so its save was not run there).
- **Rave frames the bridge sandboxed**: `allow-scripts allow-same-origin allow-downloads
  allow-popups allow-popups-to-escape-sandbox allow-modals allow-forms`, no top navigation (a
  compromised app cannot send Rave's page to a look-alike sign-in page). Links the apps open
  (help, docs) open in a new tab as usual. `allow="focus-without-user-activation"` lets the
  bridge drive PhotoCraft's File > Open without a click.
- **Local fonts**: both frames (Rave's and the bridge's) have `allow="local-fonts"`, and the
  editors' nginx sends `Permissions-Policy: local-fonts=(self)`, so only this origin's pages
  (the bridge and the apps) may use the Local Font Access API, and only after the browser has
  asked the user. WordCraft uses it for *Load System Installed Fonts* (Chrome and Edge; Firefox
  and Safari have no such API). Rave's own pages send no `Permissions-Policy`; a proxy in front
  of Rave that sends one must keep `local-fonts` for Rave's origin (`local-fonts=(self)`, the
  browsers' default) or the editors' frame cannot be given it.

When upgrading ArtCraft, open each app once in a browser with the developer tools open and look
for `Content-Security-Policy` errors (below).

## Caching and size

Each app is served under `/<app>/<version>/` from one pinned, verified release, so those URLs
never change content: `Cache-Control: public, max-age=31536000, immutable`. `bridge.html` and
the apps' entry pages are `no-cache`. The `.wasm` and `.js` files are stored gzipped only and
served with `gzip_static` (and `gunzip` for a client that does not take gzip).

| | Download (gzipped) | Unpacked |
|---|---|---|
| WordCraft 0.21.0 (W9 build) | 44 MB | 127 MB wasm |
| GridCraft 0.20.0 | 14 MB | 39 MB |
| DeckCraft 0.20.0 | 14 MB | 39 MB |
| PdfCraft 0.23.2 | 37 MB | |
| PhotoCraft 0.24.6 | 35 MB (comes gzipped, in parts) | 86 MB |
| `wordcraft-cli` + `deckcraft-cli` + `gridcraft-cli` (in the image) | | 76 + 62 + 25 MB |

The image is about 500 MB (Debian trixie-slim, nginx, fonts, 159 MB of web apps, 163 MB of
CLIs). The CLIs read fonts from `/usr/share/fonts`: the image has DejaVu, Liberation (Arial,
Times New Roman, Courier New metrics), Carlito (Calibri) and Caladea (Cambria). The editors'
bundled fonts (below) add about 5 MB: Noto Sans and Serif (3 MB), the rest are links to the
CLIs' own files.

## Bundled fonts

On the web the apps have only the fonts built into them (WordCraft: Inter, Source Sans 3,
Source Serif 4, JetBrains Mono and some Noto scripts; DeckCraft: Ubuntu), so a document in
Arial, Times New Roman, Courier New, Calibri or Cambria is drawn in other faces with other
widths, and its lines break in other places. Fetching fonts from elsewhere is not an option:
the policy above keeps the apps on this origin. So the image serves free fonts itself:

| Family | Stands in for | Licence | From |
|---|---|---|---|
| Liberation Sans, Serif, Mono | Arial, Times New Roman, Courier New (same metrics) | OFL-1.1 | `fonts-liberation2` |
| Carlito | Calibri (same metrics) | OFL-1.1 | `fonts-crosextra-carlito` |
| Caladea | Cambria (same metrics) | OFL-1.1 | `fonts-crosextra-caladea` |
| Noto Sans, Noto Serif | documents that name them; Latin, Greek, Cyrillic | OFL-1.1 | `fonts-noto-core` (8 files) |

Each in regular, bold, italic and bold italic; 28 files, 8 MB (about 4 MB gzipped on the
wire, once: they are cached for a year). [`fonts.json`](fonts.json) lists them; the
`Dockerfile` puts them under `/fonts/<hash>/` (the hash of the files and the list) with
`fonts.json`, [`NOTICE.txt`](NOTICE.txt) and each package's copyright file and licence in
`LICENSES/`, and writes that directory into `bridge.html`. They are served as `font/ttf`,
gzipped by nginx, under the same `Content-Security-Policy` and
`Cross-Origin-Resource-Policy: same-origin` as everything else.

The bridge (`addFonts()`, [`font-feed.mjs`](font-feed.mjs)) hands them to the app through its
`font.add` command once the app is up and before the document is sent, so the document is laid
out once, in them (W8 below). WordCraft then knows that Liberation Sans measures like Arial and
so on: its status bar says the fonts are shown in fonts that measure the same. WordCraft keeps
added fonts in its IndexedDB and loads them again on its next start (the bridge's adds then
answer "already available" and are skipped); DeckCraft keeps them for the session, and its font
list shows them. The first opening of WordCraft in a browser takes about two seconds longer.
This works without any permission and in every browser. GridCraft, PdfCraft and PhotoCraft have
no command to add a font, so they keep their built-in ones.

## Known issues (beta)

- **PhotoCraft** has no host bridge or command API yet (storytold/photocraft#9593, #6450): the
  bridge drives it through its preferences (spare keys bound to Open, Save, Quick Export and the
  interface brightness), its file picker and its download link. It sends no "unsaved changes"
  signal, so Rave labels picture editing *experimental* and asks before closing. Its release
  zip misses `app/snippets/` (storytold/photocraft#10017, #22387); the Dockerfile copies it.
  PNG, JPEG and WebP go back in their own format (JPEG/WebP re-encoded in the browser), a PSD
  as a PSD with its layers; GIF, HEIC and other flat pictures as PNG, TIFF and other layered or
  deep ones as PSD, next to the original (see *Formats*). A `.psb` too large for PSD (over
  30,000 pixels a side) cannot be saved. Affinity files open read-only. At phone width it keeps
  its desktop layout.
- **GridCraft** keeps one sheet in a CSV or TSV (the one shown), as Excel does, and writes CRLF
  line ends. An `.xlsm`'s macros are kept only because the bridge saves through
  `file.saveBytes`; the app's own Save would drop them.
- **PdfCraft** runs a command only on its next frame and an idle app draws none: the bridge
  wakes it with a mouse move while a command runs. Its layout does not work on phones, so Rave
  does not offer it there.
- **WordCraft** would ask about missing fonts (Aptos) on opening many documents, and shows a
  Discord button: the bridge turns both off in WordCraft's settings (`fontDownloadNotice`,
  `showDiscord` in its `wordcraft/config.toml` in local storage) before the app starts; the
  status bar still says when a font is missing. PdfCraft's, GridCraft's and DeckCraft's Discord
  buttons stay visible, but their links are blocked (W2 below).
- **High-density screens**: in headless Chromium at a device pixel ratio of 2 the apps draw
  their interface at twice the size, and when Rave and the editors are on different *sites*
  (not just different host names under one domain) only into a quarter of the frame (an
  out-of-process frame). Keep the editors on the same site as Rave (`office.example.com` next
  to `mail.example.com`) and check on a real Retina/phone browser before relying on it.
- **GridCraft** printing counts style-only empty cells into the print range in 0.20.0
  (storytold/gridcraft#3367): a sheet with a little data and whole-column formatting printed
  hundreds of blank pages. The image's `gridcraft-cli` has the fix (W10).
- The ArtCraft CLIs miss headers/footers, text boxes, notes and all sheets but the first in
  their *text* output, so search does not use them: Rave reads attachment text itself
  (`docs/search.md`).
- **WordCraft's font box** (Home ribbon, Font dialog, style dialogs) says *Loading fonts…* and
  never opens in WordCraft 0.21.0 on the web: its font list waits for a scan on a background
  thread, which the web build cannot start, and nothing put WordCraft's own fonts into that list
  (storytold/wordcraft#10441). The image therefore serves a patched 0.21.0 (W9): there the box
  lists WordCraft's built-in fonts and the bundled ones (*Bundled fonts*), each drawn in its own
  face, and *Add Font…* and *Load System Installed Fonts…* can be reached. PdfCraft (0.23.2) and
  PhotoCraft (0.24.6) use the same font list, and so will hang the same way where they show one.
  GridCraft and DeckCraft have their own.
- **Local fonts** (*Load System Installed Fonts*) work in Chrome and Edge only: Firefox and
  Safari have no Local Font Access API, and WordCraft then says so. In Chrome the frames now
  allow it (*What the editors may reach*) and the browser asks first; WordCraft reads at most
  500 faces or 256 MB, in alphabetical order (storytold/wordcraft#10441 asks for better). The
  bridge does not run `font.loadSystem` itself, as the browser asks only after a click.

## Upstream workarounds

Everything rave-office does only because an ArtCraft release lacks something, so each can go
when upstream fixes it. The same list (W1–W8) heads `bridge.html`; W5, W9 and W10 are in the
`Dockerfile`, W6 and W7 in `save-plan.mjs`, W8 in `font-feed.mjs`.

| | App | Works around | Where | Upstream |
|---|---|---|---|---|
| W1 | PdfCraft | Runs a command only on its next frame; an idle app draws none, so Save would wait forever | `bridge.html`, `run()`: a mouse move on its canvas while a command runs | not filed yet |
| W2 | GridCraft, DeckCraft, PdfCraft | Discord / community buttons drawn on the canvas, no setting to hide them | `link-guard.mjs`: links to `discord.gg`, `discord.com`, `discordapp.com` from the app frame are blocked (`window.open`, link clicks, `anchor.click()`, the frame's own navigation where the browser has the Navigation API); Rave shows a short note. Help, docs and the apps' pages still open | [storytold/pdfcraft#7624](https://github.com/storytold/pdfcraft/issues/7624) |
| W3 | WordCraft | Missing-fonts dialog on opening, Discord button | `bridge.html`, `wordPrefs()`: `fontDownloadNotice = false`, `showDiscord = false` in its `wordcraft/config.toml` (local storage) before it starts | settings exist; a host-mode flag would replace this |
| W4 | PhotoCraft | No `?host=parent` bridge, no command API, no dirty signal | `bridge.html`, `photo*()`: keys bound in its preferences, the file picker and the Quick Export download link; Rave labels it experimental | [storytold/photocraft#9593](https://github.com/storytold/photocraft/issues/9593), [#6450](https://github.com/storytold/photocraft/issues/6450) |
| W5 | PhotoCraft | Release zip misses `app/snippets/`, the app never starts | `Dockerfile`: copies `snippets/` into `app/` when missing | [storytold/photocraft#10017](https://github.com/storytold/photocraft/issues/10017), [#22387](https://github.com/storytold/photocraft/issues/22387) |
| W6 | GridCraft, DeckCraft | Save in host mode writes one format only (GridCraft `.xlsx`, DeckCraft `.deckcraft` for an imported `.ppt`), whatever was opened | `save-plan.mjs`: the bytes from `file.saveBytes { format }`, then Save with its file dropped (so the app counts the document saved); the app's own Save in the other format is saved again in the right one | not filed yet (a `format` for host Save, or Save keeping the opened format) |
| W7 | PhotoCraft | On the web File › Save always downloads `<name>.psd` (no save dialog, no command API) | `save-plan.mjs`, `bridge.html`: PSD and other layered pictures through File › Save (a key bound in its preferences), flat ones through Quick Export; Cmd+S on a layered one runs File › Save | [storytold/photocraft#6450](https://github.com/storytold/photocraft/issues/6450) |
| W8 | WordCraft, DeckCraft | On the web only built-in fonts, no way for a host to offer more | `font-feed.mjs`, `bridge.html` `addFonts()`, `Dockerfile`: the bundled fonts through `font.add` before the document opens (*Bundled fonts*) | a host font directory: not filed yet |
| W9 | WordCraft | 0.21.0's font box never gets past *Loading fonts…* on the web: the font list waits for a scan on a thread the web build cannot start, and nothing put WordCraft's own fonts into that list | `Dockerfile`, `WORDCRAFT_WEB`: the web build comes from the release [`rave-0.21.0-fonts1`](https://github.com/henrikekblad/wordcraft/releases/tag/rave-0.21.0-fonts1) of the fork henrikekblad/wordcraft, which is v0.21.0 with the two fixes below, built with the official release's inputs (craft-fonts, craft-i18n, trunk 0.21.14); pinned by sha256 alone, as it has no ArtCraft signature, and served as `/wordcraft/0.21.0-fonts1/`. The CLI stays the signed 0.21.0 | [storytold/wordcraft#10441](https://github.com/storytold/wordcraft/issues/10441); fixes [storytold/wordcraft#8611](https://github.com/storytold/wordcraft/pull/8611) and [storytold/craft-libs#9143](https://github.com/storytold/craft-libs/pull/9143). **Switch back** to the signed zip (delete `WORDCRAFT_WEB` and its branch in the `Dockerfile`) once a WordCraft release has both |
| W10 | GridCraft | 0.20.0 counts cells that only carry formatting (a font, a number format, an alignment, as whole-column formatting leaves them) towards a sheet's print range, so printing every sheet for a preview made hundreds of blank pages | `Dockerfile`, `GRIDCRAFT_CLI`: `gridcraft-cli` comes from the release [`rave-0.20.0-printrange1`](https://github.com/henrikekblad/gridcraft/releases/tag/rave-0.20.0-printrange1) of the fork henrikekblad/gridcraft, which is GridCraft `main` 0a714912 (the 2026-12-15 nightly) with the fix below, built by the fork's Actions (branch `rave-printrange1`, `.github/workflows/rave-cli.yml`) on Ubuntu 22.04 with the official Linux job's craft-fonts pin; pinned by sha256 alone (`GRIDCRAFT_CLI_AMD64` / `_ARM64`), as it has no ArtCraft signature. The editors' GridCraft stays the signed 0.20.0 | [storytold/gridcraft#3367](https://github.com/storytold/gridcraft/issues/3367); fix [storytold/gridcraft#5445](https://github.com/storytold/gridcraft/pull/5445). **Switch back** to the signed release's CLI (fetch `gridcraft` with the others, delete `GRIDCRAFT_CLI` and its lines in the `Dockerfile`) once a GridCraft release has #5445 |

The scan for W2 (strings in the five web builds, 0.21.0/0.20.0/0.20.0/0.23.2/0.24.6) found
`discord.gg/artcraft` as the only community link; the other links are the apps' pages on
getartcraft.com, GitHub and documentation, which stay open. Re-check on each upgrade.

## Upgrading ArtCraft

Raise the versions only on Rave's release cadence, after the open/edit/save round trip passes
for each app (generic test documents only, never real ones in git).

1. For each app, read the release's `SHA256SUMS.txt` and check its signature
   (`gpg --verify SHA256SUMS.txt.asc SHA256SUMS.txt` with `release-signing-key.asc`, fingerprint
   `2B76741B414AAD6CD33E631213A005C0B9D7C3ED`; if the key changes, find out why before taking
   the new fingerprint).
2. In the `Dockerfile`, set `WORDCRAFT=v<tag>:<version>:<sha256 of <app>-web-<version>.zip>` (and
   the others), and `WORDCRAFT_CLI_AMD64` / `_ARM64`, `DECKCRAFT_CLI_AMD64` / `_ARM64` to the sums
   of `<app>-<version>-linux-x86_64.tar.gz` / `-linux-aarch64.tar.gz` of the same releases. The
   build fails on any mismatch, a bad signature or another key.
3. Check the known issues above against the new release (PhotoCraft's snippets copy is skipped
   when the zip has it; the bridge's settings commands are per app in `bridge.html`). While W9
   is in place, a new `WORDCRAFT` pin needs a new patched build too (the fork's
   `.github/workflows/rave-web-zip.yml`), or `WORDCRAFT_WEB` deleted if the release has the fix.
   The same for W10: if the new GridCraft release has storytold/gridcraft#5445, take its CLI
   (`GRIDCRAFT_CLI` deleted); if not, keep the fork's build (it does not follow `GRIDCRAFT`).
4. Check [`formats.json`](formats.json) against the new code (the files under `sources`: what
   each app opens, what its host Save sends back, what `file.saveBytes` writes), set `reviewed`
   to the new versions and run `node deploy/office/gen-formats.mjs`. Until then the frontend
   tests fail.
5. Build, open and save a `.docx`, `.odt`, `.xlsx`, `.csv`, `.pptx`, `.ppt`, `.pdf`, a `.png`
   and a layered `.psd` from Files with the browser's developer tools open (no
   `Content-Security-Policy` errors, *What the editors may reach*), and compare a `.docx`, an `.odt`, an `.rtf` and a `.pptx` preview with Gotenberg's, and an `.xlsx` with several sheets, a print area and
   whole-column formatting (page count close to LibreOffice's, no blank pages).

The versions are written into `bridge.html` at build time, so browsers load the new apps at
new URLs and never mix cached files of two releases.

## All-in-one image and other installs

Only the Docker stack has the editors built in (`compose.editors.yml`). They are not in
the all-in-one image, the CasaOS and umbrelOS apps or the LXC install yet: the editors need an
origin of their own (a second published port or host name), which those setups would have to
expose and proxy. Run this image beside the all-in-one container as above, with
`OFFICE_EDITOR_URL` set on Rave. The converter is in the all-in-one image and the LXC install since 0.19 (both
variants of the image): its `Dockerfile` copies `rave-office-convert` and `/opt/artcraft/bin` from this
image of the same release and runs it on 127.0.0.1 as Rave's `OFFICE_CLI_URL`
([deploy/aio/README.md](../aio/README.md#office-previews)).
