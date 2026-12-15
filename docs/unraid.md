# Rave on Unraid

Rave runs on Unraid as one container: the [all-in-one image](../deploy/aio/README.md), with Rave,
its mailbox store (Dovecot) and its chat inside and all data in one folder. Every setting is a
field in the container's template. It answers over plain http on your LAN, on port **3011**.

You need Unraid 6.12 or later on amd64, and about 500 MB of free memory (more with the chat, and
1.5 GB more with a Tika container beside it). Rave's built-in OCR can take up to 1 GB more for a moment while it reads a scanned PDF or a photo (`OCR_MEMORY_MB`, one file at a time).

## Installing

**From Community Applications**, once Rave is listed there: the *Apps* tab, search for *Rave*,
*Install*.

**From the template**, until then:

1. Open a terminal on the server (the `>_` icon at the top right) and fetch the template:

   ```bash
   wget -O /boot/config/plugins/dockerMan/templates-user/my-Rave.xml \
     https://raw.githubusercontent.com/henrikekblad/rave/main/deploy/unraid/rave.xml
   ```

2. *Docker* tab → *Add Container* → *Template*: pick **Rave** under *User templates*.
3. Check the fields (below) and press *Apply*. The first start pulls one image (a 400 MB
   download, 1.0 GB on disk; 470 MB and 1.2 GB for the `full` image with every chat bridge).

The fields shown by default:

| Field | |
|---|---|
| Web UI port | `3011`, the port on the server |
| Data | `/mnt/user/appdata/rave`: everything Rave keeps. A pool path (`/mnt/cache/appdata/rave`) or an exclusive share is faster for the databases and Dovecot's index files than a path through the user-share layer |
| Tika URL | Empty (recommended), or the address of an `apache/tika` container for older formats such as xlsb and Word 95 ([below](#attachment-search)) |
| Files | `true`: each user's own files ([below](#files)); `false` hides Files |
| Chat | `off`; `on` for WhatsApp, Signal and other networks in Rave ([below](#chat)) |
| Chat bridges | `whatsapp,signal`: the networks, with the chat on |
| Administrators | Empty: the login made on the first-run page is the administrator |
| Trusted proxies | Empty, unless an HTTPS reverse proxy is in front ([below](#https-and-use-from-outside)) |
| Built-in mail server | `auto`: Rave keeps the mailboxes itself. See [Your own mail server](#your-own-mail-server) |

*Show more settings* has the rest: your own IMAP and SMTP server, two-step verification for
administrators, the owner of the mail files (`99:100`, nobody:users, as Unraid's shares expect),
passkeys and the log level. Any other of Rave's [settings](configuration.md) can be added with
*Add another Path, Port, Variable, Label or Device* → *Variable*, for example
`GOOGLE_CLIENT_ID` for *Sign in with Google* ([other accounts](other-accounts.md)).

There is no user to fill in and no default password. You make the first administrator in the
browser.

## First steps

1. *Docker* tab → the Rave icon → *WebUI*. With no users yet Rave shows **Create the first
   administrator**.
2. The **setup code** is in the container's log: the Rave icon → *Logs*, between the lines
   `Rave first-run setup`. Or in a terminal: `docker logs Rave 2>&1 | grep -A4 'first-run setup'`.
   Copy it into the page, choose a login (`admin`, or an address such as `you@example.com`) and a
   password, and press *Create administrator*. Then sign in. The code changes on every start and
   works only while Rave has no users; the page is gone for good once the administrator exists.
3. Add your mail accounts: Settings → My account → Accounts → *Add account*. A Gmail
   [app password](https://myaccount.google.com/apppasswords) works once the
   Google account has [2-Step Verification](https://myaccount.google.com/signinoptions/twosv) on (the
   normal Google password does not work).
4. More people: Settings → Administration → Users. An administrator needs two-step verification
   (an authenticator app, under Settings → My account → Security) before that page opens. On a home
   network you can set *Admins need two-step verification* to `false` instead.

## Changing settings and updating

*Docker* tab → the Rave icon → *Edit*, change a field, *Apply*. Unraid recreates the container
with the new settings; the data folder stays.

**Own Matrix accounts:** *Chat: own Matrix account* (advanced view; `MATRIX_EXTERNAL`) `on` means
users can connect their own Matrix account (matrix.org or another homeserver) under Settings →
Chat. A container set up before the field existed has it off until you add it.

Updates: Unraid marks the container when a new image is out (*Check for Updates* on the *Docker*
tab). *Apply update* pulls it and recreates the container; database migrations run at start. Read
the [changelog](../CHANGELOG.md) first. The `latest` tag is the newest release and is rebuilt
every week with Debian's and Dovecot's security fixes. To stay on one release, set *Repository* to
a version, for example `ghcr.io/henrikekblad/rave-aio:0.18`.

## Chat

*Chat* `on` (and *Apply*) runs the chat inside the container: a small Matrix server that only
Rave and the bridges reach, and a bridge for each network in *Chat bridges*: `whatsapp`, `signal`,
`telegram`, `gmessages` (Google Messages: SMS and RCS through your Android phone), and with the
`full` image also `facebook`, `instagram`, `slack`, `linkedin`, `bluesky` and `twitter`. Each user
then turns chat on under Settings → Chat and signs in to their networks there
([docs/chat.md](chat.md)). Telegram needs *Telegram API id* and *Telegram API hash* (advanced
view) from [my.telegram.org/apps](https://my.telegram.org/apps).

It needs about 110 MB more memory with two bridges, more as chats sync
([memory](../deploy/aio/README.md#chat)). Its data is in the `chat` folder of *Data*; `off`
keeps it, so `on` again brings back everyone's chats and sign-ins.

## Attachment search

Rave reads the text inside PDF, Word, Excel, PowerPoint, OpenDocument and RTF attachments itself
([attachment search](search.md)): nothing to set up. Apache Tika is optional, a second
reader for the rare formats Rave does not read (Excel's xlsb and Word 95 files).

Neither image has Tika inside (the `full` image had it up to 0.18; a *Tika URL* of
`http://127.0.0.1:9998` from then is ignored, with a line in the log). To add it, run Apache Tika
as its own container:

1. *Docker* tab → *Add Container*. *Name* `rave-tika`, *Repository* `apache/tika:3.4.0.0`, add a
   *Port* 9998 → 9998, and under *Extra Parameters* `--memory=1536m --restart=unless-stopped`.
   *Apply*.
2. In Rave's template set **Tika URL** to `http://<your server's address>:9998` and *Apply*.

If both containers are on one custom Docker network (*Network Type* of a network you created
with `docker network create rave`), use `http://rave-tika:9998` instead and leave Tika's port
unpublished: it then is not reachable from your LAN at all.

Settings → Server → Status then says *Tika (TIKA_URL) reads the other types*. Attachments that
gave no text before are read again in the background
([how it works](search.md#how-it-works)).

## Office previews

Word, Excel, PowerPoint, OpenDocument text and spreadsheet, and RTF attachments open in the
preview as a PDF, converted inside the container by a process of its own; nothing to set up.
*Office previews* (an advanced field) `off` turns it off. Old Excel files (xls) and OpenDocument
presentations (odp) download, unless you run Gotenberg as a container of its
own and set *Office converter URL* to it (the image's
[README](../deploy/aio/README.md#office-previews) has the command, and what one container can
and cannot isolate). Up to 0.18 the `full` image had LibreOffice inside for this; since 0.19
neither image has.

## Files

Files, your own files and folders next to the mail with versions, a trash, thumbnails, search
inside the files and every mail attachment in one place ([Files](files.md)), is on
in the all-in-one image (since 0.19). To hide it, set the template's **Files** field to `false` and *Apply* (a template
installed before 0.19 has no such field: add a *Variable* with key `FILES_ENABLED` and value
`false`); the files kept stay in the data folder.
Each user's files are kept under `rave/<user>/files/`, so they are in the backup of that
folder and nowhere else, unless you give them a share of their own: set the advanced
**Files folder** field to a share (e.g. `/mnt/user/files/rave`) and *Apply*. The files'
contents then go there (the container's `/data/files`), the databases and search index stay
in appdata, and the files already kept are moved to the share at that start (a copy, which can
take a while; the log says what was moved). Back the share up with appdata. Nothing else to
set; see [where the files are kept](files.md#where-the-files-are-kept). The mailboxes can
live on a share the same way: add a *Path* with container path `/data/mail` and a share as host
path (stop the container and copy `mail/` there first if it has mail already). Each user may store 5 GB (`FILES_QUOTA_MB`, or a quota per user under
Administration → Users), and one upload may be up to `FILES_MAX_UPLOAD_MB` (2 GB); a reverse
proxy in front must accept bodies that large ([reverse proxy](reverse-proxy.md)). The document
editors are not available here: they need a host name of their own, which only the
[Docker stack](../deploy/stack/README.md#document-editors-beta) sets up.

## HTTPS and use from outside

Rave runs with `COOKIE_SECURE=auto`: over plain http on the LAN the sign-in cookie is a plain one,
and over https it is `Secure` ([details](configuration.md#cookies-over-http-and-https)).
Passkeys, push notifications and installing Rave as an app need HTTPS. For those, and before you
open Rave to the internet:

1. Put an HTTPS reverse proxy in front of port 3011 (Nginx Proxy Manager, SWAG or Caddy from
   Community Applications; [examples](reverse-proxy.md)).
2. Set **Trusted proxies** to the proxy's own address: `172.17.0.1` for a proxy container on the
   default bridge that reaches Rave through the published port, its container address on a custom
   network, or the address of another machine. Empty by default: the port is open to your whole
   LAN, and every address listed could claim to be any client.
3. For passkeys, set *Passkey domain* (`mail.example.com`) and *Passkey origin*
   (`https://mail.example.com`). Every cookie is then `Secure`: sign in through the proxy's address.

## Other mail apps (IMAPS)

The mailboxes can also be read with Thunderbird, Apple Mail or a phone, over IMAPS. *Edit* →
*Add another Path, Port, Variable, Label or Device* → *Port*: container port `993`, host port
`993`, TCP. *Apply*. The certificate is self-signed (made on the first start in `ssl/`); put your
own `tls.crt` (full chain) and `tls.key` in the data folder's `ssl/` and restart the container to
replace it. Users sign in with their Rave login and password. Plain IMAP (143) is never offered.

## Your own mail server

To use Rave as a webmail for a mail server you already run, set *Show more settings* →
**IMAP server** (and *IMAP port*, *SMTP server*, *SMTP port* as it needs). With *Built-in mail
server* on `auto`, that turns Dovecot off: the container is then Rave alone, users sign in with
their accounts on your server, and only `rave/` is made in the data folder. Administrators are
the logins in *Administrators*. See
[Rave alone in front of your IMAP server](getting-started.md#rave-alone-in-front-of-your-imap-server).

`off` without an IMAP server, or `on` with one, stops the container with a message in its log.

## Where the data is

| Folder in the data path | What |
|---|---|
| `rave/` | Rave's settings, caches, search indexes, and the keys that decrypt connected accounts |
| `mail/` | The mailboxes (Maildir), owned by `99:100` |
| `auth/` | The user list and the doveadm API key |
| `ssl/` | The IMAPS certificate |

Back up the whole folder (the *Appdata Backup* plugin does, stopping the container for a
consistent copy), and keep the backup as private as the mail.

## A console when you need one

The Rave icon → *Console* opens a shell in the container:

```bash
rave-aio users                       # the logins
rave-aio adduser anna@example.com    # a new user, asks for a password
rave-aio passwd anna@example.com     # a new password, e.g. when no administrator can sign in
```

For anything else the [stack guide](../deploy/stack/README.md) applies, with this container in
place of its services (`doveadm` works in the console as it does in the stack's dovecot service).

## Notes for the template

The template is [deploy/unraid/rave.xml](../deploy/unraid/rave.xml), published for Community
Applications in [henrikekblad/rave-unraid-template](https://github.com/henrikekblad/rave-unraid-template). It runs the container with
`--restart=unless-stopped` (Unraid starts containers with no restart policy of its own, and the
container exits when Rave or Dovecot does), `--stop-timeout=20`, and `--tmpfs /run/rave-aio:size=512m`:
the Office converter keeps the documents it is converting there, in memory rather than on the
container's disk (without it they go to disk, and the log says so). A container from an older
template keeps its *Extra Parameters*: add `--tmpfs /run/rave-aio:size=512m` there by hand.
