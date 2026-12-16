# Rave on CasaOS and ZimaOS

[CasaOS](https://casaos.zimaspace.com/) and [ZimaOS](https://www.zimaspace.com/zimaos) run apps
from a Docker Compose file with some extra metadata. Rave's app
([deploy/casaos](../deploy/casaos/docker-compose.yml)) has the same pieces as the
[Docker stack](../deploy/stack/README.md): Rave, Dovecot as the mailbox store, and the converter
for previews of Office files. It answers over plain http on your LAN, on port **3011**.

You need an amd64 or arm64 machine with about 1.5 GB of free memory. The converter needs little
when idle and up to 1 GB while it converts a file. Rave's built-in OCR can take up to 1 GB more for a moment while it reads a scanned PDF or a photo (`OCR_MEMORY_MB`, one file at a time).

Since 0.19 the app previews Office files and no longer has Apache Tika: Rave reads attachment
text itself (PDF, Office, OpenDocument, scans with OCR), and the converter from the
[rave-office](../deploy/office/README.md) image turns Word, PowerPoint, Excel, OpenDocument text
and RTF files into PDF for the preview (`OFFICE_CLI_URL`). It runs only the converter, not the
document editors, read-only, with no network access and capped at 1 GB of memory, 1 CPU and 128
processes; only Rave reaches it. Old Excel files (`xls`) and OpenDocument presentations (`odp`)
are offered for download. Updating the app replaces its compose file, which has no Tika any
more, so there is nothing to change; should a `rave-tika` container still be running after the
update, `docker rm -f rave-tika` removes it.

## Installing

**From the App Store**, once Rave is listed there: open the App Store, search for *Rave*, and
press *Install*.

**As a custom app**, until then or for another version:

1. Download [docker-compose.yml](https://raw.githubusercontent.com/henrikekblad/rave/main/deploy/casaos/docker-compose.yml).
2. Open the dialog for a custom app:
   - **CasaOS:** on the dashboard, the **+** next to *App* → *Install a customized app*, then
     the import icon at the top right → *Docker Compose* → paste the file or drop it in → *Submit*
     → *OK*.
   - **ZimaOS:** the **+** next to *Apps* → *Install Custom App* → *YAML* (top right) → paste the
     file.
3. Press *Install*. The first start pulls three images (about 900 MB) and takes a minute or two.

There is nothing to fill in first: no user and no default password. You make the first
administrator in the browser.

## First steps

1. Open Rave from the dashboard (`http://<your server's address>:3011`). With no users yet it
   shows **Create the first administrator**.
2. Find the **setup code** in Rave's log. Rave prints it when it starts, between the lines
   `Rave first-run setup`:
   - **CasaOS:** the **⋮** at the top right of the Rave card → *Settings*, then the terminal
     icon at the top right of the *rave Settings* window → the *Logs* tab. It shows all three
     services in one log; the code is in the lines that start with `rave`.
   - **ZimaOS:** the **⋯** at the top right of the Rave card → *Logs*, and the *rave* tab (or
     *All*).
   - **A shell on the host:** `docker logs rave 2>&1 | grep -A4 'first-run setup'`.

   Copy the code into the page, choose a login (`admin`, or an address such as
   `you@example.com`) and a password, and press *Create administrator*. Then sign in with them.
   The code changes when Rave restarts, works only while Rave has no users, and the page is gone
   for good once the administrator exists. It keeps someone else on your network from claiming
   a fresh install first: they would need your server's log too.
3. Add your mail accounts: Settings → My account → Accounts → *Add account*. A Gmail
   [app password](https://myaccount.google.com/apppasswords) works once the
   Google account has [2-Step Verification](https://myaccount.google.com/signinoptions/twosv) on (the
   normal Google password does not work); see
   [other accounts](other-accounts.md) for *Sign in with Google* and *Sign in with Microsoft*.
   Under *Existing mail*, choose how much of the old mail to bring in.
4. More people: Settings → Administration → Users. Before that page opens, an administrator
   needs two-step verification (an authenticator app, under Settings → My account → Security).
   On a home network you can set `RAVE_ADMIN_REQUIRE_2FA=false` instead.

Each person's mail is fetched into their own mailbox in Dovecot, run through their filters, and
indexed for search, including the text in PDF and Office attachments.

## Where the data is

| Folder | What |
|---|---|
| `/DATA/AppData/rave/data` | Rave's settings, caches, search indexes, and the keys that decrypt connected accounts |
| `/DATA/AppData/rave/mail` | The mailboxes (Maildir, owned by UID 1000) |
| `/DATA/AppData/rave/auth` | The user list and the doveadm API key |

Back up all three together, and keep the backup as private as the mail: it holds the keys to the
connected accounts. Uninstalling keeps these folders unless you tick *Delete userdata* (CasaOS) or
*Delete app data* (ZimaOS); installing again picks them up.

## Files

Files, your own files and folders next to the mail with versions, a trash and every mail
attachment in one place ([Files](files.md)), is on since 0.19. To hide it, open the app's settings (CasaOS: the **⋮** on the Rave card → *Settings*; ZimaOS: the **⋯** → *Manage*), set the environment variable `FILES_ENABLED` on the **rave** tab to `false`, then *Save* (an app installed before 0.19 has no such variable: add it with the value `true` to turn Files on).
Each user's files are kept under `/DATA/AppData/rave/data/<user>/files/`, so they are in the backup of that
folder and nowhere else. Each user may store 5 GB (`FILES_QUOTA_MB`, or a quota per user under
Administration → Users), and one upload may be up to `FILES_MAX_UPLOAD_MB` (2 GB); a reverse
proxy in front must accept bodies that large ([reverse proxy](reverse-proxy.md)). The document
editors are not available here: they need a host name of their own, which only the
[Docker stack](../deploy/stack/README.md#document-editors-beta) sets up.

## HTTPS and use from outside

The app runs with `COOKIE_SECURE=auto`: over plain http on the LAN the sign-in cookie is a plain
one, so the browser keeps it, and over https it is `Secure`, so the browser never sends it over
plain http ([details](configuration.md#cookies-over-http-and-https)). Passkeys, push
notifications and installing Rave as an app need HTTPS. For those, and before you open Rave to
the internet:

1. Put an HTTPS reverse proxy in front of port 3011, such as Nginx Proxy Manager, Caddy or Traefik
   (all available as CasaOS apps; [examples](reverse-proxy.md)). Nothing to change in Rave for
   the cookies: the proxy's `X-Forwarded-Proto: https` (or the page's own https address) makes
   them `Secure`.
2. Set `TRUSTED_PROXIES` in the rave service to the proxy's own address (for example
   `192.168.1.5`, or `172.17.0.1` for a proxy app on the same machine that reaches Rave through
   the published port), so Rave sees each client's address for its sign-in limits. It is empty
   by default: port 3011 is open to the whole LAN, and every address listed there could claim to
   be any client. The cookies need nothing: the page's own https address makes them `Secure`
   even before the proxy is listed.
3. For passkeys, set `WEBAUTHN_RP_ID=mail.example.com` and
   `WEBAUTHN_RP_ORIGIN=https://mail.example.com` in the rave service. With an https
   `WEBAUTHN_RP_ORIGIN` every cookie is `Secure`, so sign in through the proxy's address from
   then on, not over http on port 3011.

Up to 0.10 the app ran with `ENVIRONMENT=development` for plain http and created the first
administrator from `RAVE_ADMINS` and `RAVE_ADMIN_PASSWORD`. An install made then keeps its users
and settings; you can set `ENVIRONMENT=production` and remove `RAVE_ADMIN_PASSWORD`. **Keep
`RAVE_ADMINS` set to your administrator's login** (the old file had `RAVE_ADMINS: admin`): there
it is what makes them an administrator, and the first-run page never runs on an install that
has users. If you switch such an install to the new compose file, copy that value into its
`RAVE_ADMINS` before you save, or nobody can open Settings → Administration. The old file also
trusted every private address in `TRUSTED_PROXIES`; empty it (or narrow it to your proxy).

## Updating

**From the App Store:** the app's update when a new version is listed.

**A custom install:** open the app's settings (CasaOS: the **⋮** on the Rave card → *Settings*;
ZimaOS: the **⋯** on the Rave card → *Manage*), and on the **rave** tab change the tag to the new
version, for example `0.11.0`. Press *Save*: the new image is pulled and the container
recreated. Database migrations run at start; the mail, users and settings in
`/DATA/AppData/rave` stay. Read the [changelog](../CHANGELOG.md) first.

## A shell when you need one

Everything day to day is in the web: users (Settings → Administration → Users), passwords,
accounts and filters. For the rest, the [stack guide](../deploy/stack/README.md) applies, with
`docker exec` in place of `./rave-stack`. ZimaOS has a terminal in each app's menu (the **⋯**
on the card → *Terminal*, with a tab per container), and CasaOS one in the app's settings (the
terminal icon at the top right → *Terminal*). For example, a new password for a user when no
administrator can sign in, from the **rave** container:

```bash
printf '{"op":"set_password","username":"anna","password":"new password here"}' |
  /app/rav-email-server user-directory passwd-file /etc/dovecot/auth/passwd
```

Or from the host's shell, with `docker exec -i rave` in front of `/app/rav-email-server`.

## What is different from the stack

- Port 3011 on every address of the host, instead of 127.0.0.1:3001.
- The Dovecot settings are inside the compose file, because CasaOS has no place for
  extra files. The storage settings are the stack's defaults (Maildir++, UID 1000).
- No Caddy, document editors, IMAPS for native mail apps, or `MAIL_PROXY_*`. For those, run the
  [Docker stack](../deploy/stack/README.md) instead.
- No Gotenberg: `xls` and `odp` files are not previewed.
- **Chat: your own Matrix account only.** With `MATRIX_EXTERNAL` set to `on` (the app's
  default; `off` turns it off), users can connect their own Matrix account (matrix.org or another
  homeserver) under Settings → Chat. The bridges (WhatsApp, Signal, ...) need the Docker stack,
  the LXC install or the all-in-one image ([docs/chat.md](chat.md)).
