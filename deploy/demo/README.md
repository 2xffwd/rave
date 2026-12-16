# Rave public demo

A demo where anyone can try Rave with a made-up mailbox and made-up chats: no sign-up, no
typing, nothing real. It runs Rave with `DEMO_MODE=true` (see [docs/configuration.md](../../docs/configuration.md#public-demo-demo_mode))
next to a Dovecot that holds one generated mailbox and a chat server of its own with generated
conversations, puts everything back every hour, and is built for visitors who will try to
abuse it.

```
 visitor ──HTTPS──▶ Traefik ──(rave-demo-proxy, internal)──▶ rave ──(demo, internal)──▶ dovecot
 docs page          │                                          DEMO_MODE    IMAP 143        Maildir (seed)
 (iframe)           │                                          sink ──LMTP 24──▶ (demo domain only)
                    │                                          │
                    │                                          └──(rave-demo-chat, internal)──▶ matrix
                    │                                               client API 8008              Continuwuity (seed)
                    └──(rave-demo-office-proxy, internal)──▶ office   static editors (read-only), optional
```

- **rave**: `DEMO_MODE=true`. The start page signs in to the shared account by itself
  (`POST /api/auth/demo`); `/demo` leads there too. Only a fixed list of changes is let through
  (reading, flagging, moving, deleting, drafts, sending, search, folders, tags, contacts,
  templates, filters, calendar, tasks and boards, settings, arranging the example files); uploads, imports, saves from the editors, other accounts, other servers and
  account changes are refused with 403 `DEMO_MODE`. Chat works in the seeded rooms;
  see [Chat](#chat). Files has example documents, pictures, a receipt photo and a scanned
  letter to search inside, and a layered Photoshop file; see [Files in the demo](#files-in-the-demo).
- **dovecot**: IMAP for Rave and LMTP for the demo's "sent" mail, nothing else (no ManageSieve,
  no doveadm API, no IMAPS). The one user is written to a tmpfs at start.
- **matrix**: [Continuwuity](https://continuwuity.org), the chat server of
  `deploy/stack`'s chat profile, with the made-up chats. Not federated, no bridges, no port,
  reached by Rave only. **chat-init** (the stack's `chat/init.sh`, `CHAT_BRIDGES=none`) writes
  its config and secrets into the state before it starts.
- **tika** (optional, `--profile tika` and `TIKA_URL=http://tika:9998`): a second reader of
  attachment text. Off by default and rarely useful: Rave reads PDF, Office and OpenDocument
  attachments itself, and Tika needs ~1 GB.
- **office** (optional, `compose.editors.yml`): rave-office's editors (static nginx) on a host
  name of their own, so *Edit* opens the example files read-only; see [Editors](#editors).
- No Gotenberg at runtime, no SMTP server, no image proxy. Office attachments are still previewed:
  `demo.sh seed` converts them once and Rave serves those PDFs from its cache only
  (`OFFICE_PREVIEW_CACHE_ONLY`, see [Office previews](#office-previews)).

**Nothing leaves.** Rave never uses SMTP in demo mode: a message "sent" is delivered over LMTP
to recipients in the demo login's own domain (so writing to `alex@example.com` lands in the
inbox, from the demo identity, marked `[Demo visitor]`, as plain text) and dropped for everyone
else; Rave files the usual copy in Sent. Filters cannot forward (a forward would come back
into the same inbox and loop). Chat messages stay on the demo's own homeserver, which is not
federated and has no bridges. All three networks are
`internal: true` (no gateway), so no container can reach the internet even if something tried.

## Files

| File | What |
|---|---|
| `compose.yml` | The services, with memory, CPU and process limits, read-only root filesystems and no published ports. |
| `compose.local.yml` | For a workstation: publishes Rave on `127.0.0.1:3011` (adds an ordinary bridge network; see the file). |
| `compose.editors.yml` | Optional: the read-only document editors (rave-office's `office`) on a host name of their own, and `OFFICE_EDITOR_URL` for Rave; see [Editors](#editors). |
| `compose.editors-local.yml` | For a workstation, with the two above: publishes the editors on `127.0.0.1:3012`. |
| `dovecot/` | The demo's Dovecot configuration and start script. |
| `seed/generate.py` | Makes the mailbox: ~2000 messages over three years (threads, newsletters, receipts with small generated PDF/DOCX/XLSX attachments, invitations, junk, drafts), 40 contacts and 40 calendar events. The PDFs are drawn with vector shapes and the PDF base fonts (2–7 KB each): invoices and receipts with a header band, addresses, an itemised table with VAT and totals and payment details, hosting invoices with a second page of usage as a bar chart, e-tickets, and 4–6 page A5 print proofs with crop marks. The newest mail includes 20 HTML messages of the usual shapes (newsletters, an order confirmation, shipping updates with a progress bar, an event invitation, a password reset and a security alert, a product update, a dark marketing mail and one with its own dark mode, a code-review thread from a shared notification address, flight, hotel, train and table bookings), and the meeting invitations are HTML too; their images are inline (`cid:`) PNGs drawn by the script, so nothing is fetched from elsewhere. Python standard library only; the same `--seed` and `--end-date` give byte-identical output. Only made-up people and reserved domains (`example.com/org/net`, `*.example`). Most inbox mail is addressed to two example connected accounts (see [Connected accounts](#connected-accounts)), listed in `accounts.json`. Tags are IMAP keywords on the messages, as another mail program would set them (Clients/Copperleaf, Clients/Harbor & Finch, Clients/Quillmark on client mail, Personal on friends' and family's mail, Follow up on a few recent unanswered client messages), listed with their names and colours in `tags.json`. Example files for Files (studio documents, two projects, a PDF and pictures, a photographed receipt, a scanned letter without a text layer and a layered Photoshop file; see [Files in the demo](#files-in-the-demo)) in `files/`, listed with their tags in `files.json`, and the chat's Word document in `chat-files/`. |
| `seed/assets/` | `receipt.png` and `scan-page.png`, pictures of text for OCR, drawn once by `make_assets.py` (Pillow and the Liberation fonts; only needed to change them), so seeding needs the standard library only. |
| `seed/seed_api.py` | Signs in through the API (the first sign-in, which also adds the example connected accounts), adds the contacts and events, the task lists and two example boards (see [docs/tasks.md](../../docs/tasks.md#in-the-demo)), names the identity, turns chat on for the demo login and runs `chat_seed.py` (with `--chat-hs`), waits until Rave lists the chats and has synced and indexed the mailbox, then gives the tags Rave made from the keywords their names and colours from `tags.json`, and uploads the example files with their folders and tags (`files.json`; Files are on in the demo, `FILES_ENABLED`, and `demo.sh seed` sets `DEMO_SEEDING` so these uploads pass the demo's guard, which refuses visitors' uploads). With `--warm`, a second pass after the previews: waits until Files has read the text of every example file (OCR included) and asks once for every thumbnail, so the snapshot keeps them. |
| `seed/warm_previews.py` | Converts every office attachment of the seed mailbox, every office document among the example files and the chat's document with the seed-time Gotenberg and writes the PDFs into the demo user's preview cache under Rave's keys. |
| `seed/chat_seed.py` | Made-up chats for the demo user on a homeserver without real bridges; `seed_api.py` runs it for the demo, and it works on a deploy/stack chat profile too. See [Chat data](#chat-data). |
| `seed/drip.py` | Between the resets, a new chat message (now and then a short exchange, a reaction or a thread reply) or a new mail every few minutes; `demo.sh drip` runs it. See [Drip](#drip). |
| `demo.sh` | `setup` (once, as root: the state's own disk image), `seed`, `reset`, `guard`, `drip`, `up`, `down`. `seed`, `reset`, `guard`, `drip` and `up` hold a lock, so they never overlap; every start is followed by a check that Rave reports `demo` in `/api/health` (else Rave is stopped). |
| `systemd/` | Timers: reset every hour on the hour, disk guard every 5 minutes at :02, :07, ..., the drip's tick every minute. |
| `test/iframe.html` | A local page that frames the demo twice (phone and desktop), as the docs site will. |

## Connected accounts

The inbox shows Rave's per-account inbox: under *Inbox*, the demo login's own address and each
connected account that delivers into it, with their unread counts. The seed has two made-up
accounts (for the default `DEMO_USER` and `DEMO_NAME`):

| Account | Address | Shown as | How its mail is recognised |
|---|---|---|---|
| Gmail | `alex.morgan@gmail.example` (from `DEMO_NAME`) | Google icon (`auth` = `google`, host `imap.gmail.example`) | `Delivered-To` (as Gmail's forwarding leaves it) and `To` |
| Lumen & Pine | `alex@lumenpine.example` (the studio's domain, `DEMO_USER`'s local part) | generic icon (password login, host `imap.lumenpine.example`) | `X-Rave-Fetched-From` on the last 60 days (as if Rave fetched it), `To`/`Cc` only on older mail |

`generate.py` addresses work mail (colleagues, clients, vendors, the studio's tools) to the work
address and personal mail (friends, family, the dentist, travel) to the Gmail-style one, in every
folder, so threads and sent mail stay consistent; newsletters, shops, billing, sign-in notices and
junk stay on `DEMO_USER`. Which mail goes where is decided from the people and domains, not from
the random generator, so the rest of the mailbox is the same as without accounts.

The accounts cannot be added through the API in `DEMO_MODE`. Instead `demo.sh seed` passes
`accounts.json` to Rave as `DEMO_ACCOUNTS` (`name|address|auth|host`, `;` between accounts) for the
seed's start only, and Rave adds them at the demo login's **first** sign-in (`seed_api.py`'s), each
with an identity of its address. The snapshot keeps them; the running demo starts without
`DEMO_ACCOUNTS`, and a later sign-in never adds any.

They never connect anywhere: other accounts are off in `DEMO_MODE` (no fetching, IDLE, OAuth or
token refresh is ever started), the accounts are stored switched off and without a password or
token, and the demo's networks have no way out. Settings → Accounts lists them read-only (the
list is the one `fetch-accounts` read the demo lets through), marked *Demo account* rather than
*Off* (their mail is in the inbox, so *Off* made the merged inbox look fake), with a line that
their mail is already in the demo and the demo doesn't connect to real servers, and the sign-in
and remove buttons locked. The address table names them as `Gmail (demo account)`.

## Resources

Measured locally (x86-64, seed of 2000 messages, one signed-in browser plus 23 searches at once):

| Service | Limit | Idle | Under that load |
|---|---|---|---|
| rave | 512 MB (no swap), 1 CPU, 256 pids, no capabilities | ~10 MB (~50 MB with chat) | ~20–30 MB (a search takes ~0.1 s); with chat ~135 MB |
| dovecot | 192 MB (no swap), 0.5 CPU, 128 pids, a few capabilities | ~12 MB | ~15 MB (seeding ~20 MB) |
| matrix (Continuwuity) | 256 MB (no swap), 0.5 CPU, 128 pids, no capabilities | ~80 MB | ~120 MB |
| office (optional, [Editors](#editors)) | 64 MB (no swap), 0.5 CPU, 32 pids, no capabilities | ~19 MB | ~22 MB |
| chat-init | 32 MB, no network; runs for a second before the homeserver | | |
| tika (optional) | 1 GB, 1 CPU | ~300 MB | |

The chat figures were measured on x86-64 (8 cores) with 25 visitors at once, each opening all 15
chats three times, fetching their pictures, searching and sending three messages (4.5 s in all;
Rave peaked at ~90 % of a CPU, the homeserver at ~20 %). Without chat Rave stays far below
384 MB; with it keep 512 MB. On a 2-vCPU ARM host the whole demo stays within 1 GB of limits
(Rave 512 MB, Dovecot 192 MB, homeserver 256 MB, editors 64 MB) and uses about 150 MB idle.
Dovecot's limit came down from 256 MB to make room for the editors: it never used more than
20 MB, seeding included.

**Workers.** Rave runs OCR, the text of PDFs, the thumbnails and previews of PDF, HEIC and PSD
files and video frames in worker processes inside its own container, so they count against
`RAVE_MEMORY`. Each worker gets `OCR_MEMORY_MB` of address space (`DEMO_OCR_MEMORY_MB`,
default 256 here; Rave's own default of 1024 is more than the whole container), one OCR runs at
a time (`OCR_CONCURRENCY=1`), and Rave caps the thumbnail and PDF-text workers at two each. On
top of that every worker is the kernel's first choice when the container runs out of memory
(`oom_score_adj` 1000): a worker is ended (and its file fails) before the server. In practice the
seed's files are small and the seed reads every file and makes every thumbnail before the
snapshot, so the running demo almost never starts a worker:

| Measured in CT tests (x86-64, `OCR_MEMORY_MB=256`) | Rave's container (`memory.peak`) | Workers |
|---|---|---|
| `demo.sh seed`: first sync and index of 2000 messages, chat seed, Files' OCR, 168 thumbnails | 294–307 MB (the server itself ~275 MB: the first index) | one at a time, ≤ 33 MB resident (OCR of the scan) |
| 25 visitors at once in grid view (Files, Mail attachments, Chat files), previews, search | 39 MB | none (all from the snapshot) |
| The same with the thumbnail caches deleted (every tile made again) | 46 MB | ≤ 20 MB resident |

So 512 MB stays: the seed's first indexing is what needs it, with room to spare. Squeezed on
purpose, the running demo took 40 visitors at once with the thumbnail caches deleted without any
OOM down to `RAVE_MEMORY=72m`; at 48 MB the server itself no longer fits (the kernel ends it and
Docker starts it again).

The state (Maildir, Rave's database, search index and chat store, the homeserver's database)
is about 33 MB (the example files, their thumbnails and the preview cache included); the snapshot is a second copy. It lives on its own fixed-size disk image (`sudo ./demo.sh setup`, 3 GB by default), so a
demo that fills up breaks only the demo, never the host. Between resets the growth is bounded by
Rave's caps (body sizes, text fields, rows per table, rates per client and overall), Dovecot's
quota (200 MB, 5000 messages) and `./demo.sh guard` (state over `DEMO_MAX_STATE_MB`, default
1024, or less than `DEMO_MIN_FREE_MB`, default 512, free on the image). If the image is still
short of space right after a guard reset, something else fills it: the guard then alerts
(`DEMO_NTFY_URL`, optional, at most hourly) and backs off for `DEMO_GUARD_BACKOFF` seconds
(1800) instead of resetting in a loop. Seeding takes about three minutes. Keep Rave at 512 MB:
seeding peaks at about 300 MB.

## Office previews

Visitors see Word and Excel attachments, the example files' documents and the chat's Word
document as PDFs, and Files shows their first pages as thumbnails, without a converter running:
Rave has `OFFICE_PREVIEW_CACHE_ONLY=true` (set in `compose.yml` from `DEMO_OFFICE_PREVIEWS`,
default `true`) and serves only what is in the demo user's preview cache, which the previews of
mail attachments, of Files and of chat files and Files' Office thumbnails all read (the key is
the document's bytes, `sha256(ext NUL bytes)`). `demo.sh seed` fills it: after `seed_api.py`,
with Rave still running (the cache is plain files), it starts the `gotenberg` service
(`--profile seed`, `gotenberg/gotenberg:9.12.0-libreoffice`, the hardening of
`deploy/stack/compose.office.yml`) on an internal network of its own, runs
`seed/warm_previews.py` there against the generated Maildir, `files/` and `chat-files/`
(34 distinct documents, under a minute), then removes the container and the network.
`seed_api.py --warm` then asks for every thumbnail once (Files and Mail attachments), so they are
made from the cache and kept. The snapshot taken next holds the cache and the thumbnails, so
every reset restores them. A cache-only Rave never adds or
ages out cached PDFs (the snapshot keeps its seed-time file times), and an attachment that is
not in the cache, such as one in mail a visitor sent, gets the download fallback. Rave itself
never contacts a converter in `DEMO_MODE`.

`DEMO_OFFICE_PREVIEWS=false` skips the conversion and turns the previews off. Seeding then needs
no Gotenberg image; with previews on it pulls `GOTENBERG_IMAGE` (about 840 MB) once.

*Why not rave-office's converter?* `office-convert` (the rave-office image, ~470 MB, which the
editors' host pulls anyway) converts only Word, OpenDocument text, RTF and PowerPoint files.
The seed has spreadsheets too (the Excel attachments and three `.xlsx` among the example files),
which only Gotenberg converts, so seeding would still need Gotenberg; and the cache key does not
depend on the converter, so mixing them would gain nothing but a second service to start.

## Files in the demo

Files is on (`FILES_ENABLED`) with 13 example files in `Studio`, `Projects` and `Personal`,
uploaded by the seed with their folders and tags:

- **Office documents and PDFs** with thumbnails and previews from the cache (see
  [Office previews](#office-previews)).
- **Search inside files.** `Personal/Receipts/Bramble Bakery receipt.png` is a photographed till
  receipt and `Studio/Scans/Storage agreement (scan).pdf` a scanned letter whose page is only a
  picture (no text layer); Rave's built-in OCR reads both while seeding. Searching Files for
  *cardamom* finds the receipt, *mezzanine* the scan (and *pines* the brand guidelines, by their
  text). The pictures of text come from `seed/assets/` (see [Files](#files)).
- **A layered Photoshop file**, `Projects/Website/Poster draft.psd` (five layers, one hidden,
  with its composite as "Maximize compatibility" saves it), written by `generate.py` with the
  standard library: its thumbnail and preview come from the composite, and the editors open its
  layers. Rave does not read text out of PSD files, so search finds it by its name only.
- **Mail attachments** and **Chat files** list the mailbox's attachments and the chat's
  pictures, PDF and Word document, with thumbnails (the seed makes the mail ones; the chat's
  come from the homeserver) and previews.
- **Import** (Google Drive, Takeout archives) says it is off in the demo: the dialog shows a
  note, the Takeout button is locked with the usual demo note, and nothing is asked of Google;
  the server refuses every import route anyway.

Visitors can arrange the files (folders, rename, move, tags, trash and restore, versions), but
not upload, save, make new documents or import.

## Editors

With `compose.editors.yml`, *Edit* opens the example files and attachments in ArtCraft's
editors (WordCraft, GridCraft, DeckCraft, PdfCraft, PhotoCraft), **read-only** (the seed has
no presentation, so DeckCraft does not come up in the demo):

- The web passes `readOnly` to the editors' bridge, shows no Save button, never autosaves, and
  says above the editor that this is a read-only demo where nothing is saved. Opening works as in
  any Rave.
- The upstream apps ignore `readOnly` (deploy/office/README.md), so a visitor can still type
  and press the app's own Save. The bridge drops that save, and Rave's demo guard refuses every
  route that would keep it whatever sends it: new versions (`PUT /api/files/{id}/content`, the
  Save and autosave), new documents (`POST /api/files/new`), uploads (`POST /api/files`, *Save
  as* beside the original), picture edits, *Save to Files* of attachments and chat files.
- `office` is rave-office's editors role only: static nginx (`ghcr.io/henrikekblad/rave-office`
  of the same release, pinned by digest in `RAVE_OFFICE_IMAGE`), read-only, no capabilities,
  64 MB. No converter: the demo's previews come from the seed's cache. Nothing in Rave connects
  to it; only the browser does, through Traefik, on a network of its own (`rave-demo-office-proxy`,
  internal, defined by Traefik's compose file like `rave-demo-proxy`), so the demo's proxy network
  still has only Traefik and Rave on it.
- **The editors' host name** is a second name for the same host, beside the demo's:
  `office.demo.rave.example.com` next to `demo.rave.example.com` (an A record to the demo
  host, not proxied by a CDN, so Traefik's Let's Encrypt challenge works). It must be another
  origin than the demo's: the editors run third-party WebAssembly on documents and must never
  share Rave's origin. Same site is fine (Rave refuses its WebSocket to the editors' origin, and
  the demo's cookies are host-only).
- The editors' `RAVE_ORIGIN` (who may frame them) is `DEMO_ORIGIN` plus `DEMO_FRAME_ANCESTORS`:
  `frame-ancestors` checks every ancestor, so the docs page that frames the demo must be allowed
  too.
- The first opening of an editor downloads it from the editors' host (WordCraft about 44 MB
  gzipped; the web asks first on phones); browsers keep it afterwards.

`.env` (with Traefik):

```sh
RAVE_OFFICE_IMAGE=ghcr.io/henrikekblad/rave-office@sha256:...   # the release's, pinned
DEMO_ORIGIN=https://demo.rave.example.com
DEMO_OFFICE_URL=https://office.demo.rave.example.com
DEMO_COMPOSE_EXTRA="-f compose.traefik.yml -f compose.editors.yml"
#DEMO_OFFICE_PROXY_NETWORK=rave-demo-office-proxy
```

Without `compose.editors.yml` the demo runs as before, without *Edit*.

## Chat

Chat shows 15 made-up conversations over the last week (see [Chat data](#chat-data)):
WhatsApp, Signal, Telegram and Slack rooms with their network badges, plain Matrix rooms, DMs
and groups, replies, a thread, reactions, edits, pictures, a PDF and a Word document (which
Files → Chat files lists with the pictures, previews included), some unread and one muted.
They live on the demo's own homeserver (`matrix`, Continuwuity), which has no bridges: the
rooms look as the mautrix bridges make them, but nothing connects to any network.

**What visitors can do** (in the seeded rooms; `WRITES` in `backend/src/demo.rs`): read
everything, search, write text messages (with formatting and mentions), reply, answer in
threads, edit and delete the demo login's own messages, forward a message to another seeded
room, react with an emoji or short text, mark rooms read or unread, save messages, and set a
room's notifications or snooze it. Messages, edits and forwards count against
`DEMO_CHAT_SENDS_PER_HOUR` (60 per client address, 600 over all), everything else against
`DEMO_WRITES_PER_MINUTE`; a request body is at most `DEMO_MAX_BODY_KB` and a message's text and
HTML at most 8 KB each. Visitors see each other's messages until the next reset, as with mail,
and share the read state: a room one visitor read (or wrote in) shows no unread count to the
next until the reset brings the seed's counts back.

**What is refused** (403 `DEMO_MODE`; the web shows the controls locked where it can):

| Refused | Why |
|---|---|
| Pictures, files, voice and video messages (`POST /api/chat/rooms/{id}/attachments`), and custom-emoji reactions (`mxc://` keys) | Uploads are refused in the whole demo. Pictures and voice would be served to every visitor until the reset and cannot be checked; a size cap would not change that, so they are refused rather than capped. The seed's own pictures, PDF and Word document can still be opened. |
| New chats: `POST /api/chat/direct` (the mention → DM route), joining and leaving rooms | No rooms with arbitrary Matrix IDs; leaving would take a room away from every visitor (and Rave keeps listing left rooms). The homeserver also refuses new rooms and accounts outside `demo.sh seed` (`allow_room_creation` and `allow_registration` off). |
| Turning chat off (`DELETE /api/chat/connect`), key recovery and verification | The chat is shared. |
| Every bridge route (`/api/chat/bridges/*`, reads too) | There are no bridges; network sign-ins would reach the networks. |
| An external Matrix account (every `/api/chat/connect/*` route but `internal`, reads too) | It signs in to another homeserver. `MATRIX_EXTERNAL` is `off` in `compose.yml`, and Rave refuses to start in `DEMO_MODE` with it on, with `MATRIX_ALLOWED_PRIVATE_HOSTS` set, or with a `MATRIX_MODE` other than `internal`. |
| Chat pictures from other homeservers (`GET /api/chat/avatar` with an `mxc://` URI not on `MATRIX_SERVER_NAME`) | Nothing may make the homeserver fetch from elsewhere. It is not federated anyway (`allow_federation = false`) and its network has no way out. |
| Agents (MCP, and so its `chat.send`) | MCP is off in the demo. |

The homeserver runs with federation, presence and URL previews off and small caches. Its
config comes from the stack's `chat/init.sh` (the same as `deploy/stack`'s chat profile) with
overrides as `CONTINUWUITY_*` variables in `compose.yml`.

**Seeding and reset.** `demo.sh seed` starts with an empty homeserver database
(`state/live/matrix`) and config (`state/live/chat-config`, `chat-secrets`; chat-init makes new
secrets), lets the homeserver accept accounts and rooms for the seed only
(`DEMO_CHAT_SEEDING=true`), and `seed_api.py` turns chat on for the demo login
(`@alex:chat.internal`) before `chat_seed.py` makes the rooms, so Rave receives every event
and counts the unread ones. The snapshot then holds the homeserver's database with Rave's
per-user chat store (`data/<user>/matrix`) from the same moment, both taken with the
containers stopped. `demo.sh reset` puts both back together: no leave-and-reseed, so no rooms
left over in Rave's list and the unread counts are those of the seed. The newest chat messages
are minutes to hours before the seed, so seed again now and then (weekly keeps "yesterday"
believable; the hourly reset does not move the dates).

## Drip

Without it the demo stands still between resets. The drip makes it feel used: every few
minutes something new arrives, so a visitor sees a message appear in an open channel, the
room's unread count and the Chat and Mail badges go up.

- **When.** `rave-demo-drip.timer` ticks every minute; `demo.sh drip --timer` acts every
  `DEMO_DRIP_INTERVAL` minutes (default 5, give or take a minute at random) and does nothing on
  the other ticks.
- **What.** About one run in `DEMO_DRIP_MAIL_EVERY` (default 5) delivers a mail; the others post
  in chat. Most chat runs post one message from one of the room's made-up people in `#dev`,
  `#general`, the WhatsApp family group or a DM (Priya, Nora, Rosa, Leo, Elin, Mateo, Hugo). In
  the channels and the group about a quarter of the runs are a short exchange of two or three
  messages a few seconds apart; about one run in seven is an emoji reaction to the newest
  message, and in `#dev` now and then a reply in the newest thread. The mail is one of a few short ones from the mail demo's senders (a newsletter,
  Greenbox's box, a Parcelway notice, the building, a colleague, a friend), addressed to the
  login or a connected account as `generate.py` routes the same sender. The lines are fixed in
  `drip.py`: only the demo's made-up people and example domains, nothing that names a date, and
  none repeats until most of the others have been used. Timestamps are "now".
- **Limits.** At most `DEMO_DRIP_MAX_PER_HOUR` posts (messages, reactions and mail; default 20)
  in any 60 minutes, and never twice in the same room within a minute. Visitors' own messages
  do not count.
- **Safety.** It takes demo.sh's lock with `try`: while a reset, seed or guard holds it, the run
  is skipped (and a reset waits a few seconds for a running drip). It also skips when Rave,
  Dovecot or the homeserver is not running, Rave is not routed as `.env` says (`seed` runs it
  with routing off), the homeserver is in seeding mode, Rave's health check is not `healthy`, or
  `/api/health` lacks `demo`. On any error it logs one line and exits 0. The work runs in a
  throwaway `SEED_PYTHON_IMAGE` container (read-only, no capabilities, 128 MB, 32 pids) on one
  internal network: the chat network for chat (homeserver and Rave), the demo network for mail
  (Dovecot's LMTP and Rave). Nothing else is reached.
- **How it posts.** Mail goes in over LMTP like the demo's own "sent" mail. Chat goes through an
  appservice of its own (`demodrip`, like `chat_seed.py`'s `demoseed`) that sends as the ghosts
  without back-dating. Its tokens are in `.run/drip/state.json` (mode 600, never printed) with the
  last hour's posts and the recently used lines; the snapshot does not know them, so the first
  chat run after each reset registers them again through the admin room with chat-config's
  `admin_password` (about a second). Everything the drip posted is gone at the next reset.

Settings in `.env`:

```sh
#DEMO_DRIP=on                 # off: the timer does nothing (./demo.sh drip still runs once)
#DEMO_DRIP_INTERVAL=5         # minutes between runs, give or take one
#DEMO_DRIP_MAX_PER_HOUR=20    # posts in any 60 minutes
#DEMO_DRIP_MAIL_EVERY=5       # about one run in this many is a mail
```

`./demo.sh drip` runs once by hand (ignoring `DEMO_DRIP` and the interval, but not the lock,
the checks or the cap). To turn it off, set `DEMO_DRIP=off`, or
`sudo systemctl disable --now rave-demo-drip.timer`. The timer's unit logs only the drip's own
lines (`journalctl -u rave-demo-drip`), not systemd's start and stop lines every minute.

## Deploying behind Traefik

### 1. The image

Build the image elsewhere (a workstation or CI) and load it on the server; the server needs no
toolchain and no registry access, and a `latest` tag can never swap the image under the demo:

```sh
# on the build machine, from the repository root (an ARM server: --platform linux/arm64)
docker buildx build --platform linux/arm64 -t rave:demo --load .
docker save rave:demo | gzip | ssh server 'gunzip | docker load'
# on the server: pin the image by its ID
docker image inspect --format '{{.Id}}' rave:demo     # sha256:...
```

and put that ID in `.env` as `RAVE_IMAGE=sha256:...` (an image from a registry: `repo@sha256:...`).
`compose.yml` has no default image, and `demo.sh` warns about one that is not pinned. Under QEMU
emulation an ARM build takes long; CI's `ghcr.io/henrikekblad/rave` is built natively for both
`linux/amd64` and `linux/arm64` once it has `DEMO_MODE`. Dovecot (`dovecot/dovecot:2.4.5-root`)
is published for both.

### 2. The host

```sh
sudo useradd --system --create-home --shell /usr/sbin/nologin --groups docker rave-demo
sudo git clone https://github.com/henrikekblad/rave.git /srv/rave
sudo chown -R rave-demo /srv/rave/deploy/demo
cd /srv/rave/deploy/demo
sudo -u rave-demo cp .env.example .env && sudoedit .env   # RAVE_IMAGE, DEMO_FRAME_ANCESTORS, ...
sudo DEMO_OWNER=rave-demo ./demo.sh setup                # the state's own 3 GB disk image
```

`setup` makes `/var/lib/rave-demo/state.img` (`DEMO_STATE_IMAGE`, size `DEMO_STATE_IMAGE_GB`),
formats it ext4, adds it to `/etc/fstab` as a loop mount of `DEMO_STATE` with
`nodev,nosuid,noexec` and mounts it. Membership of the `docker` group is equivalent to root on
the host: give `rave-demo` no password, no SSH key and no login shell; it exists only for the
timers.

Recommended `.env` (besides `RAVE_IMAGE`):

```sh
DEMO_COOKIE_SAMESITE=strict                       # the docs page is on the same site
DEMO_FRAME_ANCESTORS=https://rave.example.com     # the docs site that frames the demo
DEMO_HOME_URL=https://rave.example.com/           # "About Rave" in the demo's banner
RAVE_MEMORY=512m
DEMO_TRAEFIK=true                                 # routing on (seed turns it off while seeding)
DEMO_COMPOSE_EXTRA="-f compose.traefik.yml"
#DEMO_NTFY_URL=https://ntfy.example.com/rave-demo # guard alerts
```

Optionally limit connections per client before they reach Traefik (Traefik published on 443 by
Docker; on the host network use `INPUT` instead of `DOCKER-USER`). Other services behind the same
Traefik that keep a few long-lived connections stay far below it:

```sh
sudo iptables  -I DOCKER-USER -p tcp --dport 443 --syn -m connlimit --connlimit-above 100 --connlimit-mask 32 -j REJECT --reject-with tcp-reset
sudo ip6tables -I DOCKER-USER -p tcp --dport 443 --syn -m connlimit --connlimit-above 100 --connlimit-mask 64 -j REJECT --reject-with tcp-reset
```

(made permanent with your firewall's own tooling, e.g. `iptables-persistent`).

### 3. Traefik

The proxy network belongs to the Traefik stack: define it in Traefik's compose file as internal,
with a fixed small subnet, and attach Traefik to it:

```yaml
# in Traefik's compose.yml
services:
  traefik:
    networks: [default, rave-demo-proxy]
networks:
  rave-demo-proxy:
    name: rave-demo-proxy
    internal: true
    ipam:
      config:
        - subnet: 172.30.99.0/28
```

The demo joins it as an external network (`DEMO_PROXY_NETWORK`) and believes `X-Real-IP` /
`X-Forwarded-For` only from that subnet (`TRUSTED_PROXIES` = `DEMO_PROXY_SUBNET`, default
`172.30.99.0/28`): only Traefik and Rave are on it, so nothing else can claim another client's
address, and Rave cannot reach anything but Traefik through it.

The router and the limits go in an override file, `compose.traefik.yml` (git-ignored):

```yaml
services:
  rave:
    labels:
      - traefik.http.routers.rave-demo.rule=Host(`demo.rave.example.com`)
      - traefik.http.routers.rave-demo.entrypoints=websecure
      - traefik.http.routers.rave-demo.tls.certresolver=letsencrypt
      - traefik.http.routers.rave-demo.middlewares=rave-demo-ratelimit,rave-demo-inflight-ip,rave-demo-inflight-all
      # Requests per client address (the connection's own address: Traefik is the edge).
      - traefik.http.middlewares.rave-demo-ratelimit.ratelimit.average=30
      - traefik.http.middlewares.rave-demo-ratelimit.ratelimit.burst=120
      - traefik.http.middlewares.rave-demo-ratelimit.ratelimit.period=1s
      - traefik.http.middlewares.rave-demo-ratelimit.ratelimit.sourcecriterion.ipstrategy.depth=0
      # Requests in flight per client address (WebSockets count while open) ...
      - traefik.http.middlewares.rave-demo-inflight-ip.inflightreq.amount=16
      - traefik.http.middlewares.rave-demo-inflight-ip.inflightreq.sourcecriterion.ipstrategy.depth=0
      # ... and for everyone together.
      - traefik.http.middlewares.rave-demo-inflight-all.inflightreq.amount=300
      - traefik.http.middlewares.rave-demo-inflight-all.inflightreq.sourcecriterion.requesthost=true
      # Static files (the app's JavaScript chunks, the PDF viewer, icons): no request rate
      # limit, only the in-flight limits. A browser with an empty cache asks for many chunks
      # at once; behind the rate limit some got 429 and the app stopped with a ChunkLoadError.
      - traefik.http.routers.rave-demo-static.rule=Host(`demo.rave.example.com`) && (PathPrefix(`/_next/static/`) || PathPrefix(`/pdfjs/`) || PathRegexp(`^/(icon|apple-touch-icon|favicon)[^/]*$`))
      - traefik.http.routers.rave-demo-static.priority=110
      - traefik.http.routers.rave-demo-static.entrypoints=websecure
      - traefik.http.routers.rave-demo-static.tls.certresolver=letsencrypt
      - traefik.http.routers.rave-demo-static.service=rave-demo
      - traefik.http.routers.rave-demo-static.middlewares=rave-demo-static-inflight-ip,rave-demo-inflight-all
      # A cold browser opens many chunk requests at once; 16 in flight per address gave 429s.
      - traefik.http.middlewares.rave-demo-static-inflight-ip.inflightreq.amount=64
      - traefik.http.middlewares.rave-demo-static-inflight-ip.inflightreq.sourcecriterion.ipstrategy.depth=0
```

With two routers on one container, the second names its service: `rave-demo`, which
`compose.yml` defines (`traefik.http.services.rave-demo.loadbalancer.server.port`). Its priority
(110) puts the static router above the main one, whose priority is the length of its rule.

**The editors** (with `compose.editors.yml`): a second internal network in Traefik's compose
file, which Traefik joins too,

```yaml
# in Traefik's compose.yml, beside rave-demo-proxy
services:
  traefik:
    networks: [default, rave-demo-proxy, rave-demo-office-proxy]
networks:
  rave-demo-office-proxy:
    name: rave-demo-office-proxy
    internal: true
```

(on a running Traefik, `docker network create --internal rave-demo-office-proxy` and
`docker network connect rave-demo-office-proxy <traefik>` do the same until its next
`docker compose up`), and a router for the editors' host name in `compose.traefik.yml`. Only
in-flight limits: the editors are large static files (one cold editor is a few dozen requests,
up to 44 MB), so a request rate limit would only break them, and they change nothing:

```yaml
services:
  office:
    labels:
      - traefik.http.routers.rave-demo-office.rule=Host(`office.demo.rave.example.com`)
      - traefik.http.routers.rave-demo-office.entrypoints=websecure
      - traefik.http.routers.rave-demo-office.tls.certresolver=letsencrypt
      - traefik.http.routers.rave-demo-office.service=rave-demo-office
      - traefik.http.routers.rave-demo-office.observability.accessLogs=false
      - traefik.http.routers.rave-demo-office.middlewares=rave-demo-office-inflight-ip,rave-demo-office-inflight-all
      # As the static router: a cold editor asks for many files at once.
      - traefik.http.middlewares.rave-demo-office-inflight-ip.inflightreq.amount=64
      - traefik.http.middlewares.rave-demo-office-inflight-ip.inflightreq.sourcecriterion.ipstrategy.depth=0
      - traefik.http.middlewares.rave-demo-office-inflight-all.inflightreq.amount=200
      - traefik.http.middlewares.rave-demo-office-inflight-all.inflightreq.sourcecriterion.requesthost=true
```

`compose.editors.yml` sets `traefik.enable` (from `DEMO_TRAEFIK`), the network and the port
(`rave-demo-office`, 8080), as `compose.yml` does for Rave. Add no `frameDeny` or
`X-Frame-Options` here either: rave-office sends its own `frame-ancestors`.

`compose.yml` already sets `traefik.enable=${DEMO_TRAEFIK}`, the network and the port; do not set
`traefik.enable` in the override (or route the demo from Traefik's file provider): `demo.sh seed`
starts Rave with `DEMO_TRAEFIK=false` so no visitor reaches a half-filled demo, and turns routing
on only after the snapshot. Add no headers middleware with `frameDeny` or `X-Frame-Options`:
framing is governed by the page's CSP (`frame-ancestors 'self'` plus `DEMO_FRAME_ANCESTORS`).

### 4. Seed and timers

```sh
sudo -u rave-demo ./demo.sh seed            # generate, fill, snapshot, start with routing on
sudo cp systemd/rave-demo-* /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now rave-demo-reset.timer rave-demo-guard.timer rave-demo-drip.timer
```

The units expect the checkout at `/srv/rave/deploy/demo`; for another directory change
`WorkingDirectory`, `ExecStart` and, in `rave-demo-drip.service`, `ReadWritePaths` (the drip
writes only its state under `.run`). Adding the drip to a running demo needs no new seed:
copy `seed/drip.py`, `seed/chat_seed.py`, `demo.sh` and the two drip units, then enable
`rave-demo-drip.timer`.

Re-run `./demo.sh seed` now and then so the newest mail and chats stay recent: the mailbox
ends on the day it was generated, the chats a few hours before it (weekly keeps the chats'
"yesterday" believable; monthly is enough for mail).

### Updating

A new Rave image, or a new version of this directory:

```sh
# the image: build and load it as in step 1, or pull a release and pin its digest
docker pull ghcr.io/henrikekblad/rave:<version>
docker image inspect --format '{{index .RepoDigests 0}}' ghcr.io/henrikekblad/rave:<version>
#   -> RAVE_IMAGE=ghcr.io/henrikekblad/rave@sha256:... in .env
cd /srv/rave && sudo -u rave-demo git pull     # compose.yml, demo.sh, seed/, ../stack/chat/init.sh
cd deploy/demo
sudo -u rave-demo ./demo.sh seed               # needed when the seed or the state changed; else ./demo.sh up
```

`seed` holds the lock (the hourly reset waits for it) and routes no visitors to the demo until
the new snapshot is taken.

**Adding chat to a mail-only demo** needs an image whose `DEMO_MODE` knows chat (Rave 0.12.1 or
later; an older image refuses every chat change, and the web then shows nothing to try) and a
new seed: an older snapshot has no homeserver database and no chat store, and the homeserver
accepts no new account outside seeding. Then:

```sh
docker pull forgejo.ellis.link/continuwuation/continuwuity:v26.11.1 alpine:3.22   # optional: seed pulls them
sudoedit .env        # RAVE_IMAGE (pinned), RAVE_MEMORY=512m if it was set lower
sudo -u rave-demo ./demo.sh seed
```

**Adding Files' OCR, thumbnails and the read-only editors.** These files work with Rave 0.18.0
and later: the new example files, their OCR text, the thumbnails and the larger preview cache
need a new seed (the snapshot must hold them). The read-only editors also need an image whose
`DEMO_MODE` lets `OFFICE_EDITOR_URL` through (the first release after 0.18.0; 0.18.0 itself
drops it in demo mode, so with it the editors stay off and `compose.editors.yml` is left out).
Then:

```sh
docker pull ghcr.io/henrikekblad/rave:<version>
docker image inspect --format '{{index .RepoDigests 0}}' ghcr.io/henrikekblad/rave:<version>
sudoedit .env        # RAVE_IMAGE=ghcr.io/henrikekblad/rave@sha256:... (pinned)
sudo -u rave-demo ./demo.sh seed
```

and, with an image that has the read-only editors:

```sh
# DNS: office.demo.rave.example.com -> the demo host (A/AAAA, not proxied)
# Traefik: the rave-demo-office-proxy network and Traefik on it (step 3)
docker pull ghcr.io/henrikekblad/rave-office:<version>   # the same release as Rave
sudoedit .env        # RAVE_OFFICE_IMAGE (pinned), DEMO_ORIGIN, DEMO_OFFICE_URL,
                     # DEMO_COMPOSE_EXTRA="-f compose.traefik.yml -f compose.editors.yml"
sudoedit compose.traefik.yml                  # the rave-demo-office router (step 3)
sudo -u rave-demo ./demo.sh seed
curl -fsS https://office.demo.rave.example.com/health   # ok
```

`office` keeps no state: `reset` leaves it running, and only `up`/`seed` (re)create it. To go
back without the editors, remove the container first (with the new `.env` still in place:
`docker compose -f compose.yml -f compose.traefik.yml -f compose.editors.yml rm -sf office`),
then restore `.env` and `compose.traefik.yml`; an older image needs a new seed, as the snapshot
may hold migrations it does not know. Traefik can then leave the network
(`docker network disconnect rave-demo-office-proxy <traefik>`).

### 5. The docs page

```html
<iframe src="https://demo.rave.example.com/" title="Rave demo" width="100%" height="720"
        sandbox="allow-scripts allow-same-origin allow-forms allow-popups allow-popups-to-escape-sandbox allow-top-navigation-by-user-activation"
        referrerpolicy="no-referrer" loading="lazy"></iframe>
```

With `DEMO_HOME_URL` set, the banner ends in *About Rave* (Swedish *Om Rave*), which opens that
page in the top window (`target="_top"`): framed by the docs site, the docs page itself goes
there. The frame needs `allow-top-navigation-by-user-activation` for that (only a click may
navigate the page around it). On narrow screens the banner is shortened to
*Demo · resets hourly · About Rave*.

The demo's banner links to its own privacy text (`/privacy.html` in demo mode): session cookies
for 2 hours, local storage and a service worker, IP address and user agent in the session list
until the hourly reset and in memory for rate limiting, failed sign-ins logged with the address
in the container logs (capped at 30 MB), and that whatever a visitor types is visible to the
others until the reset.

## Reset

`./demo.sh reset` copies `state/snapshot` (taken by `seed` right after the mailbox was synced and
indexed) to `state/live.new` while the demo runs, then stops Rave and Dovecot, swaps it in for
`state/live` and starts them again, in a few seconds (without room for the copy, the live state
is removed first).
Everything visitors did is gone: mail, drafts, folders, settings, sessions, chat messages,
reactions and read markers (the homeserver's database and Rave's chat store come back
together; the homeserver is stopped for the swap too). A browser that was
signed in gets "not signed in", lands on the start page and signs in again by itself. File work
runs in a throwaway container (`--network none`), so the script needs Docker but not root.

## Trying it locally

```sh
docker build -t rave:demo ../..                       # from this directory
docker network create --internal --subnet 172.30.99.0/28 rave-demo-proxy
export RAVE_IMAGE=$(docker image inspect --format '{{.Id}}' rave:demo) DEMO_FRAME_ANCESTORS=http://localhost:8099
DEMO_COMPOSE_EXTRA="-f compose.local.yml" ./demo.sh seed
python3 -m http.server 8099 --bind :: --directory test &
xdg-open "http://localhost:8099/iframe.html?src=http://localhost:3011/"
```

`DEMO_COMPOSE_EXTRA="-f compose.local.yml" ./demo.sh down` stops it; `state/` holds the data.

With the read-only editors, on another port (another origin) of the same host:

```sh
docker network create --internal rave-demo-office-proxy
docker build -t rave-office ../office     # or pull ghcr.io/henrikekblad/rave-office:<version>
export RAVE_OFFICE_IMAGE=$(docker image inspect --format '{{.Id}}' rave-office) \
  DEMO_ORIGIN=http://localhost:3011 DEMO_OFFICE_URL=http://localhost:3012
DEMO_COMPOSE_EXTRA="-f compose.local.yml -f compose.editors.yml -f compose.editors-local.yml" ./demo.sh seed
```

## Chat data

`seed/chat_seed.py` gives a demo user believable chats, for screenshots and a chat-enabled demo:
15 rooms over the last week on WhatsApp, Signal, Telegram, Slack (the studio's workspace with
`#general`, `#random`, `#dev` and a DM) and plain Matrix, with the mail demo's people (Alex
Morgan of Lumen & Pine, colleagues, clients, friends, family). DMs and groups, replies, a Slack
thread, reactions, edited messages, mentions, three generated pictures and a sitemap sketch,
a PDF proof, a Word document of menu notes (`generate.py`'s `chat_docx`), a few unread rooms
and one muted. Python standard library only; pictures and the
PDF come from `generate.py`'s helpers.

`demo.sh seed` runs it through `seed_api.py` against the demo's own homeserver (see
[Chat](#chat)). On a deploy/stack install it needs only the stack's chat profile
(`COMPOSE_PROFILES=chat`, `MATRIX_MODE=internal`, and no bridges: `CHAT_BRIDGES=none`, starting `chat-init matrix rave dovecot` without the mautrix
services) and the homeserver's port on the host, e.g. a compose override with
`matrix: {ports: ["127.0.0.1:8008:8008"], networks: [chat, edge]}`. The rooms look as the
mautrix bridges make them (`m.bridge` state, bridge bots, ghosts such as
`@whatsapp_15550100112:chat.internal`), so Rave shows the network badges and filters; nothing
connects to any network. The script registers an appservice of its own (`demoseed`, a
non-exclusive namespace over the server's users) through the admin room, then acts as the ghosts
and the demo user (`?user_id=`) and back-dates every event (`?ts=`).

```sh
./rave-stack adduser alex@example.com           # in deploy/stack
# sign in to Rave as alex@example.com and open Chat once (registers @alex:chat.internal)
docker run --rm -v <project>_chat-config:/c alpine cat /c/secrets/admin_password > admin_password
python3 seed/chat_seed.py --user @alex:chat.internal --state chat-seed-state \
    --admin-password-file admin_password            # the first time; later runs need no password
python3 seed/chat_seed.py --user @alex:chat.internal --state chat-seed-state --reset   # again
```

`--state` keeps the appservice's tokens (`appservice.json`, mode 600). The newest messages are
a few minutes to hours before `--end-date` (default: now), the rest spread over the days before.
A second run refuses while seeded rooms exist; `--reset` (or `--reset-only`) has the demo user
and the ghosts leave them first. Rave keeps listing rooms left from elsewhere until its chat
store is made again, and Rave counts unread messages from the events it has received, so for
clean unread counts run `--reset-only`, turn chat off and on for the user (`DELETE` then
`POST /api/chat/connect/internal`, or Settings → Chat), then seed while Rave is connected.
The demo needs none of this: its reset puts back the homeserver's database and Rave's chat
store together.

## Threat model

Assume visitors are hostile and automated.

| Threat | What stops it |
|---|---|
| Uploading malware, illegal or large files to a public site | Every upload route is refused (draft attachments, inline images, Files uploads, saves and imports, contact and calendar imports, PGP keys, share target); bodies over 32 KB are refused (413) before a handler reads them, and text values over 1 KB (bodies 8 KB). |
| Using the demo to send spam or reach other servers | No SMTP in demo mode (in-process sink, LMTP to the demo domain only); identity SMTP, other accounts, OAuth, WKD, the image and link proxies, push relays and unsubscribing are off or refused (the seed's example accounts are stored switched off and never fetched); both Docker networks are internal (no egress). |
| Chat as a way in or out | No bridges, no federation, no external Matrix accounts (refused in code and by configuration), no new rooms or DMs with other Matrix IDs, no uploads, pictures only from the demo's own homeserver; the homeserver accepts no new accounts or rooms outside seeding and sits on an internal network that only Rave (and the seed) shares. See [Chat](#chat). |
| Mail loops | Filters cannot forward in the demo; everywhere, a filter never forwards mail from the account's own addresses or mail a filter forwarded already (`X-Rave-Forwarded`). |
| Taking over or locking the shared account | Password change, two-step verification, passkeys, app tokens, sign-out of other sessions, administration, password sign-in, new, deleted or renamed identities: refused. Browser ids the server did not hand out are ignored; at most 300 sessions are kept. The Dovecot password is public but changes nothing outside the demo. |
| Seeing other visitors | The sessions and push-device lists (addresses, browsers) are refused. What visitors write into the shared mailbox (drafts, sent mail, contacts, signatures, folder names, tasks and their comments) **is** visible to others until the next reset; that is the main residual risk (abusive text). Mail delivered into the inbox is plain text from the demo identity, marked `[Demo visitor]`; the privacy page says so. |
| Filling the disk or memory | Body and field caps, rows per table (200 contacts, 50 tags, 150 events, 300 tasks, 300 task comments, 20 filters, ...), per-client limits (sends 20/h, new drafts 30/h, searches 30/min, other changes 120/min; IPv6 counted per /56) and ten times that over all clients; the counter table is bounded (past 50 000 clients newcomers share one count). Dovecot quota 200 MB and 5000 messages, hourly reset, 5-minute disk guard, the state on its own fixed-size disk image (a full demo breaks only the demo), container memory (no swap)/CPU/pids limits, read-only root filesystems, size-capped tmpfs. |
| Denial of service by many clients | Rate and in-flight limits in Traefik per address and overall, optional connection limits per address in the host firewall; Rave's overall limits cap what a botnet can change. WebSocket frames from clients are capped at 4 KB. |
| An image without `DEMO_MODE` (old or wrong tag) serving an open Rave | `RAVE_IMAGE` pinned by digest or image ID, no default; after every start `demo.sh` checks `/api/health` for `demo` and stops Rave if it is missing. |
| New routes added to Rave later | `DEMO_MODE` is closed by default: a non-GET route that is not on the list in `backend/src/demo.rs` is refused until it is added there. |
| Clickjacking of other sites | Only `DEMO_FRAME_ANCESTORS` may frame the pages. |
| The editors as a way to store or spread files | They open files read-only; every route that would keep what they hand back (new versions, new documents, uploads as *Save as*, picture edits, *Save to Files*) is refused by the guard, not only hidden in the web, since the upstream apps ignore `readOnly`. They run on an origin of their own (`DEMO_OFFICE_URL`), framed only by the demo and the docs page, with a CSP that keeps them on their own origin; their container is static nginx on a network that only Traefik shares. |
| Cross-site requests | Cookies stay `SameSite=Strict` by default (the docs on the same registrable domain still work); `X-Requested-With` is required for every change. With `DEMO_COOKIE_SAMESITE=none` the cookies are `Partitioned` and only the CSRF header remains; acceptable only because the account is public. |

Open points for the review: per-visitor mailboxes (instead of one shared one) would remove the
"visitors see each other" risk at the cost of provisioning; the hourly reset drops everyone's
session at once; Tika, when enabled, parses only the seed's own attachments (uploads are
refused), but it is still a large Java service on the same network.
