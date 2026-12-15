# Reaching Rave from outside your home

The home-server apps ([CasaOS and ZimaOS](casaos.md), [umbrelOS](umbrel.md), [Unraid](unraid.md),
[TrueNAS SCALE](truenas.md), [Synology DSM](synology.md)) answer over plain http on your LAN, for example
`http://192.168.1.10:3011`. That is enough at home in a browser. To read mail on your phone away
from home, and to get everything Rave offers, Rave needs an https address you can reach from
anywhere. This page compares the ways to get one.

**For most people: [Tailscale](#tailscale-and-tailscale-serve).** It gives Rave an https address
with a real certificate, private to your own devices, with nothing opened on your router.
[NetBird](#netbird) is the open-source alternative that works the same way, but https takes more
setup there.

## What needs https

Browsers allow some features only on a secure origin: https, or `http://localhost` on the machine
itself. A LAN address such as `http://192.168.1.10:3011` is not one.

| Feature | Plain http on the LAN | https |
|---|---|---|
| Reading, searching, writing and sending mail, calendar, contacts, settings | ✓ | ✓ |
| Sign-in and two-step verification with an authenticator app (TOTP) | ✓ (`COOKIE_SECURE=auto`, [cookies](configuration.md#cookies-over-http-and-https)) | ✓ |
| Installing Rave as an app (PWA), *Share to Rave*, opening `mailto:` links | – (needs a service worker) | ✓ |
| Notifications while Rave is closed (Web Push) | – (needs a service worker) | ✓ |
| Unread count on the app icon (Badging API) | – | ✓ |
| Passkeys | – (WebAuthn needs https and a host name, never an IP address) | ✓ with `WEBAUTHN_RP_ID` and `WEBAUTHN_RP_ORIGIN` |
| Copy buttons (the authenticator secret, app and agent tokens, an address) and *Copy image* | – (the Clipboard API needs https) | ✓ |
| The [Android app](android.md) | – (it accepts only `https://` addresses) | ✓ |
| *Sign in with Google* / *Sign in with Microsoft*, Google calendars | – (see below) | ✓ |

**Google and Microsoft sign-ins** (connected accounts, Google calendars, tasks and contacts, Outlook
calendars) need a redirect URI registered with the provider: `GOOGLE_REDIRECT_URI` and
`MICROSOFT_REDIRECT_URI` ([other accounts](other-accounts.md#sign-in-with-google--microsoft-oauth-20),
[Google calendars](calendar.md#google-calendars)). Both providers require `https://` for it; plain `http://`
is allowed only for `localhost`. Google also refuses raw IP addresses, so the redirect URI must be
an https host name. It does not have to be reachable from the internet: the provider only sends
your browser back to it, and Rave alone talks to Google and Microsoft. It must be the address you
open Rave on, because the sign-in is tied to a cookie of that address. App passwords (Gmail,
iCloud, Yahoo) need none of this and work over http.

## The options

| | Tailscale + `tailscale serve` | NetBird | WireGuard or the router's VPN | Cloudflare Tunnel or an open port |
|---|---|---|---|---|
| Who can reach Rave | your own devices | your own devices (its reverse proxy: the internet) | your own devices | anyone on the internet |
| https with a real certificate | ✓ built in (`*.ts.net`) | only through its reverse proxy (public), or your own domain and proxy | only with a domain, a reverse proxy and a DNS-01 certificate | ✓ |
| A domain of your own | not needed | needed for private https | needed for https | needed |
| Router changes | none | none | the router's VPN, or a port for WireGuard | none (tunnel) or 443 forwarded |
| Phone needs | the Tailscale app, switched on | the NetBird app, switched on | the VPN app, switched on | nothing |

## Tailscale and `tailscale serve`

[Tailscale](https://tailscale.com) is a VPN that connects your devices to each other (a
*tailnet*). `tailscale serve` puts an https address with a Let's Encrypt certificate,
`https://rave.tailnet-name.ts.net`, in front of a local port. Only devices signed in to your
tailnet can open it.

1. Install Tailscale on the machine that runs Rave and sign in. On a NAS, the platform's
   Tailscale app works as well (umbrelOS, CasaOS and ZimaOS have one in their app stores, Unraid
   has a plugin, TrueNAS an app, Synology a package); run the commands below in its terminal or console.
2. In the Tailscale admin console, under DNS, turn on MagicDNS and *HTTPS Certificates*. The
   machine's name becomes public in the certificate transparency logs, so give it a plain name
   such as `rave`.
3. Point `tailscale serve` at Rave's port. With Tailscale on the same host:

   ```bash
   tailscale serve --bg 3011
   ```

   (`3011` for CasaOS, Unraid, TrueNAS and Synology, `3311` for umbrelOS, `3001` for the
   [stack](../deploy/stack/README.md) and the Proxmox/LXC install). If Tailscale cannot reach
   Rave on `localhost` (it runs in a container of its own without host networking), give the full
   address instead: `tailscale serve --bg http://192.168.1.10:3011`. `tailscale serve status`
   shows the https address.
4. Set in Rave (the app's settings, or `.env`):

   ```
   WEBAUTHN_RP_ID=rave.tailnet-name.ts.net
   WEBAUTHN_RP_ORIGIN=https://rave.tailnet-name.ts.net
   ```

   With the stack, `RAVE_DOMAIN=rave.tailnet-name.ts.net` sets both.
5. Install Tailscale on your phone and laptop, sign in to the same tailnet, and open
   `https://rave.tailnet-name.ts.net`.

What else to know:

- **Cookies.** `COOKIE_SECURE=auto` (the default) handles it: `tailscale serve` sends
  `X-Forwarded-Proto: https`, and with an https `WEBAUTHN_RP_ORIGIN` every cookie is `Secure`
  anyway. That also means a browser no longer keeps a sign-in over plain http: use the ts.net
  address at home too (with Tailscale on, devices on the same LAN connect directly).
- **`TRUSTED_PROXIES`.** `tailscale serve` sets `X-Forwarded-For` to the tailnet address of the
  device (`100.x.y.z`), replacing whatever the client sent. To have the sign-in limits count each
  device on its own, set `TRUSTED_PROXIES` to the address Rave sees `tailscale serve` connect
  from, and nothing wider: `127.0.0.1/32` when Rave runs on the host itself (the Proxmox/LXC
  install), or the gateway of Rave's Docker network when Rave is in a container (for example
  `172.17.0.1/32`; `docker network inspect` shows it). Left empty, all tailnet devices count as
  one client, which is fine on a tailnet of your own. Do not list a range that LAN clients
  connect from ([why](reverse-proxy.md#the-clients-address)). On umbrelOS it stays empty: the
  Umbrel gateway in front of Rave does not pass the address on ([umbrelOS](umbrel.md)).
- **Funnel.** `tailscale funnel` would put the same address on the public internet. Then treat it
  as in [Cloudflare Tunnel or an open port](#cloudflare-tunnel-or-an-open-port).
- **One VPN at a time.** Android runs one VPN app at a time. If the phone already uses another
  VPN, that one is in the way.

## NetBird

[NetBird](https://netbird.io) works like Tailscale: an open-source mesh VPN between your devices,
with a free cloud plan, or run entirely on a server of your own. Your phone reaches Rave over it at
the host's NetBird address or name (for example `http://rave.netbird.cloud:3011`), with nothing
opened on the router.

What it does not have is a private https name like Tailscale's `*.ts.net`, so out of the box Rave
works over NetBird as on the LAN, over http, with what that leaves out (no app install, no
notifications, no passkeys, no Android app; see the table above). Two ways to https:

- **A domain of your own and a reverse proxy**, private to the VPN: see
  [WireGuard or the router's VPN](#wireguard-or-the-routers-vpn) below, with the record pointing at
  the host's NetBird address.
- **NetBird's reverse proxy** (in beta in late 2026; `netbird expose 3011`, or *Expose service* in
  the dashboard) gives Rave an https address with a certificate, a free `*.proxy.netbird.io` name
  on NetBird Cloud or your own domain. That address is **on the public internet**, so treat it as
  in [Cloudflare Tunnel or an open port](#cloudflare-tunnel-or-an-open-port). The NetBird login it
  can put in front is a login page in front of Rave, with the same catch noted there.

## WireGuard or the router's VPN

Plain WireGuard, or the VPN server many routers have, gives the phone access to your network. It
brings no certificate, so out of the box Rave works over it exactly as on the LAN:
`http://192.168.1.10:3011` (or the VPN address of the host), with what that leaves out (see the
table above).

For https over the VPN you need a domain of your own and a reverse proxy:

1. A DNS record `rave.example.com` pointing at the host's LAN or VPN address. It is a private
   address, so the name is useless to anyone else. Some routers drop DNS answers with private
   addresses (*DNS rebinding protection*); allow the name there or use the VPN's own DNS.
2. A reverse proxy (Caddy, Nginx Proxy Manager, Traefik, SWAG) with a Let's Encrypt certificate
   from the **DNS-01** challenge, which works without opening any port: the proxy proves the
   domain through your DNS provider's API. See [reverse proxy](reverse-proxy.md) for what the
   proxy must pass on.
3. In Rave: `WEBAUTHN_RP_ID=rave.example.com`, `WEBAUTHN_RP_ORIGIN=https://rave.example.com`, and
   `TRUSTED_PROXIES` set to the proxy's own address.

## Cloudflare Tunnel or an open port

A Cloudflare Tunnel (`cloudflared` connects out to Cloudflare, which serves
`https://rave.example.com`), or port 443 forwarded on the router to a reverse proxy, makes Rave
reachable from the whole internet. The phone needs nothing, but anyone can try to sign in, and
with a tunnel Cloudflare sees every page and message unencrypted on its way through.

Settings:

- `WEBAUTHN_RP_ID=rave.example.com`, `WEBAUTHN_RP_ORIGIN=https://rave.example.com`.
- **The client's address.** With a tunnel, Rave sees every request come from `cloudflared`: set
  `TRUSTED_PROXIES` to the one address Rave sees `cloudflared` connect from (its container's
  address on a shared Docker network, for example) and `CLIENT_IP_HEADER=CF-Connecting-IP`,
  which Cloudflare always sets to the visitor's address. With an open port and your own proxy,
  follow [reverse proxy](reverse-proxy.md#the-clients-address). Without this, the sign-in limits
  count the whole internet as one client. The stack's default `TRUSTED_PROXIES` trusts every private
  range: narrow it.
- `ENVIRONMENT=production` (the default in the stack and the home-server apps).

Before opening it:

- **Make the first administrator first.** The [first-run setup](configuration.md#first-run-setup)
  page is open only while no user exists, and it asks for a setup code from Rave's log, but there
  is no reason to put it on the internet: create the first user on the LAN, then open the tunnel
  or the port.
- **Two-step verification for every user** (Settings → My account → Security: an authenticator
  app or a passkey). Rave cannot require it for ordinary users; each must turn it on.
  Administrators must have it while `RAVE_ADMIN_REQUIRE_2FA=true` (the default): keep it so.
- **Sign-in limits.** Five wrong answers from one address lock that address out of the account
  for 15 minutes, and sign-in is rate-limited per address
  ([details](privacy-security.md#two-step-verification-and-passkeys)); this works only when Rave sees the client's real address (above).
- Leave `ALLOW_CUSTOM_MAIL_SERVERS` off (the default), so the sign-in form only takes logins of
  your own mail server.
- A login page in front (Cloudflare Access, Authelia) adds protection, but the Android app and
  the [badge](badge-api.md) and [MCP](mcp.md) clients do not get past it without extra setup.

## Notifications over a VPN

Rave sends notifications **outbound**: Web Push goes from your server to the browser maker's push
service (Google for Chrome, Mozilla for Firefox, Apple for Safari), which delivers it to the
phone; the [Android app](android.md) gets them through a push relay and Firebase. Neither needs
a way in to your server, so notifications arrive while the phone's VPN or Tailscale is off. The
notification shows the sender and subject from the push itself; tapping it opens Rave, and that
needs the VPN. Rave keeps watching for new mail while no window is open
(`BACKGROUND_WATCH`, on by default).

Push still needs https once, to install the app and turn notifications on.

## The Android app and other mail apps

- **The Android app** asks for Rave's address on its first start and accepts only `https://`: the
  ts.net address, or `https://rave.example.com`. It trusts certificates from a private CA
  installed on the phone. It does not run under a path, only at the root of a host.
- **IMAP apps** (Thunderbird, Apple Mail, a phone's mail app) need IMAPS on port 993, and only if
  you published it ([stack](../deploy/stack/README.md#native-mail-apps-imaps),
  [Unraid](unraid.md#other-mail-apps-imaps), [TrueNAS](truenas.md#other-mail-apps-imaps),
  [Synology](synology.md#other-mail-apps-imaps), [the image](../deploy/aio/README.md)). Over Tailscale or a VPN, use the host's address
  (`100.x.y.z`, or its name) with port 993; `tailscale serve` handles only the web address.
  Expect a certificate warning with the self-signed certificate Rave makes, unless you put your
  own in place. Sending goes through each account's own SMTP server, as in Rave.

## Choose the address before you install

Some things are tied to the exact address (scheme, host and port) they were set up on:

| What | Tied to | When the address changes |
|---|---|---|
| Passkeys | `WEBAUTHN_RP_ID` | every passkey stops working; users with passkey-only sign-in cannot sign in until an administrator uses *Reset two-step* |
| The installed app (PWA) | its origin | install it again from the new address, remove the old one |
| Push subscriptions | the browser's origin | turn notifications on again; remove the old entries under Settings → My account → Security → Push devices |
| The Android app | the address typed at first start | *Change server* in the app |
| Google and Microsoft sign-ins | `GOOGLE_REDIRECT_URI`, `MICROSOFT_REDIRECT_URI` | register the new redirect URI with the provider and change the settings |
| Sign-in | cookies per address | sign in again |
| Document editors (optional) | `OFFICE_EDITOR_URL`, and rave-office's `RAVE_ORIGIN` (Rave's address) | change both; the editors' own address must stay a different one from Rave's ([the editors' address](../deploy/office/README.md#the-editors-address)) |

So decide on the final https address first, then install the app, turn on notifications and
register passkeys. Moving from the LAN address to the ts.net name later costs nothing more than
that list, but moving between two https names breaks the passkeys made on the first.
