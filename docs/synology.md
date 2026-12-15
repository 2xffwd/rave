# Rave on Synology DSM

DSM 7.2 and later run Docker Compose files as *projects* in Container Manager. Rave's file
([deploy/synology/compose.yaml](../deploy/synology/compose.yaml)) runs the
[all-in-one image](../deploy/aio/README.md), with Rave and its mailbox store (Dovecot) inside and
all data in one folder. It answers over plain http on your LAN, on port **3011**.

You need:

- **DSM 7.2 or later** with **Container Manager** from Package Center. It runs on the Plus, xs
  and FS models with an Intel or AMD processor, and on a few ARM models (DS124, DS223, DS223j,
  DS423, DS120j, DS220j, DS420j); the image is published for both. Synology's
  [package page](https://www.synology.com/dsm/packages/ContainerManager) lists the models.
- **About 600–800 MB of free memory** (Resource Monitor shows what is free). The optional Apache
  Tika needs 1.5 GB more and is off by default ([below](#attachment-search)). Rave's built-in OCR
  can take up to 1 GB more for a moment while it reads a scanned PDF or a photo
  (`OCR_MEMORY_MB`, one file at a time); with many scans in your mail, raise `mem_limit` to `1g`
  or set `OCR_MEMORY_MB=512`.
- An administrator account in DSM, and for the alternative without the project wizard, SSH
  (Control Panel → Terminal & SNMP).

## Installing

1. **Container Manager.** Package Center → search for *Container Manager* → *Install*. It makes
   the shared folder `docker`.
2. **The folders.** File Station → `docker` → *Create* → *Create folder*: `rave`, and inside it
   `data`. Container Manager does not make a missing folder for a volume; the project would fail
   to start.
3. **The file.** Download
   [compose.yaml](https://raw.githubusercontent.com/henrikekblad/rave/main/deploy/synology/compose.yaml)
   and put it in `docker/rave` (File Station → *Upload*). If the `docker` shared folder is not on
   volume 1, change `/volume1` in its one path (File Station → the folder → *Properties* shows the
   location). Look at `MAIL_UID` while you are there ([below](#settings)).
4. **Settings, if you need any.** Download
   [.env.example](https://raw.githubusercontent.com/henrikekblad/rave/main/deploy/aio/.env.example),
   rename it `.env` and put it in `docker/rave` next to `compose.yaml`, then remove the `#` in
   front of what you need and fill it in (DSM's *Text Editor* package opens it in File Station,
   or edit it on your computer before uploading). Every line explains its setting: *Sign in with
   Google* or *Microsoft*, your host name for passkeys, the chat, and so on. Nothing in it is
   needed for a first start, and without the file Rave runs with the defaults.
5. **The project.** Container Manager → *Project* → *Create*:
   - *Project name*: `rave`
   - *Path*: *Set Path* → `docker/rave`. The wizard finds `compose.yaml` there and shows it, ready
     to edit (without the file there, pick *Upload docker-compose.yml* under *Source* instead).
   - *Next*. Leave *Set up web portal via Web Station* off: Rave has its own port, and HTTPS comes
     from DSM's reverse proxy ([below](#https-with-dsms-reverse-proxy)).
   - *Next* → *Done*, with *Start the project once it is created* ticked.

   The first build pulls one image (about 300 MB) and shows its progress. The project then shows
   one running container, `rave`, which turns *healthy* within a minute.

There is nothing else to fill in: no user and no default password. You make the first
administrator in the browser.

**With SSH instead of the wizard** (Container Manager must be installed and the folders made):

```bash
cd /volume1/docker/rave
sudo wget -O compose.yaml https://raw.githubusercontent.com/henrikekblad/rave/main/deploy/synology/compose.yaml
sudo wget -O .env https://raw.githubusercontent.com/henrikekblad/rave/main/deploy/aio/.env.example   # optional; edit it
sudo /var/packages/ContainerManager/target/usr/bin/docker compose up -d
```

Container Manager's `docker` is not on the PATH over SSH, hence the full path. The container is
then listed under *Container* in Container Manager, but the project is not under
*Project*; manage it with `docker compose` from that folder. Use one way or the other for a
project, not both.

## First steps

1. Open `http://<your NAS's address>:3011`. With no users yet Rave shows **Create the first
   administrator**.
2. The **setup code** is in Rave's log: Container Manager → *Container* → *rave* → *Details* →
   *Log*, between the lines `Rave first-run setup` (*Project* → *rave* shows the same container).
   Over SSH: `sudo /var/packages/ContainerManager/target/usr/bin/docker logs rave 2>&1 | grep -A4 'first-run setup'`.
   Copy it into the page, choose a login (`admin`, or an address such as `you@example.com`) and a
   password, and press *Create administrator*. Then sign in. The code changes on every start and
   works only while Rave has no users; the page is gone for good once the administrator exists.
3. Add your mail accounts: Settings → My account → Accounts → *Add account*. A Gmail
   [app password](https://myaccount.google.com/apppasswords) works once the
   Google account has [2-Step Verification](https://myaccount.google.com/signinoptions/twosv) on (the
   normal Google password does not work).
4. More people: Settings → Administration → Users. An administrator needs two-step verification
   (an authenticator app, under Settings → My account → Security) before that page opens. On a home
   network you can set `RAVE_ADMIN_REQUIRE_2FA=false` in `.env` instead.

If DSM's firewall is on (Control Panel → Security → Firewall), allow port 3011 from your LAN.

## Settings

Settings are environment variables, kept in `.env` in `docker/rave` next to `compose.yaml`
([.env.example](../deploy/aio/.env.example) lists them, each with a line on what it does; install
step 4). `compose.yaml` passes each of them to Rave as `VAR: ${VAR:-default}`: the value from
`.env`, or the default after `:-` when `.env` does not set it (or there is no `.env`). An empty
value means Rave's own default. To change one: *Project* → *rave* → *Action* → *Stop*, edit
`.env` (File Station with the *Text Editor* package, or over SSH), and *Action* → *Build*. The
container is recreated with the new settings; the data folder stays. Over SSH: edit the file,
then `sudo /var/packages/ContainerManager/target/usr/bin/docker compose up -d`.

You can also type a value into the YAML (the project's *YAML Configurations*) in place of its
`${...}`, as before: a value written there wins over `.env`. Keep each setting in one place.
Settings that are not in `compose.yaml` do not reach Rave from `.env`: for another of Rave's
[settings](configuration.md), add a line like the others under `environment:`, or add
`env_file: .env` under the `rave` service so every variable in `.env` is passed on (the `.env`
must then exist, even empty, or the project won't start; see
[the AIO README](../deploy/aio/README.md#with-a-compose-file)). The file sets
these defaults:

| Variable | |
|---|---|
| `TIKA_URL` | Empty: no Tika; Rave reads attachment text itself, Tika only adds older formats ([below](#attachment-search)) |
| `RAVE_ADMINS` | Empty: the login made on the first-run page is the administrator |
| `TRUSTED_PROXIES` | Empty, unless DSM's reverse proxy is in front ([below](#https-with-dsms-reverse-proxy)) |
| `COOKIE_SECURE` | `auto`: `Secure` cookies over https, plain ones over http on the LAN ([details](configuration.md#cookies-over-http-and-https)) |
| `RAVE_BUILTIN_IMAP`, `IMAP_HOST` | `auto` and empty: Rave keeps the mailboxes itself. See [Your own mail server](#your-own-mail-server) |
| `RAVE_ADMIN_REQUIRE_2FA` | `"true"`: administrators set up two-step verification before Administration opens |
| `MAIL_UID`, `MAIL_GID` | `1026` and `100`: the owner of the mail files. DSM numbers its users from 1024 up (the first one you make is usually 1026) and its `users` group is 100; `id` over SSH shows yours. Use an account that has read/write on the `docker` shared folder. Only a new mail folder is handed to them; an existing one keeps its owner |
| `FILES_ENABLED`, `FILES_QUOTA_MB`, `FILES_MAX_UPLOAD_MB` | Empty: Files on, 5 GB per user, 2 GB per upload ([below](#files)). `FILES_ENABLED=false` hides Files |
| `RAVE_OFFICE_PREVIEWS` | Empty (on): Word, Excel, PowerPoint, OpenDocument text and spreadsheet, and RTF attachments open in the preview as a PDF, converted inside the container ([below](#office-previews)). `off`: they download |
| `FETCH_MAX_PARALLEL_DOWNLOADS` | Empty (4): messages fetched at once from your other accounts. `"2"` lowers the memory a first import takes |
| `WEBAUTHN_RP_ID`, `WEBAUTHN_RP_ORIGIN` | Passkeys behind HTTPS |
| `MATRIX_EXTERNAL` | `"on"`: chat, users can connect their own Matrix account (matrix.org or another homeserver) under Settings → Chat. `"off"`: no one can |
| `RAVE_CHAT`, `CHAT_BRIDGES` | `"off"`, `whatsapp,signal`. `"on"` runs the chat's homeserver and the bridges named in `CHAT_BRIDGES` inside the container (about 110 MB more memory with two; raise `mem_limit` to `1g`), for WhatsApp, Signal and other networks in Rave ([docs/chat.md](chat.md#in-the-all-in-one-image-unraid-truenas-synology-docker-run)). `TELEGRAM_API_ID` and `TELEGRAM_API_HASH` for Telegram |

It also passes on, empty unless `.env` sets them, the sign-in clients (`GOOGLE_*` and
`MICROSOFT_*` for *Sign in with Google / Microsoft*, [other accounts](other-accounts.md)),
`SMTP_HOST` and the rest for your own mail server, `MCP_ENABLED`, `MCP_OAUTH_ENABLED`,
`WEBHOOKS_ENABLED`, the Tika and Office settings and the `FETCH_*` limits: everything in
`.env.example`. The image's own settings are listed in
[deploy/aio/README.md](../deploy/aio/README.md#settings).

**Memory.** `mem_limit: 768m` caps the container (Rave and Dovecot together). One or two people
with ordinary mailboxes get by with `600m` (a fresh install with one user peaks at about 200 MB); the peak is the first import of a large mailbox. If
the container goes over, the kernel stops it and it starts again: raise the limit, or set
`FETCH_MAX_PARALLEL_DOWNLOADS=2` in `.env`.

## Updating

The file uses `ghcr.io/henrikekblad/rave-aio:latest`, the newest release, rebuilt every week with
Debian's and Dovecot's security fixes. Container Manager checks images with the `latest` tag for
updates and marks them *Update available* under *Image*. Read the [changelog](../CHANGELOG.md)
first, then:

- **In Container Manager:** *Image* → `ghcr.io/henrikekblad/rave-aio` → *Update*. It pulls the
  new image and recreates the container; database migrations run at start.
- **Over SSH:** `cd /volume1/docker/rave && sudo /var/packages/ContainerManager/target/usr/bin/docker compose pull && sudo /var/packages/ContainerManager/target/usr/bin/docker compose up -d`.

To stay on one release, put a version in the image tag (`rave-aio:0.18`) and build the project
again. Afterwards *Image* → *Action* → *Remove unused images* frees the old one's space.

## Files

Files, your own files and folders next to the mail with versions, a trash, thumbnails, search
inside the files and every mail attachment in one place ([features](features.md#files)), is on
in the all-in-one image (since 0.19). To hide it, set `FILES_ENABLED=false` in `.env` ([Settings](#settings); a
`compose.yaml` from before 0.19 needs the line `FILES_ENABLED: ${FILES_ENABLED:-}` under the
`rave` service's `environment:` too), then *Action* → *Build*; the files kept stay in the data
folder.
Each user's files are kept under `docker/rave/data/rave/<user>/files/`, so they are in the backup of that
folder and nowhere else. Each user may store 5 GB (`FILES_QUOTA_MB`, or a quota per user under
Administration → Users), and one upload may be up to `FILES_MAX_UPLOAD_MB` (2 GB); a reverse
proxy in front must accept bodies that large ([reverse proxy](reverse-proxy.md)). The document
editors are not available here: they need a host name of their own, which only the
[Docker stack](../deploy/stack/README.md#document-editors-beta) sets up.

## HTTPS with DSM's reverse proxy

Rave runs with `COOKIE_SECURE=auto`: over plain http on the LAN the sign-in cookie is a plain one,
and over https it is `Secure` ([details](configuration.md#cookies-over-http-and-https)).
Passkeys, push notifications and installing Rave as an app need HTTPS, as does using Rave away
from home ([the ways to get it](remote-access.md)). DSM's own reverse proxy and its Let's Encrypt
certificates do it without another container:

1. **A host name.** For example `mail.example.com`, or a name under your Synology DDNS address,
   pointing at the NAS (or your router, with 80 and 443 forwarded to the NAS).
2. **The certificate.** Control Panel → Security → *Certificate* → *Add* → *Add a new
   certificate* → *Get a certificate from Let's Encrypt*, for that name. DSM renews it by itself.
3. **The proxy rule.** Control Panel → Login Portal → *Advanced* → *Reverse Proxy* → *Create*:
   - *Reverse Proxy Name*: `Rave`
   - *Source*: protocol `HTTPS`, hostname `mail.example.com`, port `443`
   - *Destination*: protocol `HTTP`, hostname `localhost`, port `3011`
   - *Custom Header* → *Create* → **WebSocket**. This adds the `Upgrade` and `Connection` headers:
     new mail, flag changes and folder counts arrive over a WebSocket (`/api/ws`), and without
     it the page does not update by itself.
   - *Save*.
4. **The certificate for the rule.** Control Panel → Security → *Certificate* → *Settings*: pick
   the new certificate for `mail.example.com`.
5. **Rave behind it.** In the YAML, publish the port on the NAS alone:

   ```yaml
       ports:
         - "127.0.0.1:3011:3001"
   ```

   and in `.env`, trust the proxy:

   ```bash
   TRUSTED_PROXIES=172.31.211.1
   COOKIE_SECURE=true
   WEBAUTHN_RP_ID=mail.example.com
   WEBAUTHN_RP_ORIGIN=https://mail.example.com
   ```

   then build the project again. DSM's proxy reaches Rave from the gateway of the project's
   `rave-edge` network, which the file fixes at `172.31.211.1`; Rave then reads the clients'
   addresses from the proxy's `X-Forwarded-For` (each sign-in in Rave's log shows the address it
   saw). With the port on `127.0.0.1`, nothing on your LAN reaches Rave past the proxy, so no one
   can send it a forged client address, and plain http on port 3011 no longer answers from other
   machines. Every cookie is `Secure`: sign in through `https://mail.example.com`.

Keep `TRUSTED_PROXIES` empty as long as the port is open to the LAN: every address listed could
claim to be any client. For a proxy elsewhere (Nginx Proxy Manager in another container, a
machine of its own) see [Running Rave behind a reverse proxy](reverse-proxy.md).

## Attachment search

Rave reads the text inside PDF, Word, Excel, PowerPoint, OpenDocument and RTF attachments itself
([attachment search](attachment-search.md)): nothing to set up. Apache Tika is optional, a second
reader for the rare formats Rave does not read (Java, a few hundred MB idle and up to 1.5 GB while
it reads a file). The file has it as a second service, off by default. To add it:

1. In the YAML, delete the line `profiles: ["tika"]` under `tika`, and set
   `TIKA_URL=http://tika:9998` in `.env`.
2. Build the project again. It pulls `apache/tika` (about 450 MB).

Tika is on an internal network with Rave only: no port, no internet. Settings → Server → Status
then says *Tika (TIKA_URL) reads the other types*. Neither image has Tika inside (the
`rave-aio:full` image had it, with LibreOffice, up to 0.18; since 0.19 `full` only adds every
chat bridge).

## Office previews

Word, Excel, PowerPoint, OpenDocument text and spreadsheet, and RTF attachments open in the
preview as a PDF, converted inside the container by a process of its own; nothing to set up, and
about 100 MB more memory while it converts. `RAVE_OFFICE_PREVIEWS=off` in `.env` turns it off.
Old Excel files (xls) and OpenDocument presentations (odp) download unless a Gotenberg container
runs beside it (`OFFICE_CONVERTER_URL`;
[the AIO README](../deploy/aio/README.md#office-previews) has it, and what one container can and
cannot isolate).

## Other mail apps (IMAPS)

To read the mailboxes with Thunderbird, Apple Mail or a phone, remove the `#` in front of
`- "993:993"` under `ports`. If Synology MailPlus Server or Mail Server runs on the NAS, port 993
is theirs: publish another, such as `- "9993:993"`, and use that port in the mail app. The
certificate is self-signed (made on the first start in `ssl/` in the data folder); put your own
`tls.crt` (full chain) and `tls.key` there and restart the project to replace it. Users sign in
with their Rave login and password. Plain IMAP (143) is never offered.

## Your own mail server

To use Rave as a webmail for a mail server you already run (Synology MailPlus Server or Mail
Server on the same NAS included), set `IMAP_HOST` to it (and add `IMAP_PORT`, `SMTP_HOST`,
`SMTP_PORT` as it needs; for the NAS itself, its LAN address). With `RAVE_BUILTIN_IMAP: auto`,
that turns Dovecot off: the container is then Rave alone, users sign in with their accounts on
your server, and only `rave/` is made in the data folder. Administrators are the logins in
`RAVE_ADMINS`. See
[Rave alone in front of your IMAP server](getting-started.md#rave-alone-in-front-of-your-imap-server).

`RAVE_BUILTIN_IMAP: "off"` without `IMAP_HOST`, or `"on"` with it, stops the container with a
message in its log.

## Where the data is

| Folder in `docker/rave/data` | What |
|---|---|
| `rave/` | Rave's settings, caches, search indexes, and the keys that decrypt connected accounts |
| `mail/` | The mailboxes (Maildir), owned by `MAIL_UID:MAIL_GID` |
| `auth/` | The user list and the doveadm API key |
| `ssl/` | The IMAPS certificate |

The `docker` shared folder should be open to administrators only (Control Panel → Shared Folder →
`docker` → *Edit* → *Permissions*): DSM's folder permissions (ACLs) decide who reaches the files
over File Station and SMB, whatever owner and mode the container gives them, and whoever can read
the folder can read the mail and the keys.

## Backup

Back up the whole `docker/rave` folder, and keep the backup as private as the mail.

- **Hyper Backup** (a data backup task with `docker/rave` ticked) copies files one by one while
  Rave keeps writing its databases and Dovecot its index files. For a consistent copy, stop the
  project during the backup: Control Panel → Task Scheduler → *Create* → *Scheduled Task* →
  *User-defined script*, user `root`, a few minutes before the backup:
  `docker stop rave`, and another one after it: `docker start rave`.
- **Snapshot Replication** (Btrfs volumes) takes the folder at one instant, as a crash would leave
  it: Rave's databases and Dovecot recover from that, without stopping Rave. Replicate the
  snapshots to another Synology to have them off the NAS.

To restore, stop the project, put the folder back, and start it.

## A shell when you need one

*Container* → *rave* → *Details* → *Terminal* → *Create* → *bash*, or over SSH
`sudo /var/packages/ContainerManager/target/usr/bin/docker exec -it rave bash`:

```bash
rave-aio users                       # the logins
rave-aio adduser anna@example.com    # a new user, asks for a password
rave-aio passwd anna@example.com     # a new password, e.g. when no administrator can sign in
```

For anything else the [stack guide](../deploy/stack/README.md) applies, with this container in
place of its services.

## Removing it

1. Container Manager → *Project* → *rave* → *Action* → *Stop*, then *Action* → *Delete*. That
   removes the container, the project's networks and its image, not the folder (despite the
   warning that the data will be lost).
2. If `ghcr.io/henrikekblad/rave-aio` (or `apache/tika`) is still under *Image*: *Delete*.
3. File Station → `docker` → delete `rave`. This deletes all mail and settings.
4. If you made them: the reverse proxy rule (Login Portal → *Advanced* → *Reverse Proxy*), its
   certificate (Security → *Certificate*), and the firewall rule.

Over SSH: `cd /volume1/docker/rave && sudo /var/packages/ContainerManager/target/usr/bin/docker compose down --rmi all`, then delete the folder.

## Troubleshooting

- **The project does not build: "bind source path does not exist".** Make `docker/rave/data` in
  File Station, and check the volume in the path (`/volume1`).
- **"Pool overlaps with other one on this address space".** Another Docker network already uses
  `172.31.211.0/28`. Change the subnet and gateway under `rave-edge` (for example
  `172.31.212.0/28` and `172.31.212.1`), and `TRUSTED_PROXIES` with them.
- **"port is already allocated" or "address already in use".** Something on the NAS has 3011 (or
  993: Synology MailPlus Server and Mail Server use 143 and 993). Change the number left of the
  colon, for example `- "3012:3001"` or `- "9993:993"`.
- **Rave stops and starts again, or *Container* shows it exited with code 137.** The memory limit
  was hit, or the NAS ran out of memory. Raise `mem_limit`, set
  `FETCH_MAX_PARALLEL_DOWNLOADS=2` in `.env`, stop other packages, or add memory. Resource Monitor shows
  what the NAS has free.
- **The log says "Operation not permitted" or "Permission denied" for `/data`.** DSM's folder
  permissions (ACLs) on the `docker` shared folder stand in the way. Check that `MAIL_UID` and
  `MAIL_GID` are an account with read/write on `docker`; for a fresh install, delete the
  `data` folder's contents and start again.
- **The page does not update by itself behind the reverse proxy** (new mail only after a reload).
  The rule lacks the WebSocket headers: *Custom Header* → *Create* → *WebSocket*. The browser's
  developer tools show `/api/ws` with status 101 when it works.
- **The sign-in is not kept over `http://`.** `COOKIE_SECURE` is `"true"` or `WEBAUTHN_RP_ORIGIN`
  is set: then sign in through the https address.
- **A setting in `.env` has no effect.** `.env` must be in the same folder as `compose.yaml`
  (`docker/rave`), named exactly `.env` (not `.env.txt` or `env.example`), with the `#` removed in
  front of the line, `VAR=value` without spaces around `=`. The variable must be one that
  `compose.yaml` lists under `environment:`, and not typed in there in place of its `${...}`.
  Build the project again after a change; over SSH, `docker compose config` in that folder
  shows what Rave gets.
- **Healthy takes a minute.** The image's health check gives Rave 60 seconds to start; *starting*
  before that is normal.

## Why a project and not a package

Rave is not in Package Center. A Container Manager project is the same image Unraid and TrueNAS
run, updated the same way, with no package of its own to maintain for each DSM version and
processor.
