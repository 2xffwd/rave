# Rave with Podman on a Virtualmin server

Rave runs as one Podman container on the Virtualmin machine, signs in to Virtualmin's Dovecot
and sends through its Postfix. Apache, which Virtualmin manages, proxies a subdomain to it.
Rave doesn't need its own mail accounts: people sign in with the address and password of their
Virtualmin mailbox, from any of the server's domains.

Tested with Virtualmin GPL 8.3 on Debian 13 (Postfix 3.10, Dovecot 2.4, Apache 2.4), Podman 5.4
and Rave 0.8.1, with two virtual servers. Tested: sign-in for both domains, incoming mail shown
within a second, search, sending, Rave's filters, and starting at boot, rootful and rootless.

## Check Virtualmin first

1. **Logins are full addresses.** Rave's sign-in form takes an email address. Virtualmin's
   default for new installs is `anna@example.test` (System Settings → Virtualmin Configuration →
   *Format for usernames that include domain*). A server that still uses `anna.example` or
   `anna-example` cannot sign in through Rave's form yet.
2. **Postfix has a certificate.** `postconf smtpd_tls_cert_file` must not be empty. If it is,
   Postfix offers STARTTLS but every handshake fails (the mail log says *No server certs
   available*), and sending fails. Fix: open a virtual server's *SSL Certificate* page, go to
   *Used by services*, and tick Postfix as the default. On the command line:

   ```bash
   virtualmin install-service-cert --domain example.test --service postfix --add-global
   ```

3. **SMTP AUTH works.** Check that submission accepts a mailbox login:

   ```bash
   swaks --server 127.0.0.1:587 --tls --tls-sni mail.example.test \
     --au anna@example.test --ap 'password' --from anna@example.test --to anna@example.test
   ```

   If it answers `535 Authentication failed` and `EHLO` lists `SCRAM-SHA-…` mechanisms, Postfix
   isn't reading `/etc/postfix/sasl/smtpd.conf` (seen on a Debian 13 install). Fix:
   `postconf -e cyrus_sasl_config_path=/etc/postfix/sasl && postfix reload`.

## Settings

`/etc/rave/rave.env`:

```bash
# The name Rave checks the certificate against; the connection goes to 127.0.0.1.
IMAP_HOST=mail.example.test
IMAP_PORT=993
SMTP_HOST=mail.example.test
SMTP_PORT=587
IMAP_CONNECT_HOST=127.0.0.1
SMTP_CONNECT_HOST=127.0.0.1
TLS_ENABLED=true
TLS_CA_CERT_PATH=/etc/rave/mail-ca.pem

HOST=127.0.0.1                # only Apache reaches Rave
ENVIRONMENT=production        # behind HTTPS
TRUSTED_PROXIES=127.0.0.1/32  # Apache on the same host
ALLOW_CUSTOM_MAIL_SERVERS=false
LOGIN_CASE=lower
LOGIN_REQUIRE_ADDRESS=true
```

- **One host name for all domains.** Users of `other.test` sign in through `mail.example.test`
  too: it is the same Dovecot and Postfix.
- **Certificate.** Dovecot and Postfix pick a virtual server's certificate by the name Rave asks
  for (SNI). For `mail.example.test` that is `example.test`'s certificate, which covers
  `*.example.test`. If it is Let's Encrypt, leave out `TLS_CA_CERT_PATH`. If it is Virtualmin's
  self-signed one, give Rave a copy (renew the copy when Virtualmin renews the certificate):

  ```bash
  mkdir -p /etc/rave
  cp "$(virtualmin list-domains --domain example.test --multiline | sed -n 's/^ *SSL cert file: //p')" \
     /etc/rave/mail-ca.pem
  ```

  Without it, sign-in fails with *Could not establish a secure connection* (`SERVER_TLS_FAILED`).
  Rave never turns certificate checks off.
- **Without certificates:** with host networking the mail connections never leave the machine.
  So `TLS_ENABLED=false`, `IMAP_PORT=143` and `SMTP_PORT=587` work too: Virtualmin's Dovecot
  and Postfix allow a plain login. `TLS_ENABLED` applies to IMAP and SMTP together.
- **Filters.** Virtualmin delivers mail with procmail and has no ManageSieve, so leave
  `SIEVE_HOST` unset. Filters made in Rave are kept and run by Rave, also when no window is open
  (`BACKGROUND_WATCH`, on by default). Spam filtering set up in Virtualmin keeps working as before.

## Host networking

Run Rave with `--network host`. Virtualmin's firewall (the nftables table
`webmin_profile_hosting`) drops all forwarded traffic. A container on Podman's default network
can still reach the mail ports on the host, but not the internet, so push notifications, the
image proxy and other accounts fail. Host networking avoids this without changing the firewall.
Since `HOST=127.0.0.1`, port 3001 isn't reachable from outside.

## Running it

Try it once:

```bash
podman run -d --name rave --init --network host \
  -v rave-data:/data -v /etc/rave/mail-ca.pem:/etc/rave/mail-ca.pem:ro \
  --env-file /etc/rave/rave.env ghcr.io/henrikekblad/rave:0.18
curl http://127.0.0.1:3001/api/health
```

From 0.8.2 Rave stops cleanly on `SIGTERM` by itself; `--init` is only needed with older images
(they ignored the signal, so every stop waited 10 seconds and was then killed). It does no harm.

To start it at boot, remove the test container (`podman rm -f rave`) and create
`/etc/containers/systemd/rave.container`:

```ini
[Unit]
Description=Rave webmail
After=network-online.target dovecot.service postfix.service
Wants=network-online.target

[Container]
Image=ghcr.io/henrikekblad/rave:0.18
ContainerName=rave
Network=host
RunInit=true
Volume=rave-data:/data
Volume=/etc/rave/mail-ca.pem:/etc/rave/mail-ca.pem:ro
EnvironmentFile=/etc/rave/rave.env
HealthCmd=/app/rav-email-server healthcheck
HealthInterval=30s
HealthTimeout=3s
HealthStartPeriod=5s
HealthRetries=3
AutoUpdate=registry

[Service]
Restart=always
TimeoutStartSec=300

[Install]
WantedBy=multi-user.target
```

```bash
systemctl daemon-reload
systemctl start rave
```

Quadlet generates `rave.service` from the file, so there is no `systemctl enable`: the
`[Install]` section starts it at boot. The published image is in OCI format, which carries no
health check, so Podman needs `HealthCmd`. The `healthcheck` command is in images from 0.8.2 on;
for older ones use `HealthCmd=curl -fsS http://127.0.0.1:3001/api/health`.

### Rootless

Use a user of its own, which keeps running without a login:

```bash
useradd -m rave-svc
loginctl enable-linger rave-svc
```

Put `rave.env` and `mail-ca.pem` in its home directory. Then use the same file as
`~rave-svc/.config/containers/systemd/rave.container`, with three changes: drop
`dovecot.service postfix.service` from `After=`, use `%h/rave.env` and `%h/mail-ca.pem`, and set
`WantedBy=default.target`. As that user, run `systemctl --user daemon-reload` and
`systemctl --user start rave`. Keep `Network=host` here as well: the firewall reason above
applies, and pasta (rootless networking) needs `/dev/net/tun`, which unprivileged LXC containers
usually lack. In an LXC container, also give the user subordinate IDs inside the container's own
range, e.g. `rave-svc:20000:40000` in `/etc/subuid` and `/etc/subgid`; the default
`100000:65536` fails with *newuidmap: write to uid_map failed*.

## The web address in Virtualmin

1. Create a sub-server such as `rave.example.test`, with a website and SSL (Let's Encrypt, or a
   certificate of your own). Don't use `webmail.example.test` or `admin.example.test`:
   Virtualmin keeps those names as redirects to Usermin and Webmin.
2. On the sub-server, open *Web Configuration → Proxy Paths*. Proxy `/` to
   `http://127.0.0.1:3001/` and tick **Proxy WebSockets**. On the command line:

   ```bash
   virtualmin create-proxy --domain rave.example.test --path / --url http://127.0.0.1:3001/ --websockets
   ```

Without *Proxy WebSockets*, `/api/ws` gets `400` and new mail doesn't appear until the page is
reloaded. Virtualmin's proxy also sets `X-Forwarded-For` and `X-Forwarded-Proto`, which Rave
uses. Rave needs a host name of its own: serving it under a path (`/webmail`) needs a separate
image build ([reverse proxy](reverse-proxy.md#under-a-path-webmail)).

Check it: `https://rave.example.test/api/health` answers `{"status":"ok",…}`. After signing in,
the browser's developer tools show `/api/ws` with status `101`.

## Backups

Everything Rave keeps (settings, contacts, filters, two-step keys, the search index) is in the
`rave-data` volume. The mail itself stays in Virtualmin's mailboxes, so Virtualmin's own backups
cover it, but they do not cover the volume. Stop Rave for a consistent copy:

```bash
systemctl stop rave
podman volume export rave-data -o /root/rave-data-$(date +%F).tar
systemctl start rave
```

Restore: `podman volume create rave-data && podman volume import rave-data <file>.tar`. Keep
`/etc/rave` with it. The backup holds the keys that decrypt connected accounts, so keep it as
private as the mail.

## Updating

By hand: `podman pull ghcr.io/henrikekblad/rave:0.18 && systemctl restart rave`. Database
migrations run at start.

Automatically: `AutoUpdate=registry` in the Quadlet file lets Podman's timer pull a newer image
for the same tag and restart Rave (`--user` for rootless):

```bash
systemctl enable --now podman-auto-update.timer
podman auto-update --dry-run   # what it would update
```

Pick the tag with that in mind: `0.10` follows patch releases of 0.10, and `latest` follows every
build of the main branch. A new minor version (0.11) may change settings, so switch to it by hand
after reading the [changelog](../CHANGELOG.md).
