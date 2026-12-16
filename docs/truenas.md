# Rave on TrueNAS SCALE / Community Edition

Rave is in the TrueNAS apps catalog ([community train](https://apps.truenas.com/catalog/rave_community/)).
The app runs the [all-in-one image](../deploy/aio/README.md), with Rave and its mailbox store
(Dovecot), Office previews and, if you turn it on, chat inside, and all data in one dataset.
It answers over plain http on your LAN, on port
**30657**.

You need TrueNAS SCALE or Community Edition (24.10 or later; tested on 25.10 and 27.0) with apps
set up on a pool, and about 500 MB of free memory (2 GB with the catalog's Tika, below). Rave's built-in OCR can take up to 1 GB more for a moment while it reads a scanned PDF or a photo (`OCR_MEMORY_MB`, one file at a time).

## Installing from the catalog

1. *Apps* → *Discover Apps*, search for **Rave**, *Install*.
2. The form has sensible defaults; you can install it as it is. What you may want to look at:
   - **Enable Attachment Search (Apache Tika)**: on by default in the catalog form, but not
     needed: Rave reads the text of PDF, Office and OpenDocument attachments itself. Turn it off
     to save up to 1.5 GB ([Optional: older formats](#optional-older-formats)).
   - **WebUI Port**: 30657. Rave listens on the same port inside the container, so it cannot be
     24, 143, 993, 4190 or 8080 (the built-in mail server uses those inside).
   - **IMAPS Port**: off. Publish it to read the mailboxes with other mail apps ([below](#other-mail-apps-imaps)).
   - **Data Storage**: an ixVolume by default. Choose *Host Path* and a dataset of your own (for
     example `/mnt/<pool>/apps/rave`) if you want to snapshot or replicate it yourself.
   - **User ID / Group ID**: 568, TrueNAS's `apps` user, owns the mail files.
3. *Install*. The first start pulls the image (about 400 MB).

There is no user and no default password to fill in. You make the first administrator in the
browser.

## First steps

1. Open the app's *Web UI* button, or `http://<your TrueNAS address>:30657`. With no users yet
   Rave shows **Create the first administrator**.
2. The **setup code** is in Rave's log: *Apps* → *rave* → *Workloads* → the *rave* container →
   the *View Logs* icon, between the lines `Rave first-run setup`. From a shell (*System* →
   *Shell*): `sudo docker logs ix-rave-rave-1 2>&1 | grep -A4 'first-run setup'`.
   Copy it into the page, choose a login (`admin`, or an address such as `you@example.com`) and a
   password, and press *Create administrator*. Then sign in. The code changes on every start and
   works only while Rave has no users; the page is gone for good once the administrator exists.
3. Add your mail accounts: Settings → My account → Accounts → *Add account*. A Gmail
   [app password](https://myaccount.google.com/apppasswords) works once the
   Google account has [2-Step Verification](https://myaccount.google.com/signinoptions/twosv) on (the
   normal Google password does not work).
4. More people: Settings → Administration → Users. An administrator needs two-step verification
   (an authenticator app, under Settings → My account → Security) before that page opens. On a home
   network you can turn off **Administrators Require Two-Step Verification** under *Edit* instead.

## Settings

*Apps* → *rave* → *Edit*, change the value, *Save*. TrueNAS recreates the containers; the data
stays.

| Field | |
|---|---|
| Enable Attachment Search | Runs Tika next to Rave; not needed ([below](#optional-older-formats)) |
| Administrators | Empty: the login made on the first-run page is the administrator |
| Administrators Require Two-Step Verification | On: administrators set up two-step verification before Administration opens |
| Trusted Proxies | Empty, unless an HTTPS reverse proxy is in front ([below](#https-and-use-from-outside)) |
| External IMAP Server | Empty: Rave keeps the mailboxes itself. See [Your own mail server](#your-own-mail-server) |
| Additional Environment Variables | Any other of Rave's [settings](configuration.md), e.g. `WEBAUTHN_RP_ID`, or `GOOGLE_CLIENT_ID` for *Sign in with Google* ([other accounts](other-accounts.md)). The image's own ones are in [deploy/aio/README.md](../deploy/aio/README.md#settings) |

**Chat:** `MATRIX_EXTERNAL=on` (under Additional Environment Variables; the YAML below sets
it) means users can connect their own Matrix account (matrix.org or another homeserver) under
Settings → Chat. `RAVE_CHAT=on` runs the internal homeserver and the bridges (WhatsApp, Signal,
...) inside the container, with `CHAT_BRIDGES` naming the networks (default `whatsapp,signal`;
Telegram needs `TELEGRAM_API_ID` and `TELEGRAM_API_HASH`): about 110 MB more memory with two
bridges ([docs/chat.md](chat.md#in-the-all-in-one-image-unraid-truenas-synology-docker-run)). The
YAML below has the fields; in the catalog app add them under Additional Environment Variables.

**Office previews** are built into the image: Word, Excel, PowerPoint, OpenDocument text and
spreadsheet, and RTF attachments open in the preview as a PDF, converted inside the container by
a process of its own. `RAVE_OFFICE_PREVIEWS=off` (under Additional Environment Variables) turns
that off. Old Excel files (xls) and OpenDocument presentations (odp) download
([Optional: older formats](#optional-older-formats)).

**Every chat bridge:** the image `ghcr.io/henrikekblad/rave-aio:full` adds Messenger, Instagram,
Slack, LinkedIn, Bluesky and X (a 470 MB download instead of 400 MB). The catalog app does not offer `:full` yet; with the YAML below, change the image
line.

<a id="optional-older-formats"></a>

**Optional: older formats.** Gotenberg beside the app (`OFFICE_CONVERTER_URL`) is the only way
to preview xls and odp files. Tika (the catalog's toggle, or the `tika` service and `TIKA_URL` in
the [YAML](#without-the-catalog-install-via-yaml), which runs it unless you delete both) reads
xlsb and Word 95 files in 0.19; Rave stops using it in 0.20
([deploy/aio/README.md](../deploy/aio/README.md#optional-older-formats),
[configuration](configuration.md)).

## Updating

The catalog app follows Rave's releases: when a new version reaches the catalog, *Apps* shows
*Update available* on the app, and *Update* pulls it and recreates the containers. Database
migrations run at start. Read the [changelog](../CHANGELOG.md) first.

## Files

Files, your own files and folders next to the mail with versions, a trash, thumbnails, search
inside the files and every mail attachment in one place ([Files](files.md)), is on
in the all-in-one image (since 0.19). To hide it: *Apps* → *rave* → *Edit*, and under *Additional Environment Variables*
add `FILES_ENABLED` with the value `false`, then *Save*; the files kept stay in the dataset.
Each user's files are kept under `rave/<user>/files/`, so they are in the backup of that
folder and nowhere else. Each user may store 5 GB (`FILES_QUOTA_MB`, or a quota per user under
Administration → Users), and one upload may be up to `FILES_MAX_UPLOAD_MB` (2 GB); a reverse
proxy in front must accept bodies that large ([reverse proxy](reverse-proxy.md)). The document
editors are not available here: they need a host name of their own, which only the
[Docker stack](../deploy/stack/README.md#document-editors-beta) sets up.

## HTTPS and use from outside

Rave runs with `COOKIE_SECURE=auto`: over plain http on the LAN the sign-in cookie is a plain one,
and over https it is `Secure` ([details](configuration.md#cookies-over-http-and-https)).
Passkeys, push notifications and installing Rave as an app need HTTPS. For those, and before you
open Rave to the internet:

1. Put an HTTPS reverse proxy in front of the WebUI port (Nginx Proxy Manager or Caddy from the
   apps catalog, or one elsewhere on your network; [examples](reverse-proxy.md)).
2. Add the proxy's own address under **Trusted Proxies**: the address it reaches Rave from (for a
   proxy app on the same TrueNAS, the Docker gateway it comes through, e.g. `172.16.0.1` or
   `172.16.1.1`: it differs per app, and Rave's log shows the client address of each sign-in),
   or the address of another machine. Empty by
   default: the port is open to your whole LAN, and every address listed could claim to be any
   client.
3. For passkeys, add `WEBAUTHN_RP_ID` = `mail.example.com` and `WEBAUTHN_RP_ORIGIN` =
   `https://mail.example.com` under *Additional Environment Variables*. Every cookie is then
   `Secure`: sign in through the proxy's address.

## Other mail apps (IMAPS)

To read the mailboxes with Thunderbird, Apple Mail or a phone, set **IMAPS Port** → *Port Bind
Mode* to *Publish* (port 993 by default). The certificate is self-signed (made on the first start
in `ssl/` in the data storage); put your own `tls.crt` (full chain) and `tls.key` there and
restart the app to replace it. Users sign in with their Rave login and password. Plain IMAP (143)
is never offered.

## Your own mail server

To use Rave as a webmail for a mail server you already run, set **External IMAP Server** to it
(and add `IMAP_PORT`, `SMTP_HOST`, `SMTP_PORT` under *Additional Environment Variables* as it
needs). That turns Dovecot off: the container is then Rave alone, users sign in with their
accounts on your server, and only `rave/` is made in the data storage. Administrators are the
logins under **Administrators**. See
[Rave alone in front of your IMAP server](getting-started.md#rave-alone-in-front-of-your-imap-server).

## Where the data is

| Folder in the data storage | What |
|---|---|
| `rave/` | Rave's settings, caches, search indexes, and the keys that decrypt connected accounts |
| `mail/` | The mailboxes (Maildir), owned by `568:568` |
| `auth/` | The user list and the doveadm API key |
| `ssl/` | The IMAPS certificate |

Snapshots of the dataset (*Data Protection* → *Periodic Snapshot Tasks*) and replication cover
everything; with an ixVolume it is a child dataset under `ix-apps`, so a host path of your own is
easier to find. Keep any copy as private as the mail.

## A shell when you need one

*Apps* → *rave* → *Workloads* → the *rave* container → the *Shell* icon:

```bash
rave-aio users                       # the logins
rave-aio adduser anna@example.com    # a new user, asks for a password
rave-aio passwd anna@example.com     # a new password, e.g. when no administrator can sign in
```

For anything else the [stack guide](../deploy/stack/README.md) applies, with this container in
place of its services.

## Without the catalog: Install via YAML

On TrueNAS SCALE 24.10 or later you can also install Rave's own Compose file as a custom app,
for example to follow the `latest` image tag (rebuilt every week with Debian's and Dovecot's
security fixes) instead of the catalog's pace. It answers on port **3011**.

1. **A dataset for the data.** *Datasets* → your pool → *Add Dataset*, for example `apps/rave`
   (preset *Apps*). Its path is `/mnt/<pool>/apps/rave`.
2. Download [rave.yaml](https://raw.githubusercontent.com/henrikekblad/rave/main/deploy/truenas/rave.yaml)
   and change the one path in it, `/mnt/tank/apps/rave`, to your dataset's.
3. *Apps* → *Discover Apps* → the three dots at the top right → **Install via YAML**. *Name*:
   `rave` (another name, e.g. `rave-yaml`, if the catalog app is installed too; the container is
   then `ix-<name>-rave-1`); paste the file into *Custom Config*; *Save*.
4. A custom app has no *Web UI* button: open `http://<your TrueNAS address>:3011`.

The settings are then environment variables in the YAML (*Edit*), with the same names as in
[deploy/aio/README.md](../deploy/aio/README.md#settings): `RAVE_ADMINS`, `TRUSTED_PROXIES`, `RAVE_BUILTIN_IMAP` and `IMAP_HOST`,
`RAVE_ADMIN_REQUIRE_2FA`, `MAIL_UID`/`MAIL_GID`, `WEBAUTHN_RP_ID`/`WEBAUTHN_RP_ORIGIN`,
`FILES_ENABLED`/`FILES_QUOTA_MB` ([Files](#files)), `RAVE_OFFICE_PREVIEWS`. For IMAPS,
remove the `#` in front of `- "993:993"` under `ports`. To stay on one release, put a version in
the image tag (`rave-aio:0.18`). Tested on TrueNAS 25.10 and 27.0.
