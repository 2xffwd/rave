# Rave stack: all your mail in one self-hosted mailbox

A ready-made Docker Compose setup that turns Rave into a "collect all your mail" service:
Rave fetches the mail of your Gmail, Outlook.com, work and other accounts into a mailbox
of your own, runs your filters on it, and sends each reply through the account it
belongs to. Search covers everything, including the text inside PDF and Office
attachments.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="../../docs/images/stack-architecture-dark.svg">
    <img src="../../docs/images/stack-architecture.svg" alt="The browser reaches rave over HTTPS through your own proxy or the optional Caddy. Rave fetches from and sends through your other accounts (IMAP: fetch, spam reports, cleanup; SMTP: sending as each account) and stores mail in dovecot over IMAP 143, ManageSieve 4190 and LMTP 24, which keeps it in a Maildir. Rave reads attachment text and runs OCR on scans itself, built in. Everything else is optional and drawn dashed: tika over HTTP 9998 for older formats such as xlsb and Word 95, and as a fallback; the office editors (WordCraft, GridCraft and the others), which the browser opens over HTTPS at an address of their own; office-convert for previews of Word, Excel, PowerPoint and OpenDocument text and spreadsheets, on a network with no way out; gotenberg for previews of old Excel files (xls) and OpenDocument presentations, and as a fallback, on a network of its own with no way out; and, with chat on, an internal Matrix homeserver (matrix) over HTTP 8008 on a network with no way out, whose mautrix bridges connect it as appservices to WhatsApp, Signal and the other chat networks through a way out of their own." width="100%">
  </picture>
</p>

- **rave**: the webmail. The only mail service that reaches the internet.
- **dovecot**: the mail store (Dovecot 2.4). IMAP, LMTP and ManageSieve for Rave, on an
  internal network with no way out and no published ports. No full-text index: Rave keeps
  its own.
- **tika** (optional, [Tika](#optional-older-formats-tika)): Apache Tika, a second reader of attachment text for
  the formats Rave does not read itself. Internal only.
- **caddy** (optional): HTTPS with automatic certificates, for hosts without a reverse proxy.
- **office-convert** (optional, [Office previews](#office-previews)): from the `rave-office`
  image, turns Word, Excel, PowerPoint, OpenDocument text and spreadsheet, and RTF files into PDF
  for the preview, on a network of its own with no way out (`compose.convert.yml`).
- **office** (optional, [Document editors](#document-editors-beta)): the same image serving the
  editors for Files to the browser at a host name of their own (`compose.editors.yml`, which
  brings `office-convert` too).
- **gotenberg** (optional, [Office previews](#office-previews)): previews of old Excel files
  (`.xls`) and OpenDocument presentations (`.odp`), `.ods` with its styles, and a second try at
  files `office-convert` cannot read, on a network of its own. About 1 GB to download.
- **matrix** and the **bridges** (optional, [Chat](#chat)): an internal Matrix homeserver
  (Continuwuity) and the mautrix bridges to WhatsApp, Signal, Telegram, Google Messages, Slack,
  Messenger and more. The homeserver has no way out; each bridge has its own way out to its
  network.

There is no MX record and no SMTP server. Mail arrives because Rave fetches it, and leaves
through your accounts' own SMTP servers. Nothing here needs port 25, and your domain's DNS
does not change.

Contents: [Quick start](#quick-start) · [Users](#users) · [Sending](#sending) ·
[Connecting accounts](#connecting-accounts) · [HTTPS](#https) · [Several users](#several-users) ·
[Using an existing Maildir](#using-an-existing-maildir) · [Native mail apps](#native-mail-apps-imaps) ·
[Filters and vacation](#filters-and-vacation) · [Backup and restore](#backup-and-restore) ·
[Upgrading](#upgrading) · [Resources](#resources) · [Office previews](#office-previews) ·
[Document editors](#document-editors-beta) ·
[Coming from Gmail's "Check mail from other accounts"](#coming-from-gmails-check-mail-from-other-accounts) ·
[Testing](#testing)

## Quick start

You need Docker with the compose plugin, about 1 GB of free memory and a host name for Rave.

The [setup generator](https://rave.sensnology.se/setup) asks a few questions and writes the `.env`,
the commands, a reverse-proxy config and a checklist for your choices, in your browser. By hand:

```bash
git clone https://github.com/henrikekblad/rave.git
cd rave/deploy/stack
cp .env.example .env
$EDITOR .env                    # at least RAVE_DOMAIN=mail.example.com
docker compose up -d
./rave-stack adduser you@example.com   # asks for the password
```

In a script, pipe the password in instead of typing it:
`printf '%s\n' "$PASSWORD" | ./rave-stack adduser --password-stdin you@example.com`.

Rave now answers on `http://127.0.0.1:3001` on this machine. Open it there to try it (browsers
treat `localhost` as secure), sign in with the address and password you just made, and go to
**Settings → My account → Accounts → Add account**.

For use from other devices, put it behind HTTPS ([HTTPS](#https)): with your own reverse
proxy, or with `docker compose --profile caddy up -d` if the host has none.

## Users

Users are managed with `./rave-stack` next to the compose file, or by an administrator in
the web ([Administrators](#administrators)):

| Command | What it does |
|---|---|
| `./rave-stack adduser anna@example.com` | Asks for a password (10 characters or more), stores an ARGON2ID hash and creates the user's home and Maildir. |
| `./rave-stack passwd anna@example.com` | Sets a new password. |
| `./rave-stack list` | Users, with the size of their mail and of their Rave data, and those deleted in the web with the date their mail goes. |
| `./rave-stack export anna@example.com [file]` | A `.tar.gz` with the user's home (Maildir, Sieve scripts) and Rave data. |
| `./rave-stack deluser anna@example.com` | Offers an export, asks you to type the login, then removes the login, the home and the Rave data. |
| `./rave-stack restore anna@example.com` | Undoes a deletion made in the web, within the grace period ([Deleting users](#deleting-users)). |
| `./rave-stack purge [anna@example.com]` | Removes a user deleted in the web now, home and all; without a login, everyone whose grace period is over. |
| `./rave-stack backup /backups` | A consistent copy of all volumes ([Backup and restore](#backup-and-restore)). |
| `./rave-stack admin anna@example.com on` | Makes the user an administrator (`off` undoes it; no login lists them). `adduser --admin` does it when adding. |

The **login is the user's full e-mail address in lower case**, e.g. `anna@example.com`. Users on
different domains never collide. It does not have to be an address that receives mail here (no
mail does): use the address the user mostly sends from, such as their Gmail address, so that
their default sender is that account (see [Sending](#sending)). Users sign in to Rave with
exactly this login, in lower case.

The list of users is a Dovecot passwd-file in the `dovecot-auth` volume, readable by root only.
`--password-stdin` reads the password from standard input, for scripts.

**Users change their own password** under Settings → Security → Password. Rave checks the
current one over IMAP, then its built-in helper writes the new ARGON2ID hash to the passwd-file:
`PASSWORD_CHANGE_COMMAND` is set to `/app/rav-email-server user-directory passwd-file
/etc/dovecot/auth/passwd`, and the `dovecot-auth` volume is mounted into the rave service too.
The helper takes the same lock as `./rave-stack`, so both can be used at any time; it runs as
root in the Rave container, like Dovecot's auth process, and the file stays readable by root
only. The old password stops working at once (Dovecot keeps no auth cache here). The helper can
also switch a login off and on again, mail kept (the line gets the extra field `nologin`, which
Dovecot refuses at IMAP and ManageSieve login but not for delivery):

```sh
echo '{"op":"disable","username":"anna@example.com"}' |
  docker compose exec -T rave /app/rav-email-server user-directory passwd-file /etc/dovecot/auth/passwd
```

(`enable` undoes it; `list` prints the logins with a `disabled` flag.)

### Administrators

The logins in `RAVE_ADMINS` (in `.env`, comma-separated) manage users in the web, under
**Settings → Administration → Users**. Only the host changes who they are, so a taken-over
admin session cannot make another administrator:

```sh
./rave-stack adduser --admin anna@example.com   # a new user who is an administrator
./rave-stack admin bob@example.com on           # or an existing one (off to undo)
docker compose up -d rave                       # Rave reads RAVE_ADMINS at start
```

The Users tab lists everyone in the passwd-file with when and by whom they were added, their
last sign-in to Rave, the size of their Rave data and whether they use two-step verification.
An administrator can:

- **Add user**: Rave makes a one-time password (24 random characters) and shows it once, with a
  copy button. Give it to the user; at their first sign-in they must choose their own before
  anything else opens.
- **Reset password**: a new one-time password, shown once; the user is signed out everywhere and
  must choose a new one at the next sign-in.
- **Disable / Enable**: the login is switched off (`nologin`, as above) and the user signed out
  everywhere; mail is kept and still delivered. Rave also records it in its own database
  (`server.sqlite` in the `rave-data` volume), so the user stays out after a restart even if the
  passwd-file is edited by hand.

Each of these asks for the administrator's own password again (and the two-step code, if they
have one) at most every ten minutes, and goes into the administrators' log shown below the list.

Administrators must have **two-step verification** (an authenticator app or a passkey, under
Settings → My account → Security) before the Users tab opens: until then every admin call is
refused with `ADMIN_2FA_REQUIRED`. `RAVE_ADMIN_REQUIRE_2FA=false` in `.env` (default `true`)
turns that into a recommendation only; set it only if Rave is reachable on a private network
alone. `docker compose up -d rave` after changing it.

Logins are not case-sensitive here: Dovecot lower-cases them, and the stack sets
`LOGIN_CASE=lower` so Rave keeps one set of data per person too (`Anna@example.com` and
`anna@example.com` are the same user). Rave data made by an older version under a mixed-case
login is moved to the lower-case one at that person's next sign-in.
Additions, resets and deletions are limited to ten per administrator in ten minutes, exports
to five. Administrators cannot reset, disable or delete themselves or another administrator in
the web (use `./rave-stack`). `deluser` also removes the user's record from `server.sqlite` (the
log keeps its entries).

### Exporting a mailbox

**Export** on a user's row downloads `rave-export-<login>-<time>.tar.gz`, made while it
downloads (nothing is copied to disk first):

```
rave-export-anna_at_example.com-20261205-120000/
  mail/INBOX/{cur,new,tmp}/      the messages, one file each, as Dovecot stores them
  mail/Köp/...                   every folder, its name in UTF-8; subfolders nested
  sieve/<script>.sieve           the user's filters
  rave-data/                     Rave's data (a consistent copy of the database, the index)
  manifest.json                  login, time, messages per folder, totals
```

The mail is a **Maildir** per folder (Dovecot's `fs` layout with UTF-8 names): mutt, KMail,
Evolution and Claws open it directly; another Dovecot takes it with `doveadm import` or as an
existing Maildir (`MAIL_LAYOUT=fs MAIL_UTF8=yes MAIL_INBOX_DIR=INBOX`, see [Using an existing
Maildir](#using-an-existing-maildir)); imapsync copies it into any IMAP account. Files keep their
names (the flags after `:2,`) and times (when the message arrived), and 8-bit mail comes out
byte for byte. Maildir rather than mbox because each message's size is known before it is
written, so the archive can be streamed; mbox would need a temporary copy of every folder.

The user sees "Your mailbox was exported by an administrator on &lt;date&gt;" under My account →
Mailbox until they dismiss it, and the export is in the administrators' log. `./rave-stack
export` still makes the command-line kind (a copy of the whole home).

### Deleting users

**Delete** asks the administrator to type the login, then at once switches sign-in off (as
Disable), signs the user out everywhere and removes their Rave data (settings, connected
accounts, search index). Their **mail is kept** for `USER_DELETE_GRACE_DAYS` (default 30, in
`.env`); meanwhile they are listed under **Pending deletion** with:

- **Restore**: sign-in on again, the mail as it was; Rave's settings start afresh.
- **Delete now**: the mail and the login go at once.

When the grace period is over, Rave's daily job (first run a minute after it starts) removes
all their messages, folders and Sieve scripts, then the login from the passwd-file and their
record from `server.sqlite`; the log shows it as "(scheduled)". A run that fails (Dovecot
down) is repeated the next day: the date is in the database. What the web leaves of the home is
an empty INBOX's index files and the folder list's log (folder names, no mail); `./rave-stack
purge` removes the home completely, and `./rave-stack restore` undoes a deletion from the host.
`./rave-stack list` shows who is waiting.

### How Rave reaches the mailboxes

Export and deletion use **Dovecot's doveadm HTTP API** on port 8080 of the stack's internal
network (never published). Its key is made by Dovecot's start script on the first start:
`/etc/dovecot/auth/doveadm-api.key` in the `dovecot-auth` volume, 64 hex characters, mode 0600,
root only; Rave reads it from the same volume (`DOVEADM_API_URL`, `DOVEADM_API_KEY_FILE`). To
change it, delete the file and `docker compose restart dovecot`.

The API lists a user's folders and where they are on disk, reads their Sieve scripts, and
removes mail, folders and scripts. It cannot hand the messages themselves over intact: every
field comes as JSON text, and bytes that are not UTF-8 (8-bit Latin-1 mail, binary parts)
arrive replaced. So the mail volume is also mounted into Rave **read-only**, and the export reads
the Maildir files at the paths the API gives. Rave never writes there; deletion goes through the
API. Note that the key, like the read-only mount, lets Rave read every user's mail: an
administrator still cannot read mail in Rave, only export it, which is logged and shown to the
user.

## Sending

There is no local mail server to send through, so Rave runs **without `SMTP_HOST`**. Every
address sends through its own server, set under *Send through*:

- **A connected account** (the usual case): mail from `you@gmail.com` goes out through
  `smtp.gmail.com` with the same app password or Google sign-in used for fetching. When you add
  an account with *Send* on, its address becomes a sender identity that sends through it.
- **Your sign-in address**: if your login is the address of one of your accounts (as suggested
  above), adding that account takes the identity over, so your default sender also sends
  through that account.
- **Another SMTP server** (Settings → My account → Accounts → an address's route → *Send through*):
  e.g. a relay such as Mailgun, or your ISP's server, for an address without a connected account.

Sending as an address that has none of these is refused at once, with "No server to send
through: choose a connected account under Send through". Scheduled sends, undo send, replies
and forwards all use the same rule, and so does the vacation responder (below). Rave keeps a
copy of everything sent in Sent here; Gmail and Outlook keep one too.

`SMTP_HOST` would be "this server's mail server", used with the user's own login. If you do
have a submission server that accepts these logins on the internal network, you can add
`SMTP_HOST`/`SMTP_PORT` to `.env`; note that `TLS_ENABLED=false` (needed for the internal IMAP)
also applies to it.

## Connecting accounts

Each user adds their accounts under **Settings → My account → Accounts → Add account**:
type the address, and Rave finds the servers itself (Thunderbird's provider database, the
domain's autoconfig, DNS SRV). Pick *Receive* and *Send*, sign in once. The full description
of fetching, cleanup at the source and spam reporting is in
[docs/other-accounts.md](../../docs/other-accounts.md).

**Gmail / Google Workspace.** Two ways:

- An **app password**: turn on 2-Step Verification for the Google account, then create one at
  <https://myaccount.google.com/apppasswords> and paste it as the password. Nothing to set up
  on the server.
- **Sign in with Google** (OAuth): needs an OAuth client of your own in Google Cloud Console,
  shared by all users of this server. Create a *Web application* client with the redirect URI
  `https://<RAVE_DOMAIN>/api/calendar/google/callback`, enable the Gmail API (and the Calendar
  API for calendars, the Tasks API for Google Tasks, the People API for Google Contacts), add the
  scope `https://mail.google.com/` to the consent screen (and `.../auth/calendar`,
  `.../auth/tasks`, `.../auth/contacts` for those; see
  [Google calendars](../../docs/calendar.md#google-calendars)), and publish the app
  (*In production*; a Testing app's tokens expire after 7 days). Then in `.env`:

  ```
  GOOGLE_CLIENT_ID=...apps.googleusercontent.com
  GOOGLE_CLIENT_SECRET=...
  ```

  The redirect URI is set from `RAVE_DOMAIN`. Details:
  [Google calendars](../../docs/calendar.md#google-calendars) and
  [docs/other-accounts.md](../../docs/other-accounts.md#sign-in-with-google--microsoft-oauth-20).
  The same sign-in can also bring the account's Google calendars.

**Outlook.com, Hotmail, Microsoft 365.** Microsoft refuses passwords for IMAP, so this needs
**Sign in with Microsoft**: an app registration in the Azure portal (personal and work
accounts) with the redirect URI `https://<RAVE_DOMAIN>/api/fetch-accounts/oauth/microsoft/callback`,
a client secret, and the delegated permissions `IMAP.AccessAsUser.All`, `SMTP.Send`,
`offline_access`, `openid` and `email`. Then:

```
MICROSOFT_CLIENT_ID=<Application (client) ID>
MICROSOFT_CLIENT_SECRET=<the secret's value>
MICROSOFT_TENANT=common
```

Step by step: [docs/other-accounts.md](../../docs/other-accounts.md#sign-in-with-google--microsoft-oauth-20).
Microsoft 365 tenants must allow IMAP and authenticated SMTP for the mailbox.

**A work or hosting account** (One.com, Loopia, your company's mail server, ...): the normal
mailbox password usually works. If the server is not found automatically, enter the IMAP
server by hand. iCloud and Yahoo want an app password from the account's security settings.

Options per account: also fetch the spam folder, run your filters on fetched mail (on by
default here), fetch the last N days once, deliver into a folder of its own, and clean up the
source after N days.

## HTTPS

Rave must be served over HTTPS for anything but a test on `localhost`: sessions use `Secure`
cookies (`COOKIE_SECURE=auto` with the stack's https `WEBAUTHN_RP_ORIGIN`), and the installable
app, push notifications and passkeys need a secure origin.

**Your own reverse proxy (expected).** Rave listens on `127.0.0.1:3001` (`RAVE_BIND`,
`RAVE_PORT`). Proxy `https://<RAVE_DOMAIN>/` to it, WebSockets included;
[docs/reverse-proxy.md](../../docs/reverse-proxy.md) has Caddy, Traefik and nginx examples.
`RAVE_DOMAIN` must be the host name in the browser: passkeys (`WEBAUTHN_RP_ID`/`_ORIGIN`) and the
OAuth redirect URIs are made from it. Rave believes forwarded client addresses only from
`TRUSTED_PROXIES` (Docker's private ranges by default). Narrow it to your proxy's address or
network in `.env`: every address listed may claim any client address, so a machine on your LAN
that reaches Rave directly could otherwise escape the per-source sign-in limits. Serving under a
path (`/webmail`) is not supported by the stack.

**Caddy, for a host without a proxy.** Point `RAVE_DOMAIN`'s DNS at the host, open ports 80 and
443, and start the stack with the profile:

```bash
docker compose --profile caddy up -d
```

Caddy gets and renews a Let's Encrypt certificate by itself (see `Caddyfile`). Keep
`RAVE_BIND=127.0.0.1`: Caddy reaches Rave over the Docker network.

**With Files** (`FILES_ENABLED=true`), your proxy must accept request bodies as large as
`FILES_MAX_UPLOAD_MB` (2 GB by default): nginx's `client_max_body_size`, for instance. Caddy has
no limit of its own. **With the document editors**, the proxy also serves `RAVE_OFFICE_DOMAIN`, a
second host name, to `127.0.0.1:3002` ([Document editors](#document-editors-beta)); with
`--profile caddy`, Caddy does that too.

**Plain http on a LAN, for a test only:** `RAVE_COOKIE_SECURE=false` and `RAVE_BIND=0.0.0.0`.
Never on the internet: cookies are then not `Secure`. (Up to 0.10 this was
`RAVE_ENVIRONMENT=development`, which no longer changes the cookies.)

## Several users

The stack is made for a family or a small group: one login per person, all mail files owned by
one virtual user (`MAIL_UID`, the image's `vmail`, uid 1000).

```
mail volume (/srv/vmail, or MAIL_DATA on the host)
├── example.com/
│   ├── anna/                     anna@example.com's home
│   │   ├── Maildir/              INBOX, .Sent, .Archive, ... (Maildir++)
│   │   ├── sieve/                her Sieve scripts (Rave's filter editor)
│   │   └── .dovecot.sieve        -> sieve/rav-filters.sieve (the active one)
│   └── bob/
└── example.org/
    └── carl/

dovecot-auth volume (/etc/dovecot/auth, in both dovecot and rave)
└── passwd                        logins and ARGON2ID hashes

rave-data volume (/data)
├── <sha256 of anna's login>/     her Rave data: db.sqlite (cache, settings, connected
│   ├── db.sqlite                 accounts with their logins encrypted), tantivy/ (search
│   ├── tantivy/                  index), image cache, ...
│   └── ...
├── <sha256 of bob's login>/
├── sessions/                     persisted sessions, each encrypted with its own token
└── *.key                         server keys (see below)
```

`./rave-stack export <login>` and `deluser` find a user's Rave directory with
`rav-email-server user-dir <login>` (it is the SHA-256 of the login), so everything about one
user is two directories: their home and their Rave data.

**Per user, not shared:** mail, Sieve filters, Rave settings, the search index, connected
accounts and their stored passwords or OAuth tokens (sealed with keys bound to the user and the
account), identities, calendars, push subscriptions. A user sees only what their own login
opens.

**Shared by all users:**

- **Tika** (if you add it) and Rave's server-wide limits (`FETCH_MAX_PARALLEL_DOWNLOADS`, ...).
- **The OAuth apps.** `GOOGLE_CLIENT_ID` and `MICROSOFT_CLIENT_ID` are one app per server: every
  user's *Sign in with Google / Microsoft* goes through it, and its consent screen shows your
  app's name. An unverified published app shows a warning at sign-in and is limited to 100 users. Each user's tokens are still their own.
- **The server keys** in `/data` (`fetch_account.key`, `identity_smtp.key`, `google_token.key`,
  `background.key`, `.mfa_key`, `vapid.key`, `link_proxy.key`, `image_proxy.key`). They encrypt
  every user's stored logins and authenticator secrets; lose them and users must sign in to
  their accounts again. Back them up with the rest
  of `rave-data`, and keep that backup as private as the mail.

**Usage and quotas.** `./rave-stack list` shows each user's mail and Rave data; Rave shows the
user their own storage under Settings → Server → Status. There are no limits by
default. For one, set e.g. `MAIL_QUOTA=20G` in `.env` and `docker compose up -d`: Dovecot's
quota plugin (count driver) then limits each user, IMAP apps see it, and mail over the limit
is refused for now and fetching waits, so it stays at the source.

**Per-user backup and restore.** `./rave-stack export anna@example.com` writes
`export-info.txt`, `mail.tar` (her home) and `rave-data.tar`. To restore it (same or another
stack), make the user and unpack both:

```bash
./rave-stack adduser anna@example.com
tar -xzf rave-export-anna_at_example.com-*.tar.gz
docker compose exec -T -e U=anna@example.com dovecot sh -c 'h=$(doveadm user -f home "$U") && tar -C "$h" -xf - && chown -R "$(doveadm user -f uid "$U"):$(doveadm user -f gid "$U")" "$h"' < mail.tar
docker compose stop rave
docker compose run --rm --no-deps -T --entrypoint sh rave -c 'd=$(/app/rav-email-server user-dir anna@example.com); mkdir -p "$d" && tar -C "$d" -xf -' < rave-data.tar
docker compose start rave
```

Her connected accounts only work again on a stack with the same server keys (the same
`rave-data` volume, or one restored from its backup); otherwise she signs in to them again.

**Removing a user.** `./rave-stack deluser anna@example.com` shows what will go, offers an
export, and asks for the login to be typed. It removes the passwd line, the home and the Rave
directory, restarting Rave for a moment so it lets go of the user's database; other users stay
signed in. In a single-user setup ([below](#single-user-mode)) the home is the whole mail
directory and is kept.

## Using an existing Maildir

The mail store can be a directory on the host instead of the `mail` volume, e.g. the Maildir
of a server you are moving from, or a ZFS clone of it to test with. Everything is set in `.env`:

| Setting | Meaning |
|---|---|
| `MAIL_DATA=/path` | The host directory mounted at `/srv/vmail`. Unset: the `mail` volume. |
| `MAIL_UID`, `MAIL_GID` | The numeric owner of the mail files. Dovecot reads and writes as this uid only. |
| `MAIL_HOME` | Each user's home (Sieve scripts), a Dovecot template. Default `/srv/vmail/%{user \| domain}/%{user \| username}`. |
| `MAIL_PATH` | The Maildir. Default `%{home}/Maildir`. |
| `MAIL_LAYOUT` | `maildir++` (folders as `.Folder` dirs, INBOX at the root; the default) or `fs` (folders as plain directories, `Archive/2024`). |
| `MAIL_UTF8` | `yes`: folder names on disk in UTF-8 (`Köp`); `no`: IMAP's modified UTF-7 (`K&APY-p`, the default). |
| `MAIL_INBOX_DIR` | INBOX as a directory below the Maildir, e.g. `Inbox` (fs layouts). Empty: the Maildir root. |
| `MAIL_FOLDERS_AUTO` | `subscribe` (default) creates Sent, Drafts, Junk, Trash, Archive; `no` leaves an existing tree alone. |

These map to Dovecot 2.4's `mail_uid`, `mail_gid`, `mail_home`, `mail_path`,
`mailbox_list_layout`, `mailbox_list_utf8`, `mail_inbox_path` and the namespace's `auto`;
`dovecot/start.sh` writes them to `/etc/dovecot/stack.conf` at every start.

**Owner.** Mail on the old host belongs to some user there; inside the container only the
number counts. Check it and use the numbers:

```bash
stat -c '%u %g %U' /tank/mail-test/Maildir
# 1000 1000 anna   ->  MAIL_UID=1000  MAIL_GID=1000
```

Dovecot never changes the owner of existing files (`start.sh` only takes over the top
directory of a new, empty, root-owned volume).

**Dovecot's own files** in the Maildir (`dovecot.index*`, `dovecot-uidlist`,
`dovecot-keywords`, `dovecot.list.index*`) are reused as they are, which keeps message UIDs and
keywords (Rave's tags), so other mail apps do not download everything again. If the old server
kept its indexes elsewhere (`mail_index_path`), Dovecot rebuilds them here; that is safe but
takes a while for a large archive.

**Never let two Dovecots serve the same Maildir at once.** Both would write `dovecot-uidlist`
and the indexes, and UIDs or flags can be lost. Test on a copy or a clone, or stop the old
server first.

### Single-user mode

An existing server often logs in with a bare name (`anna`) and has one Maildir. Point the home
at a fixed directory and add that login:

```
MAIL_DATA=/srv/old-mail          # contains Maildir/ (or mail/, Inbox/, ...)
MAIL_HOME=/srv/vmail             # every login's home is the whole directory
MAIL_PATH=%{home}/Maildir
```

```bash
./rave-stack adduser anna
```

Only one user makes sense this way (every login would see the same mailbox). Fetched mail goes
to the LMTP recipient `anna`, which is the login (`LMTP_RECIPIENT={login}`), so nothing else
changes. `deluser` removes the login and the Rave data but keeps the mail.

### Example: fs layout with UTF-8 folder names

A tree like `mail/Inbox`, `mail/Archive`, `mail/Work`, `mail/Köp`, owned by uid 1000:

```
MAIL_DATA=/tank/mail-test
MAIL_UID=1000
MAIL_GID=1000
MAIL_HOME=/srv/vmail
MAIL_PATH=%{home}/mail
MAIL_LAYOUT=fs
MAIL_UTF8=yes
MAIL_INBOX_DIR=Inbox
MAIL_FOLDERS_AUTO=no
```

Check what Dovecot sees before signing in to Rave:

```bash
docker compose up -d
./rave-stack adduser anna
docker compose exec dovecot doveadm mailbox list -u anna
docker compose exec dovecot doveadm mailbox status -u anna messages '*'
```

If your Sent, Drafts, Junk and Trash folders have other names, Rave still finds them when they
carry special-use flags; otherwise it guesses common names.

### Testing against a ZFS clone of the real archive

A clone costs no space until it is written to, and the real dataset is never touched.
`tank/mail` stands for the dataset that holds the Maildir:

```bash
# 1. A snapshot and a writable clone of it
zfs snapshot tank/mail@rave-test
zfs clone -o mountpoint=/tank/mail-rave-test tank/mail@rave-test tank/mail-rave-test

# 2. The stack on the clone (in .env): MAIL_DATA=/tank/mail-rave-test (or the directory
#    inside it that holds the Maildir) plus the layout settings above, then
docker compose up -d
./rave-stack adduser anna            # the login the old server used

# 3. Test: sign in, search, add a connected account, ...

# 4. Throw it all away
docker compose down -v               # -v: also Rave's cache and the test user list
zfs destroy tank/mail-rave-test
zfs destroy tank/mail@rave-test
```

The clone has its own copy of Dovecot's index files, so the old server can keep running on the
real dataset meanwhile. Do not point the test at the live dataset itself.

## Keeping one login's mail on another server

`MAIL_PROXY_*` in `.env` lets Dovecot hand one login on to another IMAP server: the person
signs in with this stack's login and password, and Rave, native apps and the search see the
mailbox there. Fetched mail for that login is stored there too. See `.env.example` and
[configuration.md](../../docs/configuration.md#keeping-one-logins-mail-on-another-server-mail_proxy_).

## Native mail apps (IMAPS)

Rave is the intended way in, but Thunderbird, Apple Mail or a phone's mail app can use the same
mailbox over IMAPS. It is off by default. To turn it on:

1. Put a certificate for the host name the apps will use in a directory, as `tls.crt` (with
   the full chain) and `tls.key`, e.g. copied from your reverse proxy. A self-signed one works
   too, but apps will warn:

   ```bash
   mkdir certs && openssl req -x509 -newkey rsa:2048 -nodes -days 825 \
     -subj /CN=mail.example.com -keyout certs/tls.key -out certs/tls.crt
   ```

2. In `.env`:

   ```
   COMPOSE_FILE=docker-compose.yml:compose.imaps.yml
   IMAPS_CERT_DIR=./certs
   #IMAPS_PORT=993
   ```

3. `docker compose up -d`, open port 993 in the firewall, and set up the app with server
   `mail.example.com`, port 993, SSL/TLS, normal password, and the Rave login as user name.

Only IMAPS (TLS from the first byte) is published; plain IMAP, LMTP and ManageSieve stay on the
internal network. A renewed certificate needs `docker compose restart dovecot`. For sending,
the app uses each account's own SMTP server, as Rave does.

## Filters and vacation

Filters are each user's Sieve script on Dovecot, edited in Rave (Settings → Filters) over
ManageSieve (`SIEVE_SCRIPT=active`). Dovecot runs the script when Rave delivers fetched mail
over LMTP, also when nobody has Rave open. Rules can file into folders (made when missing),
mark as read, star and tag (Rave's tags are IMAP keywords, set with `imap4flags`).

Sieve cannot send mail in this stack, since there is no mail server: the `vacation` and
`enotify` extensions are off (a script using them is refused when saved), and `redirect`
(Rave's *Forward* action) fails at delivery, which keeps the message in INBOX. Use Rave's own
**vacation responder** (Settings → Vacation): it answers through the account of the address
the mail is for (*Send through*), while `BACKGROUND_WATCH` keeps watching with no window open.

## Backup and restore

What to back up:

| Volume | Holds |
|---|---|
| `mail` (or `MAIL_DATA`) | Everyone's mail and Sieve filters. |
| `dovecot-auth` | The user list (password hashes). |
| `rave-data` | Rave's per-user databases, search indexes and settings, connected accounts, sessions, each user's Files (`<user>/files/`, kept nowhere else unless `FILES_DIR` is set, below), and the **server keys** that decrypt the stored account logins. |
| `chat-config` | Chat profile: the homeserver config, the bridges' registrations and every token (appservice tokens, the registration token, the homeserver admin's password). |
| `chat-secrets` | Chat profile: what Rave reads of those (registration token, bridge list and secrets). |
| `matrix-data` | Chat profile: the homeserver's database: each user's internal Matrix account and all bridged chat history. |
| `<bridge>-data` | Chat profile: each bridge's config and its network sign-ins (`whatsapp-data`, `signal-data`, ...). |

Caddy's volumes only hold certificates it can get again. The Tika container (optional) is
stateless.

**Files on another disk or share** (`FILES_DIR`, see
[where the files are kept](../../docs/files.md#where-the-files-are-kept)): the contents of
Files can live outside `rave-data` while the databases stay there. Mount the folder into the
`rave` service in `compose.override.yml`, add that file to `COMPOSE_FILE` in `.env` (Compose
reads `compose.override.yml` by itself only when `COMPOSE_FILE` is not set, and the stack sets it
as soon as previews, the editors or the chat are on), and set `FILES_DIR` in `.env`:

```yaml
services:
  rave:
    volumes:
      - /mnt/nas/rave-files:/files
```

```bash
# .env: FILES_DIR=/files
# .env: COMPOSE_FILE=...:compose.override.yml   (append it to the list there)
docker compose stop rave
docker compose run --rm --no-deps --entrypoint /app/rav-email-server rave files-move
docker compose up -d rave
```

`files-move` moves what is kept in `rave-data` so far (skip it on a new install); it refuses
while the `rave` service runs (the server holds `rave.lock` in `rave-data`). The folder must exist
on the host: Rave does not make it, and refuses Files while it is missing or is not the one this
`rave-data` keeps its files in. `./rave-stack` `export`, `deluser` and `backup` include
`FILES_DIR` (`files.tar` in an export, `files.tar.gz` in a backup; `export` and `deluser` stop
with an error when the folder cannot be reached rather than leave the files out or behind);
restore that one into the folder the same way as `rave-data.tar.gz`.

**A consistent copy** with Rave stopped (nothing is fetched, sent or written meanwhile; people
stay signed in):

```bash
./rave-stack backup /backups
# /backups/rave-backup-<time>/{mail,dovecot-auth,rave-data}.tar.gz
# with chat also {chat-config,chat-secrets,matrix-data,whatsapp-data,...}.tar.gz
```

When the stack has chat volumes (the chat profile has run), the backup copies them too, and stops
the homeserver and the running bridges while it does (its database can only be copied when it is
stopped). Messages wait at the networks meanwhile and come in after the restart. Only the volumes
docker has made are copied. The backup directory is readable by its owner alone.

Mail that is still at the source when Rave is stopped is fetched after the restart, so a backup
loses nothing. With `MAIL_DATA` on ZFS or btrfs you can instead stop Rave, snapshot, and start
it again (`docker compose stop rave`, `zfs snapshot ...`, `docker compose start rave`), and back
up `rave-data` and `dovecot-auth` as above.

**Restore** into an empty stack (same `.env`):

```bash
docker compose down -v            # careful: removes the current volumes
docker compose up -d dovecot      # creates fresh volumes
docker compose exec -T dovecot tar -C /etc/dovecot/auth -xzf - < dovecot-auth.tar.gz
docker compose exec -T dovecot tar -C /srv/vmail -xzf - < mail.tar.gz
docker compose run --rm --no-deps -T --entrypoint tar rave -C /data -xzf - < rave-data.tar.gz
# Chat (only if the backup has it): every other file into the volume of its name
for f in chat-*.tar.gz *-data.tar.gz; do
  v=${f%.tar.gz}
  [ -f "$f" ] && [ "$v" != rave-data ] || continue
  docker compose run --rm --no-deps -T -v "$v:/v" --entrypoint tar rave -C /v -xzf - < "$f"
done
docker compose up -d
```

Restore all the chat volumes together, with `rave-data`: Rave's chat sessions, the homeserver's
accounts and the bridges' sign-ins belong together. Without them, every user's chat has to be
set up again and every network signed in to again.

Per-user export and restore: [Several users](#several-users).

## Upgrading

```bash
./rave-stack update --dry-run   # what it would change
./rave-stack update             # the latest release (or: ./rave-stack update 0.9.0)
```

A release can change the stack's own files as well as the image: the compose files, Dovecot's
configuration and start script (`dovecot/`), Tika's (`tika/`), the `Caddyfile`. Those are mounted
from this directory, so `docker compose pull` alone never brings them. `update` does:

1. It runs the `rave-stack` of the release you update to (so the release's own list of files and
   steps is used).
2. It brings the stack's files to the release's tag:
   - **In a git checkout** (the `git clone` above): it fetches the tags and moves the checkout to
     the tag (`git merge --ff-only` on your branch, or a checkout of the tag if HEAD is detached).
     Files you changed that the release does not change are carried along. If the release changes
     a file you changed, yours is kept and the release's is written beside it as `<file>.new`.
     A checkout with commits of your own is not moved: merge the tag yourself, then run `update`
     again. `--no-git` downloads the files instead.
   - **Otherwise** it downloads them from GitHub at the tag. A file that is as a release had it is
     replaced; one you changed is kept, with the release's version as `<file>.new` (only when the
     release changes it). What it wrote is recorded in `.rave-stack.sums`, which is how the next
     update tells your changes from a release's.

   Merge a `.new` file into yours (`diff -u <file> <file>.new`) and delete it.

   A `dovecot/dovecot.conf` you changed that lacks the release's `sieve_script rave_flags` block
   (from 0.8.0 and older: it makes fetched mail keep its read, starred and answered state) gets
   that block anyway, right after your `sieve_script personal { … }` (or at the end). Your file is
   saved first as `dovecot/dovecot.conf.before-rave-flags-<time>`; after Dovecot's restart
   `doveconf -n` checks the result, and if Dovecot refuses it your file is put back and Dovecot
   restarted again. A `dovecot.conf` that is not the stack's own (its first line is not
   `# Dovecot 2.4 for the Rave stack…`) is not edited: `update` prints the block, and the fix stays
   off until you add it.
3. It never touches `.env`. New settings in `.env.example` are listed, with those you have set
   already marked.
4. It runs `docker compose pull` and `docker compose up -d` (with `COMPOSE_FILE` and
   `COMPOSE_PROFILES` as `.env` sets them; services you build, such as Rave with
   `compose.build.yml`, are built). Chat and bridge containers whose profile is
   not in `COMPOSE_PROFILES` are then stopped and removed, their volumes kept (Caddy started by
   hand with `--profile caddy` keeps running, and so does chat started with `--profile chat` while
   `MATRIX_MODE=internal` is set, with a warning to put it in `.env`). A `tika` container left by
   0.17 or older, when `COMPOSE_FILE` no longer has Tika, is removed too ([Tika](#optional-older-formats-tika)).
   It restarts Dovecot, Tika or Caddy when their files changed, and shows the services' status. An
   image that cannot be pulled, such as a `RAVE_IMAGE` you built yourself, is named in a warning
   and used as it is.
5. It records in `.rave-stack.applied` the release and the files the running services read
   (`dovecot/`, `tika/`, `Caddyfile`, the compose files). The next `update` compares them with it,
   so files that changed in between, for instance by a `git pull` of your own, still restart their
   service. With no record yet and nothing for the update to move (a checkout you pulled yourself
   before its first `update`), it restarts Dovecot, Tika and Caddy to be sure.

`--dry-run` prints all of that without changing anything (in a git checkout it does fetch the
tags).

**From 0.8.0 and older**, whose `rave-stack` has no `update` yet, fetch the new `rave-stack` first,
in a git checkout too, then update:

```bash
curl -fsSLO https://raw.githubusercontent.com/henrikekblad/rave/main/deploy/stack/rave-stack && chmod +x rave-stack
./rave-stack update
```

In a git checkout this leaves `rave-stack` changed as far as git is concerned, but it is the
release's own file, so `update` moves the checkout as above. (A `git pull` first works too, unless
you changed a file the release also changes: then git refuses with "Your local changes … would be
overwritten by merge", and you need `git stash`, `git pull`, `git stash pop` and to resolve any
conflict yourself.)

The manual way, for a git checkout that follows `main`:

```bash
git pull                        # new compose and Dovecot config
docker compose pull             # new images (or `docker compose build rave` with compose.build.yml)
docker compose up -d
docker compose restart dovecot  # when dovecot/ changed (it reads its files at start)
```

Rave runs its database migrations on start; with `SESSION_PERSIST=true` nobody is signed out.
Read the [changelog](../../CHANGELOG.md) first: some releases rebuild the search index in the
background. The Dovecot and Tika images are pinned (`DOVECOT_IMAGE`, `TIKA_IMAGE`; Gotenberg's too, `GOTENBERG_IMAGE`); raise them
deliberately, and back up before a new Dovecot version.

## Resources

| Service | Memory | Notes |
|---|---|---|
| Rave | 150–500 MB | Grows with the number of users and open mailboxes; fetching holds up to `FETCH_MAX_PARALLEL_DOWNLOADS` × `FETCH_MAX_MESSAGE_MB` at once. |
| Dovecot | 50–200 MB | ARGON2ID costs 64 MB for a moment per password check (each IMAP login; not cached). |
| Rave's OCR worker | up to `OCR_MEMORY_MB` (1 GB) per file | Only while it reads a scan or photo, `OCR_CONCURRENCY` (1) files at a time, one CPU core each. |
| Tika (optional) | up to `TIKA_MEMORY` (1.5 GB) | Only with `compose.tika.yml`. Java; the parser's heap is 1 GB (`tika/tika-config.xml`). |
| Gotenberg (optional) | up to `GOTENBERG_MEMORY` (1 GB) | Only with `compose.office.yml`. LibreOffice starts on the first preview and stops after 15 idle minutes; about 50 MB while stopped. |
| rave-office (optional) | editors ~10 MB, converter up to `RAVE_OFFICE_CONVERT_MEMORY` (1 GB) | The converter with `compose.convert.yml` or `compose.editors.yml`, the editors with `compose.editors.yml`. nginx serving static files; the converter runs a CLI per preview (about 0.3 s for a slide deck) and idles at a few MB. |

So about 1 GB of RAM without the optional services, and 1–2 CPU cores. Disk: the mail itself, plus Rave's cache and
index, which for a mailbox whose bodies are all cached is roughly as large again.

Rave reads attachment text itself (below), two files at a time; it is busiest while old mail is
read for the first time.

<a id="tika-optional"></a>

## Optional: older formats (Tika)

From 0.18 Rave reads the text of attachments itself: PDF (the text layer), Word, Excel and
PowerPoint (docx, xlsx, pptx and the old doc, xls, ppt), OpenDocument, RTF, text, CSV, HTML and
attached messages ([which types, and how](../../docs/search.md)). Scanned pages and
images are its [built-in OCR](#ocr-for-scanned-attachments)'s. So Tika is no longer part of the
stack, and not recommended: leaving it out saves a Java container of up to 1.5 GB.

Tika only adds the rare formats Rave does not read (Excel's binary xlsb, Word 95
files, ...) and a second try for a file Rave's readers fail on. To keep it, in `.env`:

```bash
COMPOSE_FILE=docker-compose.yml:compose.tika.yml   # with other overrides: join them with ':'
#TIKA_MEMORY=1536m
```

then `docker compose up -d`. Rave reads first either way; Settings → Server → Status says
*Tika (TIKA_URL) reads the other types*. When Tika does not answer, only the attachments Tika
alone reads wait for it.

**Upgrading from 0.17 or older.** `./rave-stack update` removes the old `tika` container (it is
no longer in `docker-compose.yml`, unless `COMPOSE_FILE` has `compose.tika.yml`) and says how to
keep it. After the upgrade Rave goes through each user's messages once and reads again the
attachments that gave no text; the text Tika read before stays in the index.

## OCR for scanned attachments

From 0.18 Rave reads scanned PDF pages and images itself: its
[built-in OCR](../../docs/search.md#built-in-ocr) is on in the image, with the language
data of Rave's 12 interface languages (`OCR_LANGS`; by default English and your users'
languages). `TIKA_OCR` is not used.

**`compose.ocr.yml` is deprecated.** It is now empty and harmless, `./rave-stack update` takes it
out of `COMPOSE_FILE` in `.env` by itself (and says so), and the file goes away in 0.19;
`TIKA_OCR_LANGS` is no longer used: if it listed languages your users' interface languages do
not cover, set `OCR_LANGS` to the same list (and, for languages outside Rave's 12, add their data
with `OCR_TESSDATA`, [languages](../../docs/search.md#languages)); the update and Rave's
log say so. If you keep Tika for older formats, it needs 1.5 GB instead of 2.5 GB. The image
`compose.ocr.yml` built is left behind: `docker image rm rave-tika-ocr:local` frees about 1 GB
(the update reminds you). How OCR in
Tika worked up to 0.17: [OCR in Tika](../../docs/search.md#ocr-in-tika).

## Office previews

Word, Excel, PowerPoint, OpenDocument (Writer, Calc, Impress) and RTF attachments and files can
open in the preview like a PDF: a converter turns them into PDF and Rave shows it with the same
viewer. Without a converter they are offered for download. There are two, both optional:

- **`office-convert`** (`compose.convert.yml`), from the `rave-office` image, previews `.doc`,
  `.docx`, `.odt`, `.rtf`, `.ppt`, `.pptx` and Excel files (`.xlsx`, `.xlsm`, `.xltx`, `.xltm`:
  every sheet, as it prints) with ArtCraft's command-line tools, 5–20 times faster than
  LibreOffice. Start here. It needs no second host name and no Files; the
  [document editors](#document-editors-beta) (`compose.editors.yml`) bring the same converter, so
  with them you need not add it.
- **Gotenberg** (`compose.office.yml`, below) adds previews of old Excel files (`.xls`) and
  OpenDocument presentations (`.odp`), previews `.ods` with its styles and page setup
  (`office-convert` shows only its data), and takes over when `office-convert` cannot read a
  file. It is LibreOffice, about 1 GB to download; without it `.xls` and `.odp` download
  instead.

**The converter.** In `.env`:

```bash
COMPOSE_FILE=docker-compose.yml:compose.convert.yml   # with other overrides: join them with ':'
#RAVE_OFFICE_CONVERT_MEMORY=1g
#RAVE_OFFICE_CONVERT_CPUS=1
```

then `docker compose up -d`. The override adds the `office-convert` service
(`ghcr.io/henrikekblad/rave-office`, pinned to this release, about 500 MB) on a network of its
own with no way out (`office-cli`), and sets `OFFICE_CLI_URL=http://office-convert:3000` for
Rave; `/api/health` then lists `office_preview`. Its isolation is described under
[Document editors](#document-editors-beta).

**Gotenberg** ([gotenberg.dev](https://gotenberg.dev)) turns files into PDF with LibreOffice. Off
by default. In `.env`:

```bash
COMPOSE_FILE=docker-compose.yml:compose.office.yml   # with other overrides: join them with ':'
#GOTENBERG_MEMORY=1g
#OFFICE_PREVIEW_MAX_MB=25
#OFFICE_PREVIEW_CACHE_MB=500
```

then `docker compose up -d`. The override adds a `gotenberg` service
(`gotenberg/gotenberg:9.12.0-libreoffice`, the variant without Chromium, about 1 GB to download)
and sets `OFFICE_CONVERTER_URL=http://gotenberg:3000` for Rave; `/api/health` then lists
`office_preview`, and the preview shows *Converting the document for preview…* the first time
(usually under a second, longer for large spreadsheets and presentations or when LibreOffice has
to start). To turn it off, take the override out of `COMPOSE_FILE` and `docker compose up -d`.

**What is sent.** Only attachments whose content type and file name agree on `.doc`, `.docx`,
`.odt`, `.rtf`, `.xls`, `.xlsx`, `.ods`, `.ppt`, `.pptx` or `.odp` (a generic
`application/octet-stream` goes by the name; CSV stays a text preview), up to
`OFFICE_PREVIEW_MAX_MB` (25 MB), and only when the file's first bytes match its format (ZIP for
the Office Open XML and OpenDocument formats, OLE for `.doc`, `.xls` and `.ppt`, `{\rtf` for RTF),
so an HTML page renamed to `.doc` is never handed to LibreOffice. It is sent as `document.<ext>`
(the real name is not sent), at most `OFFICE_PREVIEW_CONCURRENCY` (2) at a time, each within
`OFFICE_PREVIEW_TIMEOUT_SECS` (60 s). Each user has at most two previews converting at a time and
a few more wait before the server answers *busy* (the preview asks again by itself); a file that
fails is not sent again for 10 minutes. The answer must be a PDF of at most 50 MB and is only ever
served as `application/pdf` to the pdf.js viewer; documents over 500 pages are not shown. An
encrypted, damaged, too large or timed-out document shows *Download* instead.

**Isolation.** Attachments are untrusted, so Gotenberg gets no published port and sits on a
network of its own (`office`, no way out to the internet) that only Rave joins: it cannot reach
Dovecot or Tika. Its own settings
(`command:` in `compose.office.yml`) also turn off everything but LibreOffice conversion
(`--api-disable-download-from`, `--webhook-disable`, `--pdf-disable-routes`,
`--pdf-disable-stages`), refuse every address LibreOffice might request
(`--libreoffice-deny-public-ips`, `--libreoffice-deny-private-ips`, `--libreoffice-deny-list=.*`;
Gotenberg never loads the images and other content a document links to), keep macros off
(`--libreoffice-enable-macros=false`) and cap LibreOffice's memory
(`--libreoffice-max-memory`, `GOTENBERG_LIBREOFFICE_MEMORY`, 700 MB: a runaway document fails
alone). The container runs with all capabilities dropped and `no-new-privileges`, a read-only
file system (`/tmp`, 512 MB, and `/home/gotenberg` live in memory), one CPU (`GOTENBERG_CPUS`) and
at most 256 processes, and starts a fresh LibreOffice for every document (about 0.3 s more per
conversion, so one document never sees the next). Requests are limited to 30 MB
(`GOTENBERG_BODY_LIMIT`); if you raise `OFFICE_PREVIEW_MAX_MB` above 25, raise it to a few MB more.
Updating an existing stack: `docker compose up -d` creates the `office` network and recreates
`gotenberg` and `rave`.

**Cache.** Converted PDFs are kept per user in `DATA_DIR/<user>/office-preview/` (in the
`rave-data` volume), keyed by a hash of the attachment, so opening it again or after moving the
message does not convert again. Up to `OFFICE_PREVIEW_CACHE_MB` (500 MB) per user, the least
recently viewed removed first, and any not viewed for 30 days; `0` keeps none. The cache is not part of an export and goes with
the user's data when they are deleted.

## Document editors (beta)

Files (`FILES_ENABLED=true`) can open Word, Excel, PowerPoint, PDF files and pictures in
[ArtCraft](https://github.com/storytold)'s editors in the browser and save them back as new
versions (see [Files](../../docs/files.md#editing-beta)). The same image also makes the
previews of Word and PowerPoint files with ArtCraft's command-line tools, many times faster than
LibreOffice. Off by default. The editors run on an origin of their own, never Rave's, so they
need a second host name pointing at this host.

**Why a separate host name?** The editors are large programs from another project, and they open
documents that may come from anyone (a mail attachment, a chat file). If they ran on Rave's own
address, a bug in an editor or a booby-trapped document could run code with your Rave session:
read your mail, send as you, change settings. On an address of their own the browser keeps them
apart (its same-origin rule): they cannot read Rave's cookies, storage or pages, cannot call
Rave's API as you, and get only the one file you opened, handed over by Rave. Their own
`Content-Security-Policy` also stops them from reaching any other server, so a document cannot
send its contents anywhere. Rave refuses an editor address on its own origin for this reason
(details in [deploy/office](../office/README.md#what-the-editors-may-reach)).

In `.env`:

```bash
COMPOSE_FILE=docker-compose.yml:compose.editors.yml   # with Gotenberg: docker-compose.yml:compose.office.yml:compose.editors.yml
FILES_ENABLED=true
RAVE_OFFICE_DOMAIN=office.example.com
#RAVE_OFFICE_PORT=3002            # where your reverse proxy finds the editors (127.0.0.1 only)
#RAVE_OFFICE_IMAGE=rave-office    # an image you built: docker build -t rave-office deploy/office
```

then `docker compose up -d`. The override adds two services from the
[`rave-office`](../office/README.md) image: `office` (the editors, nginx on
`127.0.0.1:${RAVE_OFFICE_PORT}`; with `--profile caddy` Caddy gets a certificate for
`RAVE_OFFICE_DOMAIN` and serves it, using `Caddyfile.editors`) and `office-convert` (the
converter). Rave gets `OFFICE_EDITOR_URL=https://${RAVE_OFFICE_DOMAIN}` and
`OFFICE_CLI_URL=http://office-convert:3000`; `/api/health` lists `office_editor` (and
`office_preview`). Behind your own reverse proxy, forward `RAVE_OFFICE_DOMAIN` to
`127.0.0.1:3002` like Rave's own host name (no WebSockets, no large bodies: GETs of static files
only).

**Which converter.** `compose.editors.yml` extends the `office-convert` service of
`compose.convert.yml`, so the converter is defined once: the editors' file alone gives it, and
listing both files gives the same single service. With the converter alone (either file), Word,
OpenDocument text (`.odt`), RTF, PowerPoint, Excel and OpenDocument spreadsheet (`.ods`, data
only) files are previewed (by the CLIs) and old Excel files (`.xls`) and OpenDocument
presentations (`.odp`) download. With `compose.office.yml` too, Gotenberg takes those, goes first
for `.ods`, and gets any file the CLIs fail on; whichever goes first then gets half of
`OFFICE_PREVIEW_TIMEOUT_SECS`, the other the rest. Same allow-list, size limit, per-user limit
and cache as above; the cache does not care which converter made a PDF.

**Isolation.** The editors' origin only ever gets the bytes of the file being edited, by
`postMessage` from the Rave page (origins checked both ways); Rave refuses the editors' pages its
WebSocket (its API answers them nothing they can read or change), frames them sandboxed (no navigating Rave's page away), and their nginx
lets only `https://${RAVE_DOMAIN}` frame them (`frame-ancestors`) and lets them reach nothing
but their own origin (`Content-Security-Policy`, [deploy/office](../office/README.md#what-the-editors-may-reach)). The converter gets no
published port and sits on a network of its own (`office-cli`, no way out to the internet) that
only Rave joins, with a read-only file system, the files in memory (`/tmp`, 512 MB), all
capabilities dropped, `no-new-privileges`, one CPU (`RAVE_OFFICE_CONVERT_CPUS`), 1 GB
(`RAVE_OFFICE_CONVERT_MEMORY`) and 128 processes; each file is converted in a fresh directory by
a CLI with an empty environment, killed after `OFFICE_PREVIEW_TIMEOUT_SECS`.

**Image.** `ghcr.io/henrikekblad/rave-office` (amd64 and arm64, about 470 MB) is published with
each Rave release under its version, and `compose.editors.yml` pins the one of its release, so
`./rave-stack update` moves both together. To build it yourself from a checkout:
`docker build -t rave-office deploy/office` (it downloads ArtCraft's signed releases and checks
them against pinned checksums and the release key), then `RAVE_OFFICE_IMAGE=rave-office` in
`.env`. Upgrading ArtCraft: [deploy/office/README.md](../office/README.md#upgrading-artcraft).

## Chat

An optional compose profile `chat` runs an internal Matrix homeserver
([Continuwuity](https://continuwuity.org)) with the
[mautrix](https://docs.mau.fi/bridges/) WhatsApp and Signal bridges, for Rave's chat. Off by
default. What users get, how they sign in to each network and the known limits:
[docs/chat.md](../../docs/chat.md).

Chat is in the published Rave image. If you built your own chat image earlier
(`RAVE_IMAGE=rave-local:chat`), remove that line from `.env` so updates pull the published image
again. To build an image without chat: `docker build --build-arg CARGO_FEATURES= -t rave-local .`
from the repository root.

In `.env`:

```bash
COMPOSE_PROFILES=chat          # with Caddy too: COMPOSE_PROFILES=caddy,chat
MATRIX_MODE=internal
```

then `docker compose up -d`. Four services start:

- `chat-init` (one-shot, no network) makes the homeserver config, the bridges' appservice
  registrations and all tokens on the first start and keeps them in the `chat-config` volume; on
  later starts it writes the same files again from the kept tokens, so nothing changes. It also
  writes what Rave reads into the `chat-secrets` volume, mounted read-only in Rave at
  `/chat-secrets`: `registration_token` (Rave creates each user's Matrix account with it) and
  `bridges.json` (each bridge's provisioning URL and shared secret, bot and ghost user IDs).
- `matrix-admin` (one-shot, no network, no log): on a new database it creates the admin account
  `@_rave_admin:chat.internal` before the homeserver's first start, so no Rave user becomes the
  server's admin (its password is in `chat-config`, `secrets/admin_password`), and stops. It has no
  log because Continuwuity prints the password it is given. On every later start it only starts
  and stops on an empty database in memory.
- `matrix`: the homeserver, server name `chat.internal`, **not federated**, no published port.
  Rave and the bridges reach it at `http://matrix:8008` on the `chat` network, which has no way
  out. The bridges are registered at its start (`admin_execute`). One more appservice,
  `doublepuppet` (no URL, a non-exclusive namespace over Rave's `chat.internal` users: not
  `@_rave_admin` or the server's own `@conduit`), gives the
  bridges a token to send as the user themselves (double puppeting): what someone writes on their
  phone shows as their own message, not as a message from their phone number. Only the bridges
  get its token.
- `mautrix-whatsapp`, `mautrix-signal`: the bridges, on `chat` and on `chat-out` (their way out to
  WhatsApp and Signal). Every `chat.internal` user may use them; Rave signs people in through
  their provisioning API (QR code, or a pairing code for WhatsApp). Portals are not encrypted:
  the server is internal and the bridge decrypts the other network's messages anyway. Each
  bridge's settings are in its `/data/config.yaml` (`whatsapp-data`, `signal-data` volumes);
  `chat/bridge-start.sh` sets the wiring on every start, the rest may be changed.
  History: after a WhatsApp login the phone sends its recent history (about three months); the
  newest 100 chats appear at once with their latest messages (see *History* below), older ones
  when a message arrives. Signal gives a linked device no history, so a Signal chat starts at the login. After
  a bridge restart up to 500 missed messages per chat are caught up. Ghost names are what people
  set themselves (WhatsApp push name, Signal profile name), else their phone number; Rave then
  shows the name of the user's own contact with that number (Rave's contacts, seen by that user
  alone). `CHAT_CONTACT_NAMES=true` in `.env` makes the bridges use the names saved in the
  phone's contacts first: only for a server where each contact belongs to one user, since every
  user of the server sees the same ghost names. Names change as the bridge syncs contacts again
  (WhatsApp: after a restart and app-state sync; `!wa sync contacts` in the bridge's management
  room does it at once).

Pictures and files in chat go through Rave: it fetches them from the homeserver with the user's
own login, decrypts those of encrypted rooms and keeps what was opened in a per-user cache in
`DATA_DIR/<user>/matrix/` (encrypted like the rest of the chat store). The cache is capped at
`MATRIX_MEDIA_CACHE_MB` (default 512) per user, and files not opened for as long as the user's
Settings → Chat → Keep media says (90 days by default) are removed daily. Rave serves files up to
`MATRIX_MEDIA_MAX_MB` (default 200) and takes uploads of up to 50 MB each; the homeserver's own
limit and, in bridged chats, what the network takes apply too.

More bridges, all [mautrix](https://docs.mau.fi/bridges/) bridges on the same "bridgev2" base
(one provisioning API, so Rave's Add account works the same for all): `telegram`, `gmessages`
(Google Messages: SMS and RCS through your Android phone), `facebook` (Messenger), `instagram`,
`slack`, `linkedin`, `bluesky` and `twitter` (X). List the ones you want in `.env`, and start each
one's compose profile (named like the bridge) together with `chat`:

```bash
CHAT_BRIDGES=whatsapp,signal,telegram,gmessages
COMPOSE_PROFILES=chat,${CHAT_BRIDGES}
```

`chat-init` registers exactly the bridges in `CHAT_BRIDGES` (default `whatsapp,signal`) and lists
them for Rave, which reads the list when it starts (`docker compose up -d` after editing `.env`
restarts both); adding one later keeps every other bridge's tokens and logins. A bridge taken out
of the list stays registered with the homeserver but is no longer offered in Rave, and its
container (if its profile still runs) idles. Each bridge keeps its data in its own volume
(`telegram-data`, ...) and listens on its usual port inside the `chat` network.

- **Telegram** lets only registered apps in: create one at
  [my.telegram.org/apps](https://my.telegram.org/apps) and set `TELEGRAM_API_ID` and
  `TELEGRAM_API_HASH` in `.env`; without them `chat-init` leaves Telegram out. Sign-in with the
  phone number and the code Telegram sends (Rave does not offer Telegram's QR sign-in: it fails
  for accounts kept in another Telegram data centre than the bridge's first).
- **Google Messages**: QR pairing (Messages on the phone → Device pairing), or, when Messages is
  tied to a Google account, the Google sign-in below.
- **Messenger, Instagram, LinkedIn, X, Google account, Slack token**: these sign in on the
  network's website. Rave asks the user to sign in there in their own browser and paste the
  request the developer tools copy ("Copy as cURL"); Rave picks out the cookies the bridge needs.
  The cookies are kept by the bridge and give full access to the account. Slack can also sign in
  with an email address and the code Slack mails; Instagram, Messenger and LinkedIn also offer a
  username and password sign-in.
- Discord is not included: its bridge's released version still has the older provisioning API.

History after a sign-in: on Telegram, Google Messages, LinkedIn and X the 100 most recent
conversations become rooms at once, as on WhatsApp; Slack brings every conversation, Messenger,
Instagram and Bluesky what their bridge fetches by default. Ghost names carry no "(Network)"
suffix; Rave shows the network's icon.

**History.** A room the bridge makes gets up to `CHAT_BACKFILL_MESSAGES` (default 1000) of the
conversation's latest messages, and each thread a tenth of that (at least 50);
`CHAT_BACKFILL_<BRIDGE>` sets it for one bridge (`CHAT_BACKFILL_SLACK=5000`). It applies to rooms
made from then on: the homeserver cannot put older messages before a room's first ones, so an
existing room gets more history only by being made again. That takes a bridge administrator:
list Matrix IDs (as Settings → Chat shows them, "Chat is on as …") in `CHAT_BRIDGE_ADMINS`,
comma-separated, run `docker compose up -d`, and send the bridge's `delete-portal` command in the
room (`!slack delete-portal`; the prefix is `command_prefix` in the bridge's `config.yaml`). The
room is deleted for everyone on this server who is in it, and the bridge makes it again when the
conversation next syncs or gets a message. After a bridge restart up to 500 missed messages per
room are caught up.

Reserved Matrix user names: `_rave_admin`, and `<bridge>bot` and `<bridge>_*` for every bridge
in `CHAT_BRIDGES` (`whatsappbot`, `whatsapp_*`, `signalbot`, `signal_*`, ...). Idle memory: about
110 MB for the homeserver and 20–25 MB per bridge; each bridge's image is about 200 MB on disk.

WhatsApp does not allow third-party clients; bans are rare but possible.

**Turning chat off**: `./rave-stack chat off`. It takes `chat` and the bridges' profiles out of
`COMPOSE_PROFILES` and comments out `MATRIX_MODE=internal` in `.env`, stops and removes the
homeserver and bridge containers, and restarts Rave without chat. The volumes stay, so
`./rave-stack chat on` brings back the same accounts, chats and network sign-ins (a network may
sign out a linked device that stays offline for weeks); `./rave-stack chat` shows the state. By
hand: take both lines out of `.env`, then `docker compose rm --stop --force matrix chat-init
matrix-admin mautrix-whatsapp mautrix-signal` (and each other bridge that ran) and
`docker compose up -d`. A plain `docker compose up -d`, even with `--remove-orphans`, leaves them
running: a service whose profile is off is not an orphan to compose. Users who had chat on see
"Chat is off on this server" under Settings → Chat; Rave keeps their chat data and does not try
the homeserver until chat is on again. `./rave-stack update` follows `COMPOSE_PROFILES` in `.env`
too, and stops chat containers whose profile is no longer there. To remove chat's data for good,
after turning it off: `docker volume rm` the chat volumes (`docker volume ls`: `chat-config`,
`chat-secrets`, `matrix-data` and `<bridge>-data`, prefixed with the project name).
`./rave-stack backup` copies the chat volumes with the rest
([Backup and restore](#backup-and-restore)).

**Your own Matrix account.** Besides the internal account, each user can connect an account they
already have on another homeserver (Settings → Chat → Your Matrix account). Rave's server signs
in as a new device of that account and keeps its encryption keys (sealed, in the user's data
directory), so whoever runs this server could read those chats: the page says so before
connecting. Sign-in is the homeserver's own page (it sends the browser back to
`<Rave>/api/chat/connect/oauth/callback`, so Rave must be reached over https; set
`MATRIX_PUBLIC_URL` if `WEBAUTHN_RP_ORIGIN` is not that address), a code entered on another
device, or a password where the server still allows one. Nothing in the stack changes for it; Rave
needs a way out to the homeserver. It is offered only with `MATRIX_EXTERNAL=on` in `.env` (in
the `.env.example` new stacks start from; a stack set up before chat came adds the line),
`MATRIX_ALLOWED_PRIVATE_HOSTS` lets users reach a homeserver on your own network (see
[configuration](../../docs/configuration.md)).

## Coming from Gmail's "Check mail from other accounts"

Google is removing Gmail's support for third-party accounts (Gmail Help, *Learn about changes
to third-party email account support in Gmail*,
[answer 17101213](https://support.google.com/mail/answer/17101213)). According to that page:

- Gmail will no longer **fetch mail from other accounts with POP** ("Check mail from other
  accounts").
- **Gmailify** ends: Gmail's spam protection and inbox organisation no longer apply to the
  third-party account.
- **"Send mail as"** through another provider's SMTP server is no longer available.
- New setups are restricted during the transition in the second half of 2026; the features are
  removed in **January 2027**.
- Mail already imported into Gmail stays there.

Google's suggestions are the other provider's own website or app, the Gmail mobile app (which
keeps third-party accounts on Android and iOS), or a mail client that uses IMAP and SMTP.

This stack is such a client, running on your own server, and keeps the "everything in one
inbox" part:

| Gmail feature | In the Rave stack |
|---|---|
| Check mail from other accounts (POP) | Connected accounts, fetched over **IMAP** (IDLE, so within seconds, plus a check every 5 minutes), also with no browser open. Gmail itself can be one of the accounts. |
| "Leave a copy on the server" | *Clean up at the source after N days*: old mail is moved to the account's trash only once Rave knows it is safely here. Off by default. |
| Send mail as | Each address sends through **its own account's SMTP server** with its own login, so SPF and DKIM pass for that domain. |
| Gmailify's spam filtering | The provider still filters; its spam folder can be fetched into Junk here, and moving mail into or out of Junk teaches the provider's filter both ways. |
| Filters and labels | Sieve filters run on delivery (folders, stars, tags), editable in Rave. |
| Gmail search | Rave's own index of everything, including text in PDF and Office attachments. |
| Mobile | Rave installs as an app with push notifications; native apps can use IMAPS. |

Moving over:

1. Start the stack and make your login your main address (e.g. your Gmail address).
2. Add your Gmail account and each account Gmail used to fetch from, with *Receive* and *Send*.
   Under *Existing mail*, *The last N days* pulls in the inbox's recent mail (mail already in the
   mailbox is skipped by Message-ID); *The whole account* brings the whole archive (below), from
   Gmail and from any other IMAP account.
3. Turn Gmail's own "Check mail from other accounts" off, so the other accounts are not read
   twice.
4. When it works, consider *Clean up at the source* per account. It never touches mail the
   whole-account import brought.

**The whole Gmail archive**: choose *The whole account* when adding the Gmail account (or
*Import the whole account…* on its card). The card first shows what it takes: the number of
messages, their size and the days needed, since Gmail allows about 2.5 GB of downloads a day
(`FETCH_IMPORT_DAILY_MB`, default 2048), and warns when the mailbox volume may run short: mail
and its search index take about twice the mail's size at first. Then *Start import*. Rave reads
All Mail once, in the background: Inbox mail to the Inbox, sent mail to Sent, the rest
(including Promotions, Social, Updates and Forums) to Archive, labels as tags, read and starred
as they were, with no notifications for the old mail. It can be stopped and resumed, survives
restarts, and does not import anything twice. Chats, drafts, label colours and Gmail's filters
are not imported. Details:
[docs/other-accounts.md](../../docs/other-accounts.md#importing-a-whole-gmail-account).

**The other accounts' archives**: *The whole account* works for every IMAP account (Outlook /
Microsoft 365, Yahoo, iCloud, Fastmail, your old host's Dovecot), folder by folder. The card lists
the account's folders with their messages and where each goes here (the inbox to the Inbox, Sent
to Sent, the others to folders of the same name, made when missing, optionally under one folder
such as `Old mail`); Trash and Junk only when you tick them, drafts never. The same budget, Stop
and Resume, and nothing twice (also not what *The last N days* already brought). Details:
[docs/other-accounts.md](../../docs/other-accounts.md#importing-a-whole-account-from-another-server).

An IMAP copy tool (e.g. `imapsync`) into the user's mailbox, through the optional IMAPS port,
remains an alternative for a one-off copy.

## Testing

`./test-update.sh` checks `./rave-stack update` offline (no network, no containers): fake
releases in a directory, a stand-in for `docker`, a downloaded stack and a git checkout. It
covers the dry run changing nothing; changed, unchanged, missing and locally edited files
(kept, with `.new`); `.env` untouched and new `.env.example` settings listed; `COMPOSE_FILE`
from `.env`; Dovecot restarted when its files change; a release's newer `rave-stack` running the
update; an image that cannot be pulled; a changed `dovecot.conf` getting the `rave_flags` block
(the same text as the shipped file; put back when `doveconf -n` refuses it, left alone when it is
not the stack's own); the tags list in compact JSON; and in git: the branch moved to the tag,
local changes carried or kept with `.new`, a `rave-stack` fetched with `curl` (the tag's or
main's) not counted as a change, a checkout pulled by hand restarting what `.rave-stack.applied`
says changed, and a checkout with its own commits refused.

`./test.sh` builds Rave from this checkout, starts the stack under a throwaway project name
(your `.env` and volumes are not touched), checks it, and removes everything it made, including
the image it built. It uses a second Dovecot as a fake provider, so no real accounts are
needed. `RAVE_TEST_IMAGE=<image>` tests an existing image instead; `KEEP=1` leaves the stack
running for a look. Needs docker, curl and jq.

It checks: Rave's health; two users made with `rave-stack`; sign-in; IMAP from Rave to
Dovecot; a filter saved over ManageSieve; mail fetched from the provider and delivered over
LMTP with the Sieve rule applied (folder and flag); that each user sees only their own mail;
that Rave reads attachment text itself, with no Tika in the stack; that sending without a *Send through* server is refused
clearly; `passwd`, `export`, `list`; administration in the web (`rave-stack admin`, the
re-authentication, a user added with a one-time password she must change first, disabled across
a restart, enabled again, a non-administrator refused, the log, `deluser` forgetting her in
`server.sqlite`); and that `deluser` removes exactly one user. A second phase
mounts a Maildir made by the test in the fs layout with a UTF-8 folder (`Köp`) and a bare login,
and checks the folders in Rave and an LMTP delivery filed by Sieve into `Köp` on disk. A third
phase (skip it with `SKIP_OCR=1`, or run it alone with `OCR_ONLY=1`) indexes a mail with a text PDF, a scanned PDF and a photo of a
document (`test/ocr/`) with the built-in OCR off (`OCR_ENABLED=false`), then switches it on: the scan and the photo of that mail are read again and found through Rave's
search, the text PDF still is, and a new mail's scanned PDF and PNG are found directly.

## Files in this directory

| File | |
|---|---|
| `docker-compose.yml` | The services, networks, volumes and Rave's settings for the stack. |
| `.env.example` | Everything you may set; copy to `.env`. |
| `compose.build.yml` | Build Rave from this checkout. |
| `compose.imaps.yml` | Publish IMAPS for native apps. |
| `compose.ocr.yml` | Empty since 0.18 (OCR is built into Rave); goes away in 0.19. |
| `compose.tika.yml` | Optional Tika, a second reader of attachment text. |
| `compose.office.yml` | Previews of Office and OpenDocument attachments (Gotenberg). |
| `compose.convert.yml` | Previews of Word, Excel, PowerPoint, OpenDocument text and spreadsheet, and RTF files (`rave-office`'s converter). |
| `compose.editors.yml` | Document editors for Files (`rave-office`, beta), with the converter of `compose.convert.yml`. |
| `dovecot/dovecot.conf` | Dovecot 2.4: passwd-file users, IMAP/LMTP/ManageSieve, Sieve, no FTS. |
| `dovecot/start.sh` | Writes the storage settings from `.env`, then starts Dovecot. |
| `tika/tika-config.xml` | Tika's memory and time limits (`compose.tika.yml`). |
| `tika/Dockerfile`, `tika/install-ocr-langs.sh`, `tika/tika-config-ocr.xml` | The Tika image and settings with OCR, as `compose.ocr.yml` used them up to 0.17. |
| `chat/init.sh` | Chat profile: makes the homeserver config, bridge registrations and secrets. |
| `chat/bridge-start.sh` | Chat profile: applies the wiring to a bridge's config, then starts it. |
| `Caddyfile` | The optional HTTPS proxy. |
| `Caddyfile.editors` | The same with the editors' host name (`RAVE_OFFICE_DOMAIN`), used with `compose.editors.yml`. |
| `rave-stack` | User management, export, backup and updates. |
| `.rave-stack.sums` | Written by `./rave-stack update` outside a git checkout: the files as the last update installed them. |
| `.rave-stack.applied` | Written by `./rave-stack update`: the release and the files the running services read, as it last applied them. |
| `test.sh`, `test/` | The end-to-end test. |
| `test-update.sh` | Offline test of `./rave-stack update`. |
