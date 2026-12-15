# Rave all-in-one image

`ghcr.io/henrikekblad/rave-aio` is Rave, its mailbox store (Dovecot 2.4) and its chat in one
container, for platforms where an app is one image with a form of settings:
[Unraid](../../docs/unraid.md), [TrueNAS SCALE](../../docs/truenas.md),
[Synology DSM](../../docs/synology.md), or a plain `docker run`. It has the same pieces and
configuration as the [Docker stack](../stack/README.md), in two variants:

| Tag | Inside | Size (amd64; download) |
|---|---|---|
| `latest`, `<version>` | Rave, Dovecot, the chat: the internal Matrix homeserver (Continuwuity) and the WhatsApp, Signal, Telegram and Google Messages bridges, and ffmpeg for them | 700 MB; 250 MB |
| `full`, `<version>-full` | All of that with every bridge (also Messenger, Instagram, Slack, LinkedIn, Bluesky, X), plus Apache Tika (older formats) and Gotenberg with LibreOffice (Office previews) | 1.85 GB; 760 MB |

- **One data folder**, mapped to `/data`.
- **Settings are environment variables**, and nothing else: the platform's form, or an env file
  ([.env.example](.env.example) lists the optional ones) for `docker run` and compose files, is
  the place to change them, and a change recreates the container. An empty variable counts as
  unset (Unraid and TrueNAS pass an empty field as `VAR=""`).
- **No default password.** The first administrator is made in the browser with a setup code from
  the container's log ([first-run setup](../../docs/configuration.md#first-run-setup)).
- **The chat is off** until `RAVE_CHAT=on` ([Chat](#chat)); off, nothing of it runs.
- **Files is on** ([Files](#files)): each user's own files next to the mail. `FILES_ENABLED=false`
  turns it off.
- **Tika and Gotenberg** are in the `full` image only, and neither is needed: Rave reads the text
  of PDF, Office and OpenDocument attachments and files itself, with OCR for scans and photos, in
  both images. Tika only adds rare formats (xlsb, Word/Excel 95); Gotenberg previews Office files,
  which otherwise download ([Attachment search](#attachment-search),
  [Office previews](#office-previews)).

## Running it

```bash
docker run -d --name rave --restart unless-stopped --stop-timeout 20 \
  -p 3011:3001 -v /srv/rave:/data \
  ghcr.io/henrikekblad/rave-aio:latest
docker logs rave 2>&1 | grep -A4 'first-run setup'    # the setup code
```

Open `http://<host>:3011`, enter the setup code, and create the administrator. With the chat,
and with Tika and Gotenberg inside:

```bash
docker run -d --name rave --restart unless-stopped --stop-timeout 20 \
  -p 3011:3001 -v /srv/rave:/data -e RAVE_CHAT=on -e CHAT_BRIDGES=whatsapp,signal,slack \
  ghcr.io/henrikekblad/rave-aio:full
```

**Settings in a file**: copy [.env.example](.env.example) to `.env`, remove the `#` in front of
what you need (*Sign in with Google*, your host name, the chat, ...), and add `--env-file .env`
to `docker run`. Each line says what its setting does; a `-e` on the command line wins over the
file.

### With a compose file

[deploy/synology/compose.yaml](../synology/compose.yaml) runs the image with Compose (change its
`/volume1/docker/rave/data` path elsewhere). It reads `.env` next to it, made from
[.env.example](.env.example): each setting is passed to Rave as `VAR: ${VAR:-default}`, so
`.env` wins over the defaults in the file, a value typed in the file in place of its `${...}`
wins over `.env`, and the file works without a `.env` (this needs no `env_file:`, whose
`required: false` takes Compose 2.24, newer than Synology's 2.20). Only the variables the file
lists reach Rave; add a line for any other.

**Dockhand** writes the stack's environment panel to `.env` in the stack's folder, so variables
set there (`GOOGLE_CLIENT_ID` and the rest) reach Rave through that file. Variables marked
*secret* in Dockhand are not written to it: leave the sign-in secrets unmarked there, or put
them in `.env` yourself.

**Every variable in `.env`, not only the listed ones:** add this under the `rave` service:

```yaml
    env_file: .env
```

Then each variable in `.env` reaches Rave, including settings the file does not list. The file
must exist then, even empty (`touch .env`): without it the project does not start ("Failed to
load .env"). Values under `environment:` still win over `.env`, so with the `${VAR:-default}`
lines kept, a setting set in both places takes the `.env` value either way. A good fit for
Dockhand, which always writes `.env`; on Synology, remember the file when you replace
`compose.yaml` on an update.

### Attachment search

Rave reads the text inside PDF, Office (docx, xlsx, pptx, doc, xls, ppt), OpenDocument, RTF,
text and HTML attachments itself, in both images
([attachment search](../../docs/attachment-search.md)). Tika is optional: a second reader for
the rare formats Rave does not read and for files its readers fail on. The `full` image has its
own Tika (`RAVE_BUILTIN_TIKA`, below), started with the container on `127.0.0.1:9998`. With the
default image, run the stock `apache/tika` image next to it and set `TIKA_URL`:

```bash
docker network create rave
docker run -d --name rave-tika --network rave --restart unless-stopped --memory 1536m apache/tika:3.4.0.0
docker run -d --name rave --network rave --restart unless-stopped --stop-timeout 20 \
  -p 3011:3001 -v /srv/rave:/data -e TIKA_URL=http://rave-tika:9998 \
  ghcr.io/henrikekblad/rave-aio:latest
```

Without either, attachment search works for every format above; add Tika later and the
[attachment backfill](../../docs/attachment-search.md#how-it-works) reads the attachments that
gave no text by itself.

### Office previews

Word, Excel, PowerPoint, OpenDocument and RTF attachments open in the preview as a PDF that
Gotenberg makes with LibreOffice. Without it they download instead; PDFs and pictures preview
either way.

**Built into `full`** (`RAVE_BUILTIN_OFFICE`, below): Gotenberg runs with the
[Docker stack's](../stack/README.md#office-previews) locked-down settings (only LibreOffice
conversions, no downloads or webhooks, every address a document links to refused, macros off, a
fresh LibreOffice for every document, LibreOffice started on the first preview and stopped after
15 idle minutes, 700 MB at most per conversion), on `127.0.0.1:3000`.

**Beside the default image**: run the LibreOffice-only Gotenberg on a network of its own with no
way out, which only Rave joins, with the same settings:

```bash
docker network create --internal rave-office
docker run -d --name rave-gotenberg --network rave-office --restart unless-stopped \
  --memory 1g --cpus 1 --pids-limit 256 --read-only \
  --tmpfs /tmp:size=512m --tmpfs /home/gotenberg:size=128m \
  --cap-drop ALL --security-opt no-new-privileges:true \
  gotenberg/gotenberg:9.12.0-libreoffice gotenberg --gotenberg-hide-banner=true \
  --api-disable-download-from=true --webhook-disable=true --pdf-disable-routes=true \
  --pdf-disable-stages=true --libreoffice-deny-public-ips=true --libreoffice-deny-private-ips=true \
  '--libreoffice-deny-list=.*' --libreoffice-enable-macros=false --libreoffice-max-memory=700MB \
  --libreoffice-auto-start=false --libreoffice-idle-shutdown-timeout=15m \
  --libreoffice-max-queue-size=8 --libreoffice-restart-after=1 --api-timeout=60s --api-body-limit=30MB
docker network connect rave-office rave
```

and add `-e OFFICE_CONVERTER_URL=http://rave-gotenberg:3000` to Rave's container (on a dashboard:
the variable in its form; then recreate it).

**What one container can and cannot isolate.** Tika and Gotenberg read untrusted files, so the
stack and the commands above give each a container of its own: no way out to the internet, no
view of Dovecot or the chat, a read-only file system and memory and CPU limits of its own. Inside
the `full` image they get less. Each runs as a user of its own (`rave-tika`, `gotenberg`), with no
capabilities and no new privileges, its own private temporary folder made new at each start, and
an environment without Rave's settings, so it cannot read `/data` (Rave's keys, the mail, the
user list, the chat's tokens) or the other's files. What one container cannot give them is a
network of their own: they share the container's network, so a converter taken over by a
malicious document could reach the internet and the other services' ports on `127.0.0.1` (Dovecot,
the doveadm API, the homeserver, the bridges), each of which still asks for its password, key or
token, which the converter's user cannot read. Nothing a document links to is fetched
(LibreOffice's deny list refuses every address), and macros never run, so that takes a flaw in
LibreOffice or Tika themselves. Their memory is limited by their own settings (Tika's parsing
process 1 GB, LibreOffice 700 MB per conversion), not by the kernel; a limit on the whole
container (`--memory`, `mem_limit`) covers them together with Rave. When that matters more than
one image, use the default image with Tika and Gotenberg beside it, as above.

### Files

Files is on in this image (Rave's own default is off): each user keeps their own files and
folders next to the mail, with versions, a trash, thumbnails, *Save to Files* from attachments,
and search inside the files (the same readers and OCR as attachment search). They are stored in
`/data/rave` with the rest of the user's data. Each user may keep 5 GB (`FILES_QUOTA_MB`, or a
quota per user under Administration → Users); a single upload may be up to 2 GB
(`FILES_MAX_UPLOAD_MB`), so a reverse proxy in front needs a body limit that large.
`FILES_ENABLED=false` hides Files and stops its background work; files already kept stay in
`/data/rave` ([features](../../docs/features.md#files)).

### Document editors (beta)

The editors for Files and the faster Word/PowerPoint previews (`OFFICE_EDITOR_URL`,
`OFFICE_CLI_URL`) are not in either image yet: the editors need an origin of their own (a second
host name or port behind your proxy). Run the [`rave-office`](../office/README.md#running-it)
image beside this one, both roles, and set the two variables on Rave.

## The data folder

| Path | What | Owner |
|---|---|---|
| `/data/rave` | Rave's `DATA_DIR`: settings, caches, search indexes, each user's [Files](#files), `server.sqlite`, and the keys that decrypt connected accounts | `rave` (61000), mode 0700 |
| `/data/mail` | The mailboxes, Maildir++ per user (`mail/<domain>/<name>/Maildir`) | `MAIL_UID:MAIL_GID`, group-readable (Rave reads the mail for an export as a member of `MAIL_GID`) |
| `/data/auth` | Dovecot's user list (`passwd`, ARGON2ID hashes) and the doveadm API key | `rave` (61000), mode 0700 |
| `/data/ssl` | The IMAPS certificate, `tls.crt` and `tls.key`, made per install on the first start | root |
| `/data/chat` | The chat, once it has been on: `config/` (the homeserver's configuration, the bridges' registrations, and in `config/secrets/` every token and the homeserver's admin password), `secrets/` (what Rave reads), `matrix/` (the homeserver's database), `bridges/<bridge>/` (each bridge's `config.yaml` and its database with the network sign-ins) | root; `secrets/` group `rave`; `matrix/` the `continuwuity` user, each `bridges/<bridge>/` its `mautrix-<bridge>` user (ids 61100–61110) |

Back the whole folder up together, and keep the backup as private as the mail. With the built-in
mail server off only `/data/rave` is made.

Rave runs as the user `rave` (61000) without capabilities, not as root; only the start-up, the
supervisor and Dovecot's master process are root. Older images ran Rave as root:
on the first start of a newer one, what in `/data/rave` and `/data/auth` is still root's is handed
to `rave`, and the existing mail homes become group-readable. A restore from a backup gets the
same treatment at the next start.

## Settings

Rave reads every variable in [docs/configuration.md](../../docs/configuration.md) (OAuth clients,
`FETCH_*`, `WEBAUTHN_*`, ...). The image adds and changes these:

| Variable | Default | |
|---|---|---|
| `RAVE_BUILTIN_IMAP` | `auto` | The built-in Dovecot. `auto`: on unless `IMAP_HOST` is set. `on`: always (`IMAP_HOST` must then be empty). `off`: Rave alone in front of your own IMAP server (`IMAP_HOST` required). A contradiction stops the container at start with a message in the log |
| `RAVE_CHAT` | `off` | `on`: the chat's homeserver and bridges run, and Rave offers the internal chat ([Chat](#chat)). `off` again stops them and keeps `/data/chat` |
| `CHAT_BRIDGES` | `whatsapp,signal` | With the chat on: the bridges to run, comma-separated: `whatsapp`, `signal`, `telegram`, `gmessages`, and in the `full` image also `facebook`, `instagram`, `slack`, `linkedin`, `bluesky`, `twitter`. `none`: the homeserver alone (chat between Rave's users). One the image does not have is left out with a line in the log |
| `TELEGRAM_API_ID`, `TELEGRAM_API_HASH` | none | Telegram's app id and hash ([my.telegram.org/apps](https://my.telegram.org/apps)); without them the Telegram bridge is left out |
| `CHAT_BACKFILL_MESSAGES`, `CHAT_BACKFILL_<BRIDGE>`, `CHAT_BRIDGE_ADMINS`, `CHAT_CONTACT_NAMES` | as in the stack | History per new room, bridge administrators, contact names ([stack guide](../stack/README.md#chat)) |
| `FILES_ENABLED` | `true` | [Files](#files) (Rave's own default is `false`). `false` hides it |
| `FILES_QUOTA_MB` | `5120` | What each user's files may take, versions and the trash included; 0: no limit |
| `RAVE_BUILTIN_TIKA` | `auto` | The `full` image's Tika. `auto`: on unless `TIKA_URL` is set. `on`: always (`TIKA_URL` must then be empty; the default image stops with a message). `off`: never, which saves its memory |
| `TIKA_URL` | none | `http://<tika>:9998` of an `apache/tika` container beside the default image. With the built-in Tika it is set to `http://127.0.0.1:9998` |
| `RAVE_BUILTIN_OFFICE` | `auto` | The `full` image's Gotenberg, the same way against `OFFICE_CONVERTER_URL` |
| `OFFICE_CONVERTER_URL` | none | `http://<gotenberg>:3000` of a Gotenberg container beside the default image, for previews of Word, Excel and PowerPoint attachments ([Office previews](#office-previews)). With the built-in Gotenberg it is set to `http://127.0.0.1:3000` |
| `GOTENBERG_LIBREOFFICE_MEMORY`, `GOTENBERG_BODY_LIMIT`, `OFFICE_PREVIEW_TIMEOUT_SECS` | `700MB`, `30MB`, `60` | The built-in Gotenberg's limits, as in the stack's `compose.office.yml` |
| `MAIL_UID`, `MAIL_GID` | `1000` | Owner of the files in `/data/mail` (Unraid's template uses 99:100, TrueNAS 568:568, Synology 1026:100). A new mail folder is handed to them; an existing one keeps its owner |
| `RAVE_IMAPS_NAME` | `rave` | Host name in the self-signed IMAPS certificate made on the first start |
| `ENVIRONMENT` | `production` | |
| `COOKIE_SECURE` | `auto` | Plain http on the LAN works; https makes the cookies `Secure` |
| `SESSION_PERSIST`, `SESSION_TIMEOUT_HOURS` | `true`, `720` | Signed in across restarts, as in the stack |
| `BACKGROUND_WATCH`, `IMAGE_PROXY_ENABLED`, `FETCH_ACCOUNTS_ENABLED`, `IDENTITY_SMTP_ENABLED` | `true` | As in the stack |
| `TRUSTED_PROXIES` | none | Only a reverse proxy's own address: port 3011 is open to the LAN |
| `DATA_DIR` | `/data/rave` | Fixed |

**Your own Matrix account:** with `MATRIX_EXTERNAL=on`, users can connect their own Matrix account
(matrix.org or another homeserver) under Settings → Chat; off when unset. It works with or without
`RAVE_CHAT` ([docs/chat.md](../../docs/chat.md)).

With the built-in mail server, the wiring to it is fixed, as in the stack, whatever the
environment says: `IMAP_HOST=127.0.0.1` (port 143, no TLS inside the container), `SIEVE_*`,
`LMTP_*`, the user directory and password helper on `/data/auth/passwd`, the doveadm API,
`LOGIN_CASE=lower`, `ALLOW_CUSTOM_MAIL_SERVERS=false`, and `SERVER_SEARCH=off` unless set. The
storage settings of the stack's `.env` (`MAIL_LAYOUT`, `MAIL_UTF8`, `MAIL_QUOTA`,
`MAIL_FOLDERS_AUTO`, `MAIL_PROXY_*`) work here too, read by the stack's own Dovecot start script.

Without it (`IMAP_HOST` set), set what your server needs as for any Rave install:
`IMAP_PORT`, `TLS_ENABLED`, `SMTP_HOST`, `SMTP_PORT`, and `RAVE_ADMINS` for administrators (there
is no first-run page without a user directory). See
[Rave alone in front of your IMAP server](../../docs/getting-started.md#rave-alone-in-front-of-your-imap-server).

## Chat

The stack's [chat profile](../stack/README.md#chat) inside the container: the internal
Matrix homeserver ([Continuwuity](https://continuwuity.org), server name `chat.internal`, not
federated) and [mautrix](https://docs.mau.fi/bridges/) bridges, set up by the stack's own
`chat/init.sh` and `chat/bridge-start.sh`. With `RAVE_CHAT=on`:

1. On each start `rave-aio` runs `init.sh`: the tokens are made on the first start and kept in
   `/data/chat/config/secrets/`; everything else (the homeserver's configuration, the bridges'
   registrations, `secrets/registration_token` and `secrets/bridges.json` for Rave) is written
   again from them, so a restart or a recreate changes nothing.
2. The homeserver starts on `127.0.0.1:8008` as the user `continuwuity`, then each bridge in
   `CHAT_BRIDGES` on `127.0.0.1` at its usual port as its own user `mautrix-<bridge>`, with its
   data in `/data/chat/bridges/<bridge>/`. A bridge not in the list does not run.
3. Rave starts with `MATRIX_MODE=internal`, the homeserver at `http://127.0.0.1:8008` and the
   secrets in `/data/chat/secrets`, as the stack sets them.

Then each user turns chat on under Settings → Chat and adds their networks there
([docs/chat.md](../../docs/chat.md)). The homeserver and the bridges are reached only from inside
the container; the bridges go out to their networks over the container's own network.

The bridges are the ones the stack and the LXC install run, at the same versions: release
binaries, each checked against the SHA-256 that `deploy/lxc/rave-admin` pins. The default image
has the four most used; `full` has them all.

| Bridge | `CHAT_BRIDGES` | Image | Size (amd64) |
|---|---|---|---|
| WhatsApp | `whatsapp` | both | 32 MB |
| Signal | `signal` | both | 59 MB |
| Telegram (needs `TELEGRAM_API_ID`, `TELEGRAM_API_HASH`) | `telegram` | both | 54 MB |
| Google Messages | `gmessages` | both | 24 MB |
| Messenger | `facebook` | `full` | 39 MB |
| Instagram | `instagram` | `full` | 35 MB |
| Slack | `slack` | `full` | 23 MB |
| LinkedIn | `linkedin` | `full` | 21 MB |
| Bluesky | `bluesky` | `full` | 24 MB |
| X | `twitter` | `full` | 27 MB |

The homeserver is 111 MB, ffmpeg (voice messages, GIFs and stickers for the bridges) 34 MB.

**Memory**, measured with `docker stats` on amd64 for the whole container, idle and before
anyone has signed in (so Rave and Dovecot themselves take little):

| | |
|---|---|
| Default image, chat off | 20 MB |
| Default image, chat on with WhatsApp and Signal | 126 MB |
| Default image, chat on with WhatsApp, Signal and Google Messages | 137 MB |
| `full`, chat off (Tika running; Gotenberg waiting, LibreOffice not started) | 236 MB |
| `full`, chat on with WhatsApp, Signal and Google Messages | 312 MB |
| `full` with `RAVE_BUILTIN_TIKA=off`, chat off | 27 MB |

The homeserver takes about 75 MB and each bridge 10–20 MB idle; more once people sign in and
their chats sync. Tika takes about 230 MB idle, and its parsing process up to 1 GB while it
reads an attachment; LibreOffice up to 700 MB while it converts a document, and nothing between
previews. Plan for what Rave itself needs with your mailboxes on top (the Synology template's
768 MB is a fair start), about 1 GB with the chat, and 2 GB or more with `full`. On a small NAS
keep the bridges to the ones people use, and turn the built-in Tika off
(`RAVE_BUILTIN_TIKA=off`): Rave reads attachment text without it.

**Turning it off**: `RAVE_CHAT=off` (or empty) and recreate the container. Nothing of the chat
runs and Rave no longer offers it; `/data/chat` stays, so turning it on again brings back every
account and sign-in. To remove it for good, delete `/data/chat` with the container stopped.

**Supervision**: a bridge or the homeserver that ends is started again after 2 s, then after 4,
8, ... up to 60 s while it keeps failing; Rave keeps running meanwhile. Their logs go to the
container's log with `[whatsapp]`, `[matrix]`, ... in front.

## Ports

| Port | |
|---|---|
| 3001 | The web app, plain http. Put an HTTPS reverse proxy in front for use outside the LAN |
| 993 | IMAPS for other mail apps, only if you publish it. The certificate is self-signed until you put your own `tls.crt` (full chain) and `tls.key` in `/data/ssl` and restart |

Everything else listens on `127.0.0.1` inside the container only, so it stays private with host or
macvlan networking (TrueNAS host, an Unraid `br0` address) and from other containers on the same
Docker network too: plain IMAP (143), LMTP (24), ManageSieve (4190) and the doveadm API (8080),
which are for Rave, the homeserver (8008), the bridges (29317–29341), Tika (9998) and Gotenberg
(3000). IMAPS (993) listens on every address, so with host networking it is reachable without
being published.

## Users without a shell

- The first administrator: the first-run page.
- Everyone else: Settings → Administration → Users (the administrator needs two-step verification
  first, unless `RAVE_ADMIN_REQUIRE_2FA=false`).
- From a console (Unraid's container console, `docker exec -it rave bash`):

  ```bash
  rave-aio users                        # the logins
  rave-aio adduser anna@example.com     # asks for a password (10 characters or more)
  rave-aio passwd anna@example.com      # a new password, e.g. when no administrator can sign in
  ```

  In a script, pipe the password in: `printf '%s\n' "$PW" | docker exec -i rave rave-aio passwd anna@example.com`.

## Processes and health

tini runs `rave-aio`, which prepares `/data`, starts Dovecot (the stack's
[start script](../stack/dovecot/start.sh) and [dovecot.conf](../stack/dovecot/dovecot.conf),
unchanged) and waits for its IMAP port, starts Tika and Gotenberg (`full`) and the chat (when on),
then Rave. All of them log to the container's output. If Rave or Dovecot ends, `rave-aio` stops
the rest and the container exits, so the restart policy (`unless-stopped` in the templates)
starts it again. The homeserver, the bridges, Tika and Gotenberg are started again by `rave-aio`
when they end, without touching Rave. `docker stop` stops Rave, the chat and the converters
together (6 s at most), then Dovecot (2 s), and exits with status 0: within Docker's default 10 s,
and well within the 20 s the templates give (`--stop-timeout 20`, `stop_grace_period: 20s`). The healthcheck asks Rave's
`/api/health` and, with the built-in mail server, Dovecot's IMAP port. `rave-aio versions` lists
what is in the image.

## Versions

The tag is Rave's version (`0.11.0`, `0.11`, `latest` for the newest release; `0.11.0-full`,
`0.11-full`, `full` for the `full` image), and each one contains what that release's stack pins:
Dovecot and Tika (`deploy/stack/docker-compose.yml`), Gotenberg (`compose.office.yml`), the
homeserver and the bridges (the LXC install's pins, which match the stack's images), so they move
in lockstep. ffmpeg is Debian 13's, built from its source with only what the bridges need, and
LibreOffice the one Gotenberg's own image installs (Debian's backports). CI builds both images
when a release is tagged and again every week for the newest release, with Debian's security
updates and fresh base images, under the same tags. `docker inspect` shows the versions in the
labels `se.sensnology.rave.version`, `se.sensnology.rave.dovecot-version` and
`se.sensnology.rave.aio-variant`; `rave-aio versions` the rest.

## Building and testing

From the repository root:

```bash
docker build -f deploy/aio/Dockerfile --build-arg RAVE_IMAGE=ghcr.io/henrikekblad/rave:0.18.0 -t rave-aio .
docker build -f deploy/aio/Dockerfile --build-arg AIO_VARIANT=full \
  --build-arg RAVE_IMAGE=ghcr.io/henrikekblad/rave:0.18.0 -t rave-aio:full .
deploy/aio/test.sh                                     # builds Rave from this checkout first
RAVE_TEST_IMAGE=ghcr.io/henrikekblad/rave:0.18.0 deploy/aio/test.sh
RAVE_AIO_TEST_IMAGE=rave-aio:full deploy/aio/test.sh   # an AIO image as it is
```

`AIO_BRIDGES` (a build argument, space-separated) chooses the default image's bridges. Building
takes a few minutes: ffmpeg is compiled from Debian's source. `RAVE_IMAGE` has no default (the
release workflow passes the release's tag); Dovecot, Tika and Gotenberg are pinned as
`tag@sha256:digest`, the tag the stack's.

`test.sh` runs the image as Unraid does (one bind-mounted folder, empty fields as `VAR=""`), with a
fake mail provider and, for the default image, a stock `apache/tika`: a fresh start and the
first-run setup, users from the console and the web, fetching and LMTP delivery, IMAPS, a restart
and a recreate with attachment search added (the old attachment becomes searchable; in `full`
with its own Tika, and an RTF attachment's Office preview converts), the chat (off by default;
on, the homeserver and the bridges run as their own users on `127.0.0.1`, a user turns chat on
and every bridge answers with its sign-in methods, a killed bridge comes back without Rave
restarting, a restart keeps the tokens, off again keeps the data), a killed Dovecot,
`docker stop`, and Rave alone in front of another IMAP server.
