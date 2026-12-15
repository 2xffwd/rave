# rave-office: document editors and Word/PowerPoint previews (beta)

An optional image for Rave's **Files** ([#79](https://github.com/henrikekblad/rave/issues/79)):

- **Editors.** nginx serving [ArtCraft](https://github.com/storytold)'s web apps (WordCraft,
  GridCraft, DeckCraft, PdfCraft, PhotoCraft) and Rave's `bridge.html`. Rave frames the bridge
  page from this image's own origin (`OFFICE_EDITOR_URL`) and sends it the bytes of the one file
  being edited; what comes back is saved as a new version. The editors' pages cannot use Rave's
  session (Rave refuses them its WebSocket, and its API answers them nothing they can read or
  change), only Rave's origin (`RAVE_ORIGIN`) may
  frame them, and they can reach nothing but their own origin (see *What the editors may reach*).
- **Converter.** `rave-office-convert`, a small HTTP server that turns `.doc`, `.docx`, `.odt`,
  `.rtf`, `.ppt` and `.pptx` into PDF with ArtCraft's `wordcraft-cli` (Word, OpenDocument text,
  RTF) and `deckcraft-cli` (PowerPoint). It answers Gotenberg's LibreOffice route, so Rave's
  office previews use it with `OFFICE_CLI_URL` (5–20× faster than LibreOffice on the files
  tried); spreadsheets and `.odp` stay on Gotenberg (`OFFICE_CONVERTER_URL`), which also takes
  over when the CLIs fail.

Both roles are the same image: the default command is the editors' nginx on port 8080,
`convert` runs the converter on port 3000.

```
 browser ── Rave page ── iframe ──▶ office:8080/bridge.html ── iframe ──▶ /<app>/<version>/ (same origin)
                 postMessage: ready, open {name, bytes, readOnly}, dirty, save {bytes}, saved {etag}, conflict
 Rave server ── POST /forms/libreoffice/convert ──▶ office-convert:3000 ──▶ wordcraft-cli / deckcraft-cli
```

## Running it

With the Docker stack: [`deploy/stack/compose.editors.yml`](../stack/compose.editors.yml)
(README, *Document editors*). It needs a second host name for the editors (`RAVE_OFFICE_DOMAIN`),
best under the same domain as Rave's (`office.example.com` beside `mail.example.com`), and Files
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
| `CONVERT_PORT` | `3000` | The converter's port. |
| `CONVERT_MAX_MB` | `30` | Largest file the converter takes (keep it above Rave's `OFFICE_PREVIEW_MAX_MB`, 25). |
| `CONVERT_TIMEOUT_SECS` | `60` | Time per conversion; then the CLI and its process group are killed (504). |
| `CONVERT_CONCURRENCY` | `2` | Conversions at a time; more get 503 at once (Rave then asks Gotenberg, if it has one). |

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
  posts the app's saved document back. Exports from inside an app (PDF, PNG, another format)
  stay plain downloads in the browser.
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

When upgrading ArtCraft, open each app once in a browser with the developer tools open and look
for `Content-Security-Policy` errors (below).

## Caching and size

Each app is served under `/<app>/<version>/` from one pinned, verified release, so those URLs
never change content: `Cache-Control: public, max-age=31536000, immutable`. `bridge.html` and
the apps' entry pages are `no-cache`. The `.wasm` and `.js` files are stored gzipped only and
served with `gzip_static` (and `gunzip` for a client that does not take gzip).

| | Download (gzipped) | Unpacked |
|---|---|---|
| WordCraft 0.21.0 | 44 MB | 127 MB wasm |
| GridCraft 0.20.0 | 14 MB | 39 MB |
| DeckCraft 0.20.0 | 14 MB | 39 MB |
| PdfCraft 0.23.2 | 37 MB | |
| PhotoCraft 0.24.6 | 35 MB (comes gzipped, in parts) | 86 MB |
| `wordcraft-cli` + `deckcraft-cli` (in the image) | | 76 + 62 MB |

The image is about 470 MB (Debian trixie-slim, nginx, fonts, 159 MB of web apps, 138 MB of
CLIs). The CLIs read fonts from `/usr/share/fonts`: the image has DejaVu, Liberation (Arial,
Times New Roman, Courier New metrics), Carlito (Calibri) and Caladea (Cambria).

## Known issues (beta)

- **PhotoCraft** has no host bridge or command API yet (storytold/photocraft#9593, #6450): the
  bridge drives it through its preferences (spare keys bound to Open, Quick Export and the
  interface brightness), its file picker and its download link. It sends no "unsaved changes"
  signal, so Rave labels picture editing *experimental* and asks before closing. Its release
  zip misses `app/snippets/` (storytold/photocraft#10017, #22387); the Dockerfile copies it.
  PNG, JPEG and WebP go back in their own format (JPEG/WebP re-encoded in the browser), GIF and
  HEIC as PNG. At phone width it keeps its desktop layout.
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
- **GridCraft** printing counts style-only empty cells into the print range (storytold/gridcraft
  #3367), which is why spreadsheet previews stay on Gotenberg.
- The ArtCraft CLIs miss headers/footers, text boxes, notes and all sheets but the first in
  their *text* output, so search keeps using Tika.

## Upstream workarounds

Everything rave-office does only because an ArtCraft release lacks something, so each can go
when upstream fixes it. The same list (W1–W4) heads `bridge.html`; W5 is in the `Dockerfile`.

| | App | Works around | Where | Upstream |
|---|---|---|---|---|
| W1 | PdfCraft | Runs a command only on its next frame; an idle app draws none, so Save would wait forever | `bridge.html`, `run()`: a mouse move on its canvas while a command runs | not filed yet |
| W2 | GridCraft, DeckCraft, PdfCraft | Discord / community buttons drawn on the canvas, no setting to hide them | `link-guard.mjs`: links to `discord.gg`, `discord.com`, `discordapp.com` from the app frame are blocked (`window.open`, link clicks, `anchor.click()`, the frame's own navigation where the browser has the Navigation API); Rave shows a short note. Help, docs and the apps' pages still open | [storytold/pdfcraft#7624](https://github.com/storytold/pdfcraft/issues/7624) |
| W3 | WordCraft | Missing-fonts dialog on opening, Discord button | `bridge.html`, `wordPrefs()`: `fontDownloadNotice = false`, `showDiscord = false` in its `wordcraft/config.toml` (local storage) before it starts | settings exist; a host-mode flag would replace this |
| W4 | PhotoCraft | No `?host=parent` bridge, no command API, no dirty signal | `bridge.html`, `photo*()`: keys bound in its preferences, the file picker and the Quick Export download link; Rave labels it experimental | [storytold/photocraft#9593](https://github.com/storytold/photocraft/issues/9593), [#6450](https://github.com/storytold/photocraft/issues/6450) |
| W5 | PhotoCraft | Release zip misses `app/snippets/`, the app never starts | `Dockerfile`: copies `snippets/` into `app/` when missing | [storytold/photocraft#10017](https://github.com/storytold/photocraft/issues/10017), [#22387](https://github.com/storytold/photocraft/issues/22387) |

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
   when the zip has it; the bridge's settings commands are per app in `bridge.html`).
4. Build, open and save a `.docx`, `.xlsx`, `.pptx`, `.pdf` and a picture from Files with the
   browser's developer tools open (no `Content-Security-Policy` errors, *What the editors may
   reach*), and compare a `.docx`, an `.odt`, an `.rtf` and a `.pptx` preview with Gotenberg's.

The versions are written into `bridge.html` at build time, so browsers load the new apps at
new URLs and never mix cached files of two releases.

## All-in-one image

Not in `rave-aio:full` yet: the editors need an origin of their own (a second published port or
host name), which the single-container setups (Unraid, TrueNAS, CasaOS, Synology) would have to
expose and proxy. Run this image beside the all-in-one container as above (both roles), with
`OFFICE_EDITOR_URL` and `OFFICE_CLI_URL` set on Rave. Folding the converter into `:full` (it is
one static binary plus the two CLIs, ~140 MB) is a follow-up.
