# Rave on umbrelOS

[umbrelOS](https://umbrel.com/umbrelos) runs apps from an app store: a folder with a manifest
(`umbrel-app.yml`) and a Docker Compose file. Rave's app
([deploy/umbrel/rave](../deploy/umbrel/rave/docker-compose.yml)) has the same pieces as the
[Docker stack](../deploy/stack/README.md) and the [CasaOS app](casaos.md): Rave, Dovecot as the
mailbox store, and the converter for previews of Office files. umbrelOS opens it on port
**3311**, over http and https, behind the Umbrel login.

You need umbrelOS 2.0 or later (tested on 2.0.1) on an amd64 or arm64 machine with about 1.5 GB
of free memory. The converter needs little when idle and up to 1 GB while it converts a file.
Rave's built-in OCR can take up to 1 GB more for a moment while it reads a scanned PDF or a photo (`OCR_MEMORY_MB`, one file at a time).

Since 0.19 the app previews Office files and no longer has Apache Tika: Rave reads attachment
text itself (PDF, Office, OpenDocument, scans with OCR), and the converter from the
[rave-office](../deploy/office/README.md) image turns Word, PowerPoint, Excel, OpenDocument text
and RTF files into PDF for the preview (`OFFICE_CLI_URL`). It runs only the converter, not the
document editors, read-only, with no network access and capped at 1 GB of memory, 1 CPU and 128
processes; only Rave reaches it. Old Excel files (`xls`) and OpenDocument presentations (`odp`)
are offered for download. Updating the app replaces its compose file, which has no Tika any
more, so there is nothing to change; should a `rave_tika_1` container still be running after the
update, `docker rm -f rave_tika_1` removes it.

## Installing

Rave is not in the Umbrel App Store yet (see [Getting Rave into the App Store](#getting-rave-into-the-app-store)).
Until then, install it from a community app store:

1. In umbrelOS, open the **App Store**, the **⋯** menu at the top right → *Community App Stores*.
2. Paste the store's address, `https://github.com/henrikekblad/rave-umbrel`, and press *Add*,
   then *Open* next to it.
3. Open **Rave** and press *Install*. The first start pulls three images (about 900 MB) and
   takes a minute or two.

There is nothing to fill in first. On its first start the app makes the administrator
`admin`, with the password umbrelOS shows for the app (see [First steps](#first-steps)).

To make such a store yourself, `deploy/umbrel/community-store.sh OUT_DIR [STORE_ID]` writes one
(an `umbrel-app-store.yml` and the app as `STORE_ID-rave`, with its icon and screenshots by
URL) from `deploy/umbrel/rave`. Push `OUT_DIR` as the root of a git repository umbrelOS can
clone over https, such as one on GitHub, and add its address as above.

## First steps

1. Open Rave from the home screen. umbrelOS asks for your Umbrel login first if you are not
   signed in, then shows the app's **default credentials**: the username `admin` and a
   password. They are also under right-click Rave → *Settings* → *Default credentials*, and on
   Rave's page in the App Store.
2. Sign in to Rave with them, then choose a password of your own: Settings → My account →
   Security. umbrelOS keeps showing the first password, which no longer works then: **the
   password umbrelOS shows is only the initial one.**

   The app makes `admin` only when Rave starts with no users at all, as on a new install. It
   never changes an existing user, so a restart or an update leaves your password alone, and an
   install from an earlier version of the app keeps the administrator made on its first-run
   page. The password is the one umbrelOS derives for the app (`APP_PASSWORD`, 64 hex
   characters, the same after a reinstall on the same Umbrel); the start script hands it to the
   user list and leaves it out of Rave's settings. If the app cannot make the
   user, Rave shows its [first-run page](configuration.md#first-run-setup) instead, with a setup
   code in the app's log (right-click Rave → *Settings* → *Advanced* → *View logs*).
3. Add your mail accounts: Settings → My account → Accounts → *Add account*. A Gmail
   [app password](https://myaccount.google.com/apppasswords) works once the
   Google account has [2-Step Verification](https://myaccount.google.com/signinoptions/twosv) on (the
   normal Google password does not work); see
   [other accounts](other-accounts.md) for *Sign in with Google* and *Sign in with Microsoft*.
4. More people: Settings → Administration → Users. Before that page opens, an administrator
   needs two-step verification (an authenticator app, under Settings → My account → Security).
   To make it only a recommendation, set `RAVE_ADMIN_REQUIRE_2FA` to `false` in the app's
   settings (below). Each person also needs to get past the Umbrel login: give them an Umbrel
   user and share Rave with them (right-click Rave → *Share with users…*), or turn the Umbrel
   login off for Rave (below).

## The Umbrel login in front

umbrelOS puts its own login in front of every app unless the app turns it off, and Rave keeps
it on. Rave's own sign-in comes after it. The reasons:

- Only people with an Umbrel login reach Rave's sign-in, and they can see the first
  password anyway (umbrelOS shows it to them).
- umbrelOS does not tell Rave who the client is: its gateway reaches Rave from `10.21.0.1` and
  replaces `X-Forwarded-For` with `127.0.0.1`. Every client looks the same to Rave, so its
  sign-in limits and the two-step lockout count everybody together: someone who keeps trying
  wrong passwords slows down everyone's sign-in. With the Umbrel login in front, only Umbrel
  users get that far.

Only the web app manifest and its icons are open without the Umbrel login, because the browser
fetches them without cookies and installing Rave as an app needs them.

The cost: the Umbrel login lasts a week. When it runs out, an open Rave tab stops reaching the
server until you reload the page and sign in to Umbrel again. And clients that cannot show the
Umbrel login cannot reach Rave: the [Android app](android.md) and [AI agents](mcp.md)
(`/api/mcp`). For those, turn the login off: right-click Rave → *Settings* → *Require Umbrel
login*. Rave's own sign-in, with two-step verification, then guards it alone, as it does on any
other install; the sign-in limits still count all clients together.

Push notifications do not need the login off: the push service delivers to the browser, never
to Rave.

## Settings

Right-click Rave → *Settings* → *Advanced* → *Environment variables* lists the settings the app
suggests; *Apply and restart* restarts Rave with them:

| Setting | What |
|---|---|
| `RAVE_ADMIN_REQUIRE_2FA` | `true` (the default): administrators need an authenticator app before they can manage users. `false`: only recommended |
| `FILES_ENABLED` | `true` (the default since 0.19): [Files](#files) is shown. `false` hides it |
| `RAVE_ADMINS` | Administrator logins, comma-separated. Empty (the default): `admin`, the user the app made on its first start (on an install from before that, the login made on the first-run page). Set, it alone decides: include `admin` to keep it an administrator |
| `WEBAUTHN_RP_ID`, `WEBAUTHN_RP_ORIGIN` | Passkeys: see [HTTPS and use from outside](#https-and-use-from-outside) |

Under *Custom variables* you can set any other [setting](configuration.md) for the `web`
service (Rave), for example `GOOGLE_CLIENT_ID` and its companions for Google calendars.

## Where the data is

umbrelOS keeps the app's data in `~/umbrel/app-data/rave/data` (`STORE_ID-rave` from a community
store), or where you moved it under the app's settings:

| Folder | What |
|---|---|
| `data/rave` | Rave's settings, caches, search indexes, and the keys that decrypt connected accounts |
| `data/mail` | The mailboxes (Maildir, owned by UID 1000) |
| `data/auth` | The user list and the doveadm API key |

umbrelOS backups include them (except the image cache). Keep a backup as private as the mail: it
holds the keys to the connected accounts. **Uninstalling deletes them**: export what you want to
keep first (an administrator: Settings → Administration → Users → *Export*, a Maildir per user).

## Files

Files, your own files and folders next to the mail with versions, a trash and every mail
attachment in one place ([Files](files.md)), is on since 0.19. To hide it, set `FILES_ENABLED` to `false` in the app's environment variables ([Settings](#settings)).
Each user's files are kept under `data/rave/<user>/files/`, so they are in the backup of that
folder and nowhere else. Each user may store 5 GB (`FILES_QUOTA_MB`, or a quota per user under
Administration → Users), and one upload may be up to `FILES_MAX_UPLOAD_MB` (2 GB); a reverse
proxy in front must accept bodies that large ([reverse proxy](reverse-proxy.md)). The document
editors are not available here: they need a host name of their own, which only the
[Docker stack](../deploy/stack/README.md#document-editors-beta) sets up.

## HTTPS and use from outside

umbrelOS serves Rave's port over https too (`https://umbrel.local:3311`), with a certificate of
its own that the browser warns about once. The app runs with `COOKIE_SECURE=auto`: over http the
sign-in cookie is a plain one, so the browser keeps it, and over https it is `Secure`
([details](configuration.md#cookies-over-http-and-https)). umbrelOS sends the right
`X-Forwarded-Proto`, so nothing needs to be set.

Installing Rave as an app needs https with a certificate the browser trusts, and passkeys need
one as well as a fixed address. For use from outside, reach your Umbrel through a VPN (the
Tailscale app, for example) or an HTTPS reverse proxy with a real certificate. For passkeys, set
`WEBAUTHN_RP_ID=mail.example.com` and `WEBAUTHN_RP_ORIGIN=https://mail.example.com` in the app's
settings; with an https `WEBAUTHN_RP_ORIGIN` every cookie is `Secure`, so sign in through that
address from then on, not over http.

`TRUSTED_PROXIES` stays empty on umbrelOS: the gateway never passes on the client's address, so
trusting it would gain nothing. A reverse proxy in front of umbrelOS does not change that.

## Updating

umbrelOS shows an update when the store lists a newer version; *Update* pulls the new images and
restarts the app. Database migrations run at start; the mail, users and settings stay. Read the
[changelog](../CHANGELOG.md) first.

## A shell when you need one

Everything day to day is in the web: users, passwords, accounts and filters. For the rest,
right-click Rave → *Settings* → *Advanced* → *Open terminal*, choose the `web` container, and
use the commands of the [stack guide](../deploy/stack/README.md) with `docker exec` left out. For
example, a new password for a user when no administrator can sign in:

```bash
printf '{"op":"set_password","username":"anna","password":"new password here"}' |
  /app/rav-email-server user-directory passwd-file /etc/dovecot/auth/passwd
```

## What is different from the stack and the CasaOS app

- The Umbrel login in front, no published port: umbrelOS's gateway forwards port 3311 to Rave.
- Dovecot is only on the app's own network (`internal`, with no way out), and the converter on
  one of its own with Rave (`office-cli`, no way out either); Rave is on umbrelOS's shared
  network too. Other apps reach neither Dovecot nor the converter.
- Containers are named by umbrelOS (`rave_web_1`, `rave_dovecot_1`, `rave_convert_1`).
- No Gotenberg: `xls` and `odp` files are not previewed.
- No Caddy, document editors, IMAPS for native mail apps, or `MAIL_PROXY_*`. For those, run the
  [Docker stack](../deploy/stack/README.md) instead.
- **Chat: your own Matrix account only.** With `MATRIX_EXTERNAL` set to `on` (the app's
  default; `off` under *Custom variables* turns it off), users can connect their own Matrix account
  (matrix.org or another homeserver) under Settings → Chat. The bridges (WhatsApp, Signal, ...)
  need the Docker stack, the LXC install or the all-in-one image ([docs/chat.md](chat.md)).

## Getting Rave into the App Store

The official Umbrel App Store ([getumbrel/umbrel-apps](https://github.com/getumbrel/umbrel-apps))
takes new apps only when they are established: around for a while, and relied on by people
beyond their authors. For now Umbrel packages most new apps itself after an
[app request](https://github.com/getumbrel/umbrel-apps/issues/new?template=app-request.yml), and
points new projects to a community app store first. `deploy/umbrel/rave` is laid out for that
repository (no icon, `gallery: []`: Umbrel hosts those), so the same folder can go into a pull
request when the time comes.
