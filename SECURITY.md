# Security policy

## Reporting a vulnerability

Please report security problems privately, not in a public issue:

- **Preferred:** [Report a vulnerability](https://github.com/henrikekblad/rave/security/advisories/new)
  on GitHub (private, only the maintainers see it).
- **Or by e-mail:** henrik.ekblad@sensnology.se, with "Rave security" in the subject.

Please include what you found, how to reproduce it, the Rave version (Settings → About Rave) and
how it is deployed (Docker stack, Proxmox LXC, Rave alone in front of another IMAP server).

You'll get an answer within a few days. Rave is maintained by a small team, so a fix may take a
little longer; you'll hear how it is going. Once a fix is released, the advisory is published and
you are credited if you want to be.

## Scope

- Rave itself: the server, the web app, the Docker stack and the Proxmox/LXC installer in this
  repository.
- The Android app (`android/`).
- The push relay at `rave.sensnology.se` that the Android app uses (its code is not public; reports
  about how it behaves are welcome).
- The public demo at `demo.rave.sensnology.se` runs in a restricted demo mode; reports about ways
  around those restrictions are welcome too. Please don't run load tests against it.

Rave reads the text of attachments (PDF, Office, OpenDocument, RTF, ...) for search in its own
process, within limits (size, time, zip entries and inflated size, no XML entities): a file that
gets past those is in scope.

Out of scope: problems in third-party software Rave runs next to (Dovecot, Apache Tika,
Gotenberg, your reverse proxy), unless Rave's configuration or use of it causes them; please report
those upstream.

## Supported versions

Fixes go into the latest release. Upgrading is quick: `docker compose pull && docker compose up -d`
for the stack, `rave-admin update` for the Proxmox/LXC install.
