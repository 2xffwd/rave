# Getting started and running Rave

You need a machine that runs Docker with the compose plugin (a NAS, a VPS, a home server), about
1 GB of free memory, and for use from other devices a host name with HTTPS.

## The stack

**The stack** ([deploy/stack](../deploy/stack/README.md)): Rave, a preconfigured Dovecot that stores
the mail, in one Compose file; Rave reads attachment text and scans itself, and optional
services add Office previews, the document editors, chat and HTTPS (Caddy).

```bash
git clone https://github.com/henrikekblad/rave.git
cd rave/deploy/stack
cp .env.example .env
$EDITOR .env                          # at least RAVE_DOMAIN=mail.example.com
docker compose up -d
./rave-stack adduser you@example.com  # asks for a password (10+ characters)
```

Open `http://127.0.0.1:3001` on that machine and sign in. Without the `adduser` line, Rave shows
*Create the first administrator* instead, which asks for the setup code Rave printed at start
(`docker compose logs rave | grep -A4 'first-run setup'`); see
[first-run setup](configuration.md#first-run-setup). For other devices, put it behind HTTPS:
your own reverse proxy ([examples](reverse-proxy.md)), or the bundled Caddy with
`docker compose --profile caddy up -d` (ports 80 and 443 open, DNS pointing at the host).

**Without Docker:** on Proxmox VE, one command makes a Debian 13 container with the same
pieces ([Proxmox LXC](proxmox.md)); on any Debian 13 machine, `deploy/lxc/install.sh` installs
them from Debian packages and the release tarball.

**On CasaOS or ZimaOS:** the same three pieces as one app, installed from the dashboard with no
shell: [CasaOS and ZimaOS](casaos.md).

**On umbrelOS:** the same again, from a community app store, behind the Umbrel login:
[umbrelOS](umbrel.md).

**On Unraid, TrueNAS SCALE or Synology DSM:** Rave, Dovecot and the chat in one container with
one data folder, every setting in the platform's form or an env file
([.env.example](../deploy/aio/.env.example)), with Office previews built in; the `full` image adds every chat bridge: [Unraid](unraid.md), [TrueNAS SCALE](truenas.md) (in the apps catalog),
[Synology DSM](synology.md) ([the image](../deploy/aio/README.md)).

**From outside your home:** the home-server apps answer over plain http on the LAN; for your phone
away from home, app install, notifications and passkeys, see
[Reaching Rave from outside your home](remote-access.md) (Tailscale is the easy way).

<p align="center">
  <img src="screenshots/desktop-inbox.webp" alt="Rave after sign-in, with mail in it: folders with the Inbox expanded into its accounts, the message list with quick filters, and an open message" width="100%">
</p>

## Your first account

Settings → My account → Accounts → Add account. A Gmail
[app password](https://myaccount.google.com/apppasswords) works once the
Google account has [2-Step Verification](https://myaccount.google.com/signinoptions/twosv) on (the
normal Google password does not work). *Sign in with
Google* and Outlook.com (*Sign in with Microsoft*) need an OAuth app you register once for your
server ([other accounts](other-accounts.md)). Under *Existing mail*, choose *The last
N days* to bring the inbox's recent mail in, or *The whole account* for every folder (Gmail and
any other IMAP account; you choose the folders on the account's card).

## Rave alone, in front of your IMAP server

```bash
curl -O https://raw.githubusercontent.com/henrikekblad/rave/main/docker-compose.yml
curl -o .env https://raw.githubusercontent.com/henrikekblad/rave/main/.env.example
$EDITOR .env                          # IMAP_HOST, SMTP_HOST
docker compose up -d
```

It answers on `http://127.0.0.1:3001`. Its cookies are `Secure` when the browser comes over HTTPS
and plain over HTTP (`COOKIE_SECURE=auto`), so a quick test over plain HTTP works as it is; with an
https `WEBAUTHN_RP_ORIGIN` they are always `Secure`. People sign in with
their own mail login. Rave reads attachment text for search itself
([attachment search](search.md)); [existing mail server](mail-server.md)
lists what your mail server adds (IMAP NOTIFY, ManageSieve, LMTP). On a Virtualmin server, run it with
Podman: [Virtualmin](virtualmin.md).

## Moving in

- **From Gmail:** see [Coming from Gmail](../deploy/stack/README.md#coming-from-gmails-check-mail-from-other-accounts)
  in the stack guide: connected accounts with *Existing mail*, and *The whole account* (or
  imapsync) for the old archives. Keep Gmail's fetching on until Rave has caught up.
- **From Roundcube:** point Rave at the same IMAP server, with `SIEVE_HOST` and
  `SIEVE_SCRIPT=active` so the filters Rave edits are the ones you have.

## Running it

- **Resources:** Rave itself uses about 250 MB with a 125,000-message mailbox; reading
  attachment text and scans needs no extra service.
- **Backups:** `./rave-stack backup <dir>` copies all volumes consistently, or back up `DATA_DIR`
  when Rave runs alone. A backup holds the keys that decrypt connected accounts: keep it as
  private as the mail.
- **Updates:** `./rave-stack update` in the stack (the release's compose and Dovecot files too,
  keeping your changes; [details](../deploy/stack/README.md#upgrading)), `rave-admin update` for
  the Proxmox/LXC install; `docker compose pull && docker compose up -d` for Rave alone. Migrations run at start. Images:
  `latest`, `sha-<commit>` per build, and version tags such as `0.18.0`.
- **Files:** off until you set `FILES_ENABLED=true`; the document editors (beta) also need the
  `rave-office` image at a host name of its own
  ([Document editors](../deploy/stack/README.md#document-editors-beta)).
- **Configuration:** [all settings](configuration.md).
- **Phones and desktops:** [Browser, PWA and Android app](apps.md); from outside your home:
  [remote access](remote-access.md).

More: [changelog](../CHANGELOG.md) · [what Rave adds to Rav](changes.md) ·
[Google calendars](calendar.md#google-calendars) · [roadmap](https://rave.sensnology.se/roadmap)
