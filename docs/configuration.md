# Configuration

All configuration is via environment variables. Docker users set them in `.env` next to the
compose file; the [stack](../deploy/stack/README.md) sets most of them for you.

The essentials:

| Variable        | Default    | Description                           |
|------------------|-----------|----------------------------------------|
| `IMAP_HOST`      | none      | IMAP server hostname (**required**)    |
| `SMTP_HOST`      | none      | SMTP server hostname (required unless every address sends through a connected account or its own server) |
| `DATA_DIR`       | `/data`   | Persistent data storage directory      |
| `BASE_PATH`      | none      | Base path prefix for a reverse proxy (e.g. `/webmail`) |
| `PGP_ENABLED`    | `true`    | In-browser PGP sign/encrypt/verify/decrypt |
| `WEBAUTHN_RP_ID` | none      | WebAuthn relying party ID; required for passkey login |

<details>
<summary>Advanced configuration</summary>

| Variable                    | Default       | Description                                                                   |
|------------------------------|---------------|--------------------------------------------------------------------------------|
| `HOST`                       | `0.0.0.0`     | HTTP server bind address                                                       |
| `PORT`                       | `3001`        | HTTP server port                                                               |
| `IMAP_PORT`                  | `993`         | IMAP server port                                                               |
| `IMAP_CONNECT_HOST`          | `IMAP_HOST`   | TCP address for IMAP connections to `IMAP_HOST` (not to custom servers); set to `127.0.0.1` on hosts with hairpin NAT |
| `SMTP_PORT`                  | `587`         | SMTP server port                                                               |
| `SMTP_CONNECT_HOST`          | `SMTP_HOST`   | TCP address for SMTP connections to `SMTP_HOST`, same rationale as `IMAP_CONNECT_HOST` |
| `TLS_ENABLED`                | `true`        | Enable TLS for mail connections                                                |
| `TLS_CA_CERT_PATH`           | none          | PEM certificate to trust in-process, for self-signed mail server certs or a private CA; the file may be a bundle of several certificates (e.g. an intermediate and its root), all of them are trusted, and the log says how many were loaded. Trusted in addition to the system roots (host names still checked) for the main mail server, other accounts (fetch IMAP) and identities sending through another SMTP server, e.g. a local Proton Mail Bridge (see [docs/other-accounts.md](other-accounts.md#proton-mail-bridge)) |
| `ALLOW_CUSTOM_MAIL_SERVERS`  | `false`       | If `true`, users may sign in to a mail server of their own choosing (overriding `IMAP_HOST`/`SMTP_HOST` in the sign-in form). A login on another server than the configured one (`IMAP_HOST`, `IMAP_PORT` and `TLS_ENABLED` together: the same host on another port is another server) gets a data directory bound to that login *and* that server, never the configured server's data for the same address (anyone can run a mail server that accepts any password), and never administration. Cannot be combined with `USER_DIRECTORY_COMMAND` (Rave refuses to start). The default was `true` up to 0.8; see [Custom mail servers](#custom-mail-servers) |
| `CUSTOM_SERVERS_ALLOW_PLAIN_IMAP` | `false`  | With `ALLOW_CUSTOM_MAIL_SERVERS`: also allow plain (unencrypted) IMAP to a custom server. Off, such a sign-in is refused (403): the password would cross the network in the clear. The configured server uses `TLS_ENABLED` as set |
| `SESSION_TIMEOUT_HOURS`      | `24`          | Session expiry in hours                                                        |
| `STATIC_DIR`                 | `./static`    | Frontend static files directory                                                |
| `ENVIRONMENT`                | `development` | `production` refuses cross-origin requests (no permissive CORS): use it for every real install. It no longer decides the cookies' `Secure` flag (it did up to 0.10): `COOKIE_SECURE` does |
| `COOKIE_SECURE`              | `auto`        | The `Secure` flag on every cookie Rave sets (sign-in, session, the OAuth nonce of connected accounts and Google Calendar). `auto`: `Secure` when the browser reached Rave over https, so plain http on a LAN address works without `ENVIRONMENT=development`; see [Cookies over http and https](#cookies-over-http-and-https). `true`: always (a browser then keeps no sign-in over plain http). `false`: never, not even over https; only for something in front of Rave that needs it. Any other value stops Rave at start; the log says at start which mode is in effect |
| `WEBAUTHN_RP_ORIGIN`         | none          | WebAuthn relying party origin (e.g. `https://box.example.com`); must match exactly. Also Rave's public address for OAuth for AI agents (`MCP_OAUTH_ENABLED`), which is off without it |
| `PASSKEY_ANDROID_APPS`       | none          | Android app builds, besides the Play app, that may use passkeys for this server in their WebView: comma-separated `package:SHA256` pairs, the SHA-256 of the build's signing certificate as `keytool -list -v` or the Play Console shows it (colons optional), e.g. `se.sensnology.rave.test:C0:A6:…`. Each is listed in `/.well-known/assetlinks.json` and its `android:apk-key-hash:` origin is accepted in passkey sign-in and enrolment. By default only the Play app (`se.sensnology.rave`, signed with Google's Play app signing key) is trusted. Add only builds whose signing key you trust as much as your passkeys: anyone holding that key can build an app that signs in with them. For the side-by-side test build on a development server, or an app you build and sign yourself. An entry that does not parse stops Rave at start |
| `SIEVE_HOST`                 | none          | ManageSieve server hostname; when set, filters are also pushed as Sieve scripts |
| `SIEVE_PORT`                 | `4190`        | ManageSieve server port                                                        |
| `RSPAMD_URL`                 | none          | Base URL for rspamd's HTTP API; enables spam/ham training when set             |
| `LINK_PROXY_ENABLED`         | `false`       | Rewrite links in rendered emails through an HMAC-signed proxy                  |
| `TRUSTED_PROXIES`            | none          | Comma-separated CIDRs whose forwarded headers are trusted: the client IP for rate limiting and the per-source two-step lockout, and `X-Forwarded-Host`/`X-Forwarded-Proto` for the AI agents endpoint's `Origin` check. List every proxy in front of Rave: `X-Forwarded-For` is read from the right, and the first address that is not in this list is the client ([reverse-proxy.md](reverse-proxy.md#the-clients-address)). Keep it to the proxy's own address or network: every address listed can claim any client address, so trusting all private ranges (the Docker stack's default) lets a LAN client that reaches Rave directly choose its own |
| `CLIENT_IP_HEADER`           | none          | A header the proxy sets to the client's address, read instead of `X-Forwarded-For` (for example `X-Real-IP` or `CF-Connecting-IP`), only from a proxy in `TRUSTED_PROXIES`. Name only a header your proxy always sets, replacing any the client sent: otherwise the client chooses its own address. Unset, `X-Real-IP` is ignored (up to 0.8 it was read first) |
| `PASSWORD_CHANGE_COMMAND`    | none          | Helper program that changes mailbox passwords; enables Settings → Security → Password |
| `PASSWORD_MIN_LENGTH`        | `8`           | Minimum length of a new password                                              |
| `PASSWORD_CHANGE_TIMEOUT_SECS` | `10`        | Seconds the password helper (and the user directory helper) may run before it is killed |
| `USER_DIRECTORY_COMMAND`     | none          | User directory helper (list, add, reset, disable, enable users); enables Settings → Administration → Users for `RAVE_ADMINS`, and the [first-run setup](#first-run-setup) while it lists nobody. Also changes passwords when `PASSWORD_CHANGE_COMMAND` is unset |
| `RAVE_ADMINS`                | none          | Administrators: logins, comma-separated (case does not matter). Only settable here; the web adds no administrator except the first one, once, on the [first-run setup](#first-run-setup) page, and that one only while `RAVE_ADMINS` is empty |
| `RAVE_ADMIN_REQUIRE_2FA`     | `true`        | Administrators need two-step verification (an authenticator app or a passkey) before any admin route answers them (403 `ADMIN_2FA_REQUIRED`, also for re-authentication). Operators who reach Rave only on a private network may set it to `false`: then it is only recommended |
| `LOGIN_CASE`                 | `exact`       | How Rave names the data directory of a login (two-step verification, passkeys, settings, the search index). Sign-in finds a person's directory whatever the case they type, in both modes, so another spelling never reaches the mailbox without its second factor; a new directory is named by the lower-case login. `exact`: a directory made earlier under another spelling (by older versions, which kept `Anna@` and `anna@` apart) stays where it is. `lower`: it is moved to the lower-case name at that person's next sign-in. When two directories could be the login's (or the one of the spelling typed lacks the two-step verification of another), sign-in is refused with `ACCOUNT_NEEDS_ADMIN` and the directories are logged: remove or merge the extra one (`rav-email-server user-dir <login>` shows which one sign-in uses). The login sent to the mail server is the one typed (without spaces around it), or, with `USER_DIRECTORY_COMMAND`, the one the directory lists, in its spelling. Logins are compared in Unicode lower case (`ÖRJAN@` is `örjan@`). See [One data directory per person](#one-data-directory-per-person). Any other value stops Rave at start |
| `LOGIN_REQUIRE_ADDRESS`      | `false`       | Logins must be full addresses (`local@domain`); anything else is refused before the mail server is asked (400 `LOGIN_NOT_ADDRESS`). Set it when the mail server also accepts a bare name for an address (Dovecot's `auth_default_realm`) and there is no user directory: see [One data directory per person](#one-data-directory-per-person). The Docker stack and the LXC install leave it `false` (their users may be bare names, and their Dovecot has no default realm); set it there in `.env` (stack) or under your settings in `/etc/rave/rave.env` (LXC) when every user is a full address |
| `DOVEADM_API_URL`            | none          | Dovecot's doveadm HTTP API (e.g. `http://dovecot:8080/doveadm/v1`), with a key from `DOVEADM_API_KEY_FILE` (read on every use) or `DOVEADM_API_KEY`. Enables Export and Delete under Administration → Users: folders, Sieve scripts and purging go through the API; the export reads the Maildir files read-only at the paths it gives (the API cannot return 8-bit mail intact). See deploy/stack/README.md |
| `DOVEADM_API_KEY_FILE`       | none          | File with the doveadm API key (the stack generates `/etc/dovecot/auth/doveadm-api.key`) |
| `DOVEADM_API_KEY`            | none          | The doveadm API key itself, instead of a file |
| `USER_DELETE_GRACE_DAYS`     | `30`          | Days a user deleted under Administration → Users keeps their mail (and can be restored) before the daily job removes it with their login. `0`: at the next run |
| `RUST_LOG`                   | `info`        | Log level filter                                                               |
| `SIEVE_SCRIPT` | none | Edit this server-side script as the filter rules (a name, or `active`). Needs `SIEVE_HOST`. Without it, rules stay in SQLite as upstream. |
| `IMAGE_PROXY_ENABLED` | `false` | Load remote images through the privacy proxy and drop tracking pixels. Each user chooses in Settings → Reading → Privacy → *Remote images*: through the proxy (the default when it is on), only from contacts and allowed senders, or never by themselves; without the proxy images wait for *Show images* unless the user allows the sender (they would come straight from the sender's server). See [features.md](features.md#privacy-and-security). |
| `AVATARS_ENABLED` | `true` | Sender images from BIMI, Gravatar/Libravatar and website icons, each only when the user turns that source on (Settings → Reading; BIMI is on by default). The server looks them up when new mail arrives (mail from the last `IMAGE_PREFETCH_DAYS`; the sender's own domain may be asked) and, for senders not cached yet, when a row or a contact without a photo of its own is shown (then only the registrable domain, never a subdomain or the domain's own Libravatar server; the Contacts view asks for every address of the contacts it shows, so with Gravatar/Libravatar on, every contact's address hash goes to them), over https on port 443 only, and caches them per user under the image cache (`DATA_DIR/<user>/imgcache/avatars`, pruned with it and kept under 32 MB per user; BIMI logos and site icons once per domain), so the browser contacts no one else; works with or without `IMAGE_PROXY_ENABLED`. At most 6 lookups at a time (2 per user, one per domain) and 2,000 new ones per user and hour (rows, conversations and the Contacts view share them); a row whose lookup cannot start within a few seconds shows the letter and is asked again later. `false`: no lookups, only contacts' photos. Always off with `DEMO_MODE`. See [features.md](privacy-security.md#sender-images). Why a sender got no image is logged at debug level, per source (`bimi`, `gravatar`, `favicon`) with the domain and the reason (DNS failure, no DMARC or BIMI record, DMARC not enforcing, HTTP status, wrong content type, too large, timeout, freemail skipped), never the address (Gravatar lookups show the first 8 characters of its hash): `RUST_LOG=info,rav_email_server::avatars=debug`. |
| `CSP_ENABLED` | `true` | Send a Content-Security-Policy with the app's pages: scripts only from this server plus the inline scripts hashed into `csp-hashes.json` by the frontend build (`bun run build`); without that file no policy is sent. `false` turns it off; pages may then be framed (e.g. in a Home Assistant panel), except an app's OAuth consent page, which always sends `X-Frame-Options: DENY`. With it on, every page sends `X-Frame-Options: DENY` too. |
| `IMAGE_PREFETCH_DAYS` | `14` | Prefetch images of messages newer than this when they are synced, only for mail whose images the user's *Remote images* setting shows by themselves. |
| `SESSION_PERSIST` | `false` | Keep sessions across restarts (encrypted under `DATA_DIR/sessions`). |
| `BACKGROUND_WATCH` | `true` | Watch mail for push and the vacation responder while no Rave window is open. Keeps the IMAP login encrypted under `DATA_DIR`; `false` never stores it. |
| `MCP_ENABLED` | `true` | The MCP endpoint for AI agents (`/api/mcp`, see [docs/mcp.md](mcp.md)). Nothing is reachable until a user creates an agent token with scopes in Settings → AI agents. `false` turns the endpoint, the activity log and agent tokens off server-wide (existing agent tokens are refused, and can still be revoked). Always off with `DEMO_MODE`. Tools that read or change mail on the server use the login kept for `BACKGROUND_WATCH` (only when it is for the configured `IMAP_HOST`). Agent tokens expire after 90 days without use. |
| `MCP_OAUTH_ENABLED` | `false` | Let MCP clients connect with OAuth 2.1 (connectors on claude.ai and in the Claude apps; see [docs/mcp.md](mcp.md#connecting-with-oauth-claudeai-connectors)): they register themselves, and a signed-in user approves each one in Rave and picks its permissions, as for an agent token. Only with `MCP_ENABLED`; never with `DEMO_MODE`; and only with `WEBAUTHN_RP_ORIGIN` set to Rave's public https address (the issuer and the MCP URL tokens are bound to; never taken from request headers): without it OAuth stays off and Rave logs a warning at start. Off by default while it is new (beta): `true` turns it on. Registering grants nothing, every connection needs a signed-in user's approval, sending is never pre-ticked, and connections are limited, audited and revoked like agent tokens. Turned off again, the OAuth endpoints are refused and so are the access tokens they issued; connections stay listed, to revoke. |
| `WEBHOOKS_ENABLED` | `true` | Per-user webhooks (Settings → Webhooks, see [docs/webhooks.md](webhooks.md)): Rave POSTs a signed notice of new inbox mail or chat messages (never their content) or of changed tasks, to addresses users set. `false` turns them off server-wide (nothing is sent; hooks are kept). Always off with `DEMO_MODE`. |
| `WEBHOOK_ALLOWED_PRIVATE_HOSTS` | empty | Private hosts webhooks may reach (Home Assistant or n8n on your network), same format as `CALENDAR_ALLOWED_PRIVATE_HOSTS`, e.g. `homeassistant.internal:8123, 192.168.1.0/24`. Empty: only public hosts, over https. Listed hosts may also use plain http. Link-local and cloud metadata addresses stay refused. |
| `FILES_ENABLED` | `false` (`true` in the [all-in-one image](../deploy/aio/README.md#files)) | Files: each user's own files and folders on the server, with versions, a trash (30 days), the mail tags and *Save to Files* from mail attachments (see [Files](files.md)). Stored under `DATA_DIR/<user>/files/` (content-addressed: the same bytes are kept once per user), or `FILES_DIR/<user>/` with `FILES_DIR`; the user export includes them and deleting a user removes them. Reported as the `files` capability. The web app then has *Files* in its side rail. With Files on, `/dav/files/` serves each user's files over WebDAV to their app passwords (Settings → Security → *Files on your computer*; never in `DEMO_MODE`), reported as the `files_webdav` capability; see [mount on your computer](files.md#mount-on-your-computer-webdav) and [reverse-proxy.md](reverse-proxy.md#webdav-files-on-your-computer). |
| `NOTES_ENABLED` | `true` | Notes: each user's notebook, a tree of Markdown notes where a note can sit in several places, with links and backlinks, tags, revisions, a trash (30 days), day notes, attachments and a Trilium import (see [Notes](notes.md)). Notes live in the user's database; attachments are kept in the Files store (`DATA_DIR/<user>/files/` or `FILES_DIR/<user>/`) and count in the Files quota (`FILES_QUOTA_MB`), but Notes does not need `FILES_ENABLED`. Never in `DEMO_MODE`. Reported as the `notebook` capability; `false` turns it off (the notes stay in the database). |
| `IMMICH_ALLOWED_PRIVATE_HOSTS` | empty | Private hosts that users' [Immich](files.md#immich) servers may be on (most run on the LAN), same format as `CALENDAR_ALLOWED_PRIVATE_HOSTS`, e.g. `immich.internal:2283, 192.168.1.0/24`. Empty: only public Immich servers, over https. Listed hosts may also use plain http. Link-local and cloud metadata addresses stay refused. Only used with `FILES_ENABLED`; Immich is never offered in `DEMO_MODE` (capability `immich`). |
| `FILES_DIR` | unset | Where Files keeps the users' file contents (blobs, thumbnails, unfinished uploads, Takeout archives), one directory per user, `FILES_DIR/<user>/`: e.g. a NAS share, so the growing part is off the disk that holds `DATA_DIR`. The names, folders, versions and tags (the user's database) and the search index stay in `DATA_DIR`. Unset: `DATA_DIR/<user>/files/`, as before. Must be an absolute path outside `DATA_DIR` and `STATIC_DIR`, writable for Rave; made at start when its parent exists, otherwise Rave does not start. Another file system is fine. Set while files are still in `DATA_DIR` (or with the share missing), Files is refused for those users with an error in the log, never shown empty: move them first with `rav-email-server files-move` (Rave stopped). Back it up with `DATA_DIR`. See [where the files are kept](files.md#where-the-files-are-kept). |
| `FILES_QUOTA_MB` | `5120` | What each user's files may take, in MB (5 GB): every version and the trash count, the same bytes once. An administrator can set another quota per user (`PUT /api/admin/users/<login>/files-quota`, `{"quotaMb": n}`, `null` for this default); Administration → Users lists each user's use. `0`: no limit. Lowering it keeps what is stored; new files are refused (507 `FILES_QUOTA_EXCEEDED`) while a user is over it. |
| `FILES_MAX_UPLOAD_MB` | `2048` | The largest single file (MB) an upload or a save may bring (413 `FILES_TOO_LARGE`). Uploads are streamed to disk, so memory use does not grow with it; a reverse proxy in front needs a body limit at least this large (nginx `client_max_body_size`). A user may have 4 uploads going at once (429 `FILES_TOO_MANY_UPLOADS`), and what they are still sending counts against the quota, so parallel uploads cannot fill the disk past it; an upload that sends nothing for 2 minutes is dropped. It is also the largest Google Takeout archive one upload may bring (Files → Import): pick a Takeout file size no larger. |
| `FILES_PUBLIC_LINKS` | `false` | Off by default: an administrator turns public links on. With `FILES_ENABLED` and `true`: users may make public links to their files and folders (*Share…*), opened by anyone with the link at `/s/<token>` without signing in, with an expiry (7 days by default), an optional password and download limit (see [sharing](files.md#sharing)). Turned off again: no new links, and existing ones stop answering (they are kept, so turning it on again brings them back). Never for users on another mail server (`ALLOW_CUSTOM_MAIL_SERVERS`), never in `DEMO_MODE`. Reported as the `files_public_links` capability. The `/s/` page and `/api/public/files/` must reach Rave through the proxy like the rest of the app. |
| `FILES_PUBLIC_LINK_MAX_DAYS` | `0` | The longest expiry a public link may have, in days (at most 365). `0`: no cap, and links without an expiry are allowed. |
| `FILES_SHARING` | `true` | With `FILES_ENABLED`: users may share files and folders read-only with other users of this server, who see them under *Shared with me* (see [sharing](files.md#sharing)). The owner's quota counts; nothing is copied. Never in `DEMO_MODE`. Reported as the `files_sharing` capability. |
| `FILES_WEBDAV_IDLE_DAYS` | `90` | A WebDAV app password (Settings → Security → *Files on your computer*) not used for this many days stops working; Settings shows it as expired with its last use, and the user creates a new one. `0`: app passwords never expire for lack of use (revoking one, or a password change, still ends it). |
| `INTERNAL_STATS` | `true` | A few local usage counters per user (how much mail was sent, received and imported, chat messages per network, tasks done, ...; counts and sizes only), kept in the user's own database, never sent anywhere, included in the user's export and deleted with the user. `false` stops counting server-wide (what was counted stays). See [features.md](features.md#privacy-and-security). |
| `PUSH_SUBJECT` | project URL | Contact sent to push services with each push (a `mailto:` or `https:` URL). |
| `NATIVE_PUSH_RELAY` | none | Push relay for the Android app, e.g. `https://push.rave.example` (placeholder; the public relay's address comes with the app). Rave sends it the same encrypted payloads as Web Push, padded to one size; the relay and Google see only ciphertext and timing. Empty or `off`: no push to the app. Must be `https://` (plain `http://` only to localhost); redirects are not followed. See [docs/android.md](android.md). |
| `GOOGLE_CLIENT_ID` | none | OAuth client for Google calendars, Google Tasks and Google Contacts (all three `GOOGLE_*` must be set). Tasks and Contacts also need the Tasks API and the People API enabled in the client's Cloud project and their scopes on the consent screen, and importing a Google Drive into Files the Drive API and the `drive.readonly` scope; see [docs/google-calendar.md](google-calendar.md). |
| `GOOGLE_CLIENT_SECRET` | none | Its secret. |
| `GOOGLE_REDIRECT_URI` | none | `https://<your host>/api/calendar/google/callback` (see [docs/google-calendar.md](google-calendar.md)). Also used for *Sign in with Google* on connected accounts (one sign-in for mail and calendar). |
| `FETCH_ACCOUNTS_ENABLED` | `true` | Settings → My account → Accounts: fetch mail from other IMAP accounts (see [docs/other-accounts.md](other-accounts.md)). `false` turns it off. |
| `FETCH_ALLOWED_PORTS` | `993,143` | IMAP ports other accounts may use. |
| `FETCH_SMTP_ALLOWED_PORTS` | `465,587,2525` | SMTP ports identities may send through (a connected account's or a custom server), e.g. add `1025` for Proton Mail Bridge. |
| `FETCH_ALLOW_PRIVATE_HOSTS` | `false` | Allow other accounts and identity SMTP servers on private/loopback addresses. |
| `CALENDAR_ALLOWED_PRIVATE_HOSTS` | empty | Private hosts that calendar subscriptions and calendar & contacts accounts (CalDAV and CardDAV) may reach (Radicale, Baïkal or Nextcloud on your network), e.g. `radicale.internal:5232, 192.168.1.0/24`: host names (optionally with a port) and address ranges, separated by commas or spaces. Empty: only public hosts, over https. Listed hosts may also use plain http (by name, or an address in a listed range). Link-local and cloud metadata addresses (169.254.0.0/16, fe80::/10, 168.63.129.16, ...) stay refused even when listed; loopback only through a loopback range such as `127.0.0.1/32` or a listed name. Separate from `FETCH_ALLOW_PRIVATE_HOSTS`; list as little as you can, since every user can then make the server fetch from those hosts. |
| `TRUSTED_AUTHSERV_IDS` | empty | Sender check: the name (authserv-id, normally the host name) your receiving mail server writes in its `Authentication-Results` headers, e.g. `mx.example.com`; several separated by commas or spaces. Its results (DKIM, SPF, DMARC) are shown in the reading pane when its header is a message's newest. List only a server that adds that header to every incoming message, or a sender could write one in its name. Empty: each user can trust a server from a message. Mail fetched from other accounts uses the account's own server instead. See [features](privacy-security.md#sender-check). |
| `MATRIX_EXTERNAL` | off | Chat: `on` lets users connect their own Matrix account on another homeserver (Settings → Chat → Your Matrix account). Off when unset, so a server set up before chat came does not start offering it; add `MATRIX_EXTERNAL=on` and restart Rave to offer it. The templates for new installs (the stack's `.env.example`, the LXC installer, CasaOS, Umbrel, Synology, Unraid, TrueNAS) set it on. Turning it off later keeps accounts already connected until the user disconnects them. See [docs/chat.md](chat.md). |
| `MATRIX_MODE` | empty | Chat: `internal` uses the internal homeserver and bridges of the Docker stack (its `chat` profile sets the rest), the LXC install (`rave-admin chat enable` sets it and the rest) or the all-in-one image (`RAVE_CHAT=on` sets it and the rest; see [its README](../deploy/aio/README.md#chat)); see [docs/chat.md](chat.md#turning-chat-on). Empty: no internal chat accounts. |
| `MATRIX_HOMESERVER_URL`, `MATRIX_SERVER_NAME` | none | With `MATRIX_MODE=internal`: the internal homeserver's address and server name. The stack, `rave-admin chat enable` and the all-in-one image set both. |
| `CHAT_SECRETS_DIR` | `/chat-secrets` | With `MATRIX_MODE=internal`: where the stack's `chat-init` (LXC: `rave-admin chat prepare`, in `/var/lib/rave-chat/secrets`; all-in-one image: `/data/chat/secrets`) leaves the registration token and the bridge list. The stack, `rave-admin chat enable` and the all-in-one image set it. |
| `MATRIX_MAX_CLIENTS` | `20` | Chat accounts that run at once on this server; a user's internal account and own Matrix account count as two. |
| `CHAT_SLOW_MS` | `2000` | Chat: a request opening a room (room list, timeline, members, read marker, search) that takes longer than this many milliseconds is logged at info level with where the time went: waiting on the homeserver (per call: `messages`, `members`, `event`, `profile`, …) or in Rave (visibility checks, the database, rendering), the room ID, the account (`main`, `external`) and its homeserver's host, never message content. A client's first sync after a start that takes longer is logged too (`Chat: slow first sync`). `0` logs every such request. A room's page loaded in the background (shown from Rave's copy first because the homeserver was slow, or loaded after a start for a recently opened room) is logged as `Chat: slow background load`, with the same breakdown. |
| `MATRIX_MEDIA_MAX_MB` | `200` | Largest chat file Rave serves, by the size the sender declares. Each file is held in memory while it is served. |
| `MATRIX_MEDIA_CACHE_MB` | `512` | Per-user cache of opened chat pictures and files on the server. |
| `MATRIX_PUBLIC_URL` | empty | The https address users open Rave at (with the base path), used as the redirect address when a Matrix server's own sign-in page sends the browser back (`<url>/api/chat/connect/oauth/callback`). Empty: `WEBAUTHN_RP_ORIGIN` with the base path, else the browser's own address. Over plain http (other than localhost) that sign-in is not offered; signing in with a code or a password still is. |
| `MATRIX_ALLOWED_PRIVATE_HOSTS` | empty | Private Matrix servers that users may connect their own account to (a homeserver on your network), same format as `CALENDAR_ALLOWED_PRIVATE_HOSTS`. Empty: only public homeservers, over https. Listed hosts may also use plain http. Does not apply to the internal homeserver of `MATRIX_MODE=internal`. |
| `FETCH_ALLOW_PLAIN_IMAP` | `false` | Testing only: allow unencrypted IMAP for other accounts. |
| `FETCH_MAX_MESSAGE_MB` | `50` | Larger messages are not fetched; they stay at the source and are listed as not delivered. |
| `FETCH_MAX_ACCOUNTS` | `10` | Most other accounts per user. |
| `FETCH_MAX_PARALLEL_DOWNLOADS` | `4` | Message bodies fetched at once, server-wide (each may take up to `FETCH_MAX_MESSAGE_MB` of memory). |
| `FETCH_IMPORT_DAILY_MB` | `2048` | *Import the whole account* (Gmail, and any IMAP server folder by folder): the most downloaded from one account in a rolling 24 hours, import and ongoing fetch together; the import pauses there. Gmail allows about 2500 MB a day and locks IMAP for up to a day beyond it. |
| `LMTP_HOST` | none | Deliver fetched mail over LMTP (Dovecot runs Sieve, quota, dedup); without it, IMAP APPEND. |
| `LMTP_PORT` | `24` | LMTP port. |
| `LMTP_RECIPIENT` | `{login}` | LMTP recipient template: `{login}` or `{local}` (before the @), e.g. `{local}@example.com`. |
| `MAIL_PROXY_USER` | — | With `MAIL_PROXY_LOGIN`: that login's other account with this username is its own mailbox, never fetched from (receiving switched off at start). |
| `MAIL_PROXY_LOGIN` | — | A login the mail server hands on to another IMAP server: its fetched mail is stored with IMAP APPEND, never over LMTP ([Keeping one login's mail on another server](#keeping-one-logins-mail-on-another-server-mail_proxy_)). |
| `IDENTITY_SMTP_ENABLED` | `true` | Settings → My account: *Send* on a connected account, *Send through* on an address: send an identity's mail through a connected account or another SMTP server. |
| `MICROSOFT_CLIENT_ID` | none | Azure app for *Sign in with Microsoft* (Outlook.com/Hotmail need it) and Outlook calendars (with the delegated Graph permission `Calendars.ReadWrite`, see [Other accounts](other-accounts.md#sign-in-with-google--microsoft-oauth-20)); all three must be set. |
| `MICROSOFT_CLIENT_SECRET` | none | Its secret. |
| `MICROSOFT_REDIRECT_URI` | none | `https://<your host>/api/fetch-accounts/oauth/microsoft/callback`. |
| `MICROSOFT_TENANT` | `common` | `common`, `consumers`, `organizations` or a tenant id. |
| `EXTRACT_MAX_BYTES` | `20971520` (or `TIKA_MAX_BYTES`) | Largest attachment (decoded bytes) whose text Rave reads itself: PDF, Office (docx, xlsx, pptx, doc, xls, ppt), OpenDocument, RTF, text, CSV, HTML and attached e-mails (see [search](search.md)). |
| `EXTRACT_TIMEOUT_SECS` | `30` | Seconds Rave's own text extraction may take for one attachment. |
| `TIKA_URL` | none | Deprecated: not used from 0.20. Optional Apache Tika server (e.g. `http://tika:9998`): a second reader for the formats Rave does not read itself (xlsb, Word 95, ...) and for files its readers fail on (see [search](search.md#optional-older-formats)). Unset: nothing is missing for the formats Rave reads. |
| `TIKA_MAX_BYTES` | `20971520` | Deprecated: not used from 0.20. Largest attachment (decoded bytes, 20 MB) sent to Tika. |
| `TIKA_TIMEOUT_SECS` | `30` (`60` with `TIKA_OCR`) | Deprecated: not used from 0.20. Seconds Tika may take for one attachment. |
| `TIKA_CONTENT_TYPES` | PDF, Office, OpenDocument, RTF, text, CSV, HTML, e-mail | Deprecated: not used from 0.20. Comma-separated content types sent to Tika (`type/prefix*` for a prefix). |
| `TIKA_OCR` | `false` | Deprecated: not used from 0.20. The Tika server has OCR (Tesseract): Rave stops asking it to skip OCR, so scanned PDF pages are read, and sends JPEG, PNG and TIFF images too. Only used when the built-in OCR (`OCR_ENABLED`) is off. Turning it on reads again the attachments that gave no text (see [search](search.md#reading-mail-again)). |
| `TIKA_MIN_IMAGE_BYTES` | `30720` | Deprecated: not used from 0.20. Images smaller than this (decoded bytes, 30 KB) are not sent to Tika: logos, icons, signatures. |
| `TIKA_GENERATION` | `0` | Deprecated: not used from 0.20. Raise it to have every attachment that gave no text read again, after a change on the Tika server Rave cannot see (new OCR languages). |
| `OCR_ENABLED` | `true` | Built-in OCR: Rave reads images (JPEG, PNG, WebP, TIFF, and HEIC/HEIF in the published image and release tarballs) and the scanned pages of PDFs (JPEG, CCITT G3/G4, JBIG2) itself with Tesseract, in a worker process with limits. In the published image and release tarballs; `false` turns it off. See [search](search.md#built-in-ocr). |
| `OCR_LANGS` | English and the users' languages | Tesseract languages joined with `+`; each needs its `.traineddata` (tessdata_fast) in `OCR_TESSDATA`. Unset: English plus the interface languages this server's users chose (their browser's on *Auto*), at most four, updated as they change ([details](search.md#languages)). A change reads again the attachments that gave no text. |
| `OCR_TESSDATA` | `/usr/share/rave/tessdata`, then `share/rave/tessdata` next to the binary | Directory with the language data. The image and the release tarball ship Rave's 12 interface languages; others: see [languages](search.md#languages). |
| `OCR_CONCURRENCY` | `1` | Files read by OCR at the same time (one CPU core each), from all users. |
| `OCR_TIMEOUT_SECS` | `60` | Seconds one file may take (a page takes about 0.6 s on one core). |
| `OCR_MEMORY_MB` | `1024` | Address space (MB) of one OCR worker. |
| `OCR_MAX_PAGES` | `20` | Pages read per file (TIFF pages, scanned PDF pages). |
| `OCR_MAX_BYTES` | `20971520` | Largest file (decoded bytes, 20 MB) read by OCR. |
| `OCR_MIN_IMAGE_BYTES` | `30720` | JPEG, PNG and WebP images smaller than this (30 KB) are not read: logos, signatures. TIFFs always are. |
| `OFFICE_CONVERTER_URL` | none | Optional, for older formats only. A [Gotenberg](https://gotenberg.dev) server (e.g. `http://gotenberg:3000`, LibreOffice) for the previews `OFFICE_CLI_URL` does not make: old Excel files (`xls`) and OpenDocument presentations (`odp`), plus the styles and page setup of `ods` files and a second try for files the converter cannot read. Unset or empty: those are offered for download. Run it without network access (see `deploy/stack/compose.office.yml`). |
| `OFFICE_CLI_URL` | none | The converter of the [rave-office](../deploy/office/README.md) image (e.g. `http://office-convert:3000`): Word, OpenDocument text, RTF, PowerPoint and Excel files (`doc`, `docx`, `odt`, `rtf`, `ppt`, `pptx`, `xlsx`, `xlsm`, `xltx`, `xltm`) are converted for the preview with ArtCraft's `wordcraft-cli` / `deckcraft-cli` / `gridcraft-cli` instead of LibreOffice (5–20× faster); a spreadsheet shows every visible sheet with its page setup. `xls` and `odp` stay on `OFFICE_CONVERTER_URL`, and `ods` goes there first (GridCraft reads only its data); when both are set, a file the first one fails on goes to the other (the first then gets at most half of `OFFICE_PREVIEW_TIMEOUT_SECS`). Alone, all of those and `ods` (data only) are previewed, `xls` and `odp` download. Same limits, cache and checks as `OFFICE_CONVERTER_URL`; run it without network access (see `deploy/stack/compose.convert.yml`). Ignored in `DEMO_MODE` and with `OFFICE_PREVIEW_CACHE_ONLY`. |
| `OFFICE_EDITOR_URL` | none | Beta. Where the browser loads the document editors: the rave-office web origin, best a subdomain next to Rave's (e.g. `https://office.example.com` beside `mail.example.com`), never Rave's own origin (the editors run third-party WebAssembly on untrusted documents and must never share Rave's session); proxy setup in [deploy/office](../deploy/office/README.md#the-editors-address). With `FILES_ENABLED`, Files then offers *Edit* for Word, Excel, PowerPoint, PDF and pictures (see [features](files.md#editing-beta)); the origin is added to the CSP's `frame-src`, and rave-office must let Rave frame it (its `RAVE_ORIGIN`). Reported as the `office_editor` capability with the URL in `/api/health`. A plain `http(s)://host[:port][/path]` only (no user, query or fragment); anything else is logged and leaves the editors off. On Rave's own origin (the one in `WEBAUTHN_RP_ORIGIN`, e.g. `https://mail.example.com/editors`) it is refused with an error in the log and the editors stay off; the web app refuses its own origin too. In `DEMO_MODE` the editors open files read-only: the web says so, and the demo refuses every save (new versions, new documents, uploads). |
| `OFFICE_PREVIEW_MAX_MB` | `25` | Largest attachment (MB) sent to the converter; larger ones are offered for download. |
| `OFFICE_PREVIEW_TIMEOUT_SECS` | `60` | Seconds one conversion may take, waiting for a free slot included. |
| `OFFICE_PREVIEW_CONCURRENCY` | `2` | Conversions sent to the converter at the same time, from all users; one user's take at most this many minus one (at least one), so one user's slow files leave a slot for the others. |
| `OFFICE_PREVIEW_CACHE_MB` | `500` | Converted PDFs kept per user (`DATA_DIR/<user>/office-preview/`, by a hash of the file), the least recently viewed removed first. `0`: none kept. Not part of exports. |
| `OFFICE_PREVIEW_CACHE_ONLY` | `false` | `true`: office previews only from the PDFs already in that cache (converted earlier, or pre-converted as the [public demo](../deploy/demo/README.md#office-previews) does); a document not in it gets the usual download fallback (`404 PREVIEW_NOT_CACHED`) and no converter is contacted, even with `OFFICE_CONVERTER_URL` set. The cache is then only read: nothing is added and nothing is removed for age. Reported as the `office_preview` capability. Works in `DEMO_MODE` too (which never uses a converter). |
| `SERVER_SEARCH` | `auto` | Ask the IMAP server's search (Dovecot FTS) too: `auto` until Rave's index covers the mailbox (bodies and attachments), `always`, or `off`. |
| `BODY_CACHE_DAYS` | `30` | Keep message bodies of mail at most this many days old in the database; older ones are dropped once indexed and fetched from IMAP when opened (see [docs/body-cache.md](body-cache.md)). `all` keeps every body. |
| `BODY_CACHE_RECENT_OPEN_DAYS` | `14` | Also keep the bodies of mail opened in the last this many days. |
| `BODY_CACHE_VACUUM_HOURS` | `2-5` | Hours (server local time) in which the one-time `VACUUM` that gives the space of dropped bodies back to the disk may run. |

</details>

## Password changes

IMAP has no command to change a password, so Rave delegates it to a helper
program that knows where your mail server keeps its credentials. Set
`PASSWORD_CHANGE_COMMAND` to its path (arguments may follow, separated by
spaces; there is no shell) to let users change their password under
Settings → Security. Rave first checks the current password over IMAP,
then runs the helper with `{"username": "...", "new_password": "..."}` as
JSON on stdin (never in argv or the environment). Exit status `0` means
changed, `1` new password rejected, `2` unknown user, anything else failure.
The helper runs with an empty environment apart from `PATH` and systemd's
`CREDENTIALS_DIRECTORY`, so database secrets can be supplied with
`LoadCredential=`.

After a change, the user's other sessions are signed out and their
passwordless passkeys, which wrap the old password, are removed (passkeys for
two-step verification stay). Accounts on custom mail servers
cannot change their password.

[`contrib/password-helpers/dovecot-sql`](../contrib/password-helpers/dovecot-sql)
is an example helper for Dovecot with a MySQL/MariaDB passdb. For a Dovecot
passwd-file, Rave has one built in: `PASSWORD_CHANGE_COMMAND="/path/to/rav-email-server
user-directory passwd-file /etc/dovecot/passwd"` (ARGON2ID hashes in Dovecot's
format, the same `<file>.lock` flock as [`deploy/stack/rave-stack`](../deploy/stack/rave-stack);
Rave must be allowed to write the file and its directory). The stack is set up
this way ([deploy/stack/README.md](../deploy/stack/README.md#users)).

## Administrators

With `USER_DIRECTORY_COMMAND` set (same contract as above, with an `op` in the
request: `list` prints `{"users":[{"username","disabled"}]}` on stdout, `add`,
`set_password`, `disable`, `enable`; exit `4` when `add` finds the login
taken), the logins in `RAVE_ADMINS` get Settings → Administration → Users:
the users with their Rave data size, last sign-in and two-step status; *Add
user* and *Reset password* with a generated one-time password shown once (the
user must choose their own at the next sign-in, and is signed out
everywhere on a reset); *Reset two-step* for a user who lost their
authenticator (removes their TOTP, all their passkeys and passkey-only mode,
so they sign in with the password alone and enrol again; it also signs them
out everywhere and revokes their app and MCP tokens, unless the request says
`{"keepSessions": true}`; until they enrol again their password alone signs
them in); *Disable* and *Enable*; and a log of every action.
Every admin call checks `RAVE_ADMINS` again, only for a session on the
configured mail server (`IMAP_HOST`), and wants the administrator's
password (and second factor: the TOTP code or a passkey) re-entered within
the last ten minutes. With
`RAVE_ADMIN_REQUIRE_2FA` (the default) an administrator without two-step
verification (TOTP or a passkey for two-step verification; passwordless
passkeys count only with passkey-only sign-in, as the password alone would
otherwise still sign in) is refused every admin call,
re-authentication included, and the Users tab points them to Settings → My account → Security.
The session itself must also have gone through two-step verification:
signed in with the password and a factor (or a passwordless passkey with
passkey-only on), or stepped up by the re-authentication with one;
otherwise the admin calls answer `REAUTH_REQUIRED`.

### First-run setup

On a server with a user directory and no users at all, the web app shows
*Create the first administrator* instead of the sign-in: a setup code, a
login (an address such as `you@example.com`, or a short name such as
`admin` unless `LOGIN_REQUIRE_ADDRESS` is set), and a password by the
usual rules (`PASSWORD_MIN_LENGTH`), twice. The user is added through
`USER_DIRECTORY_COMMAND` as *Add user* does (with the stack's helper that
is Dovecot's passwd file, as `rave-stack adduser` writes it), signs in
next, and is an administrator. This is for installs without a shell, such
as [CasaOS and ZimaOS](casaos.md), [umbrelOS](umbrel.md), [Unraid](unraid.md),
[TrueNAS](truenas.md) and [Synology](synology.md); `rave-stack adduser`, `rave-aio adduser` and
`rave-admin adduser` work as before.

- **The setup code** is printed in Rave's log when it starts (and again the
  first time the page is asked for), as plain lines and as the
  `setup_code` field of a log entry: `docker logs rave` (or `podman logs`),
  `journalctl -u rave`, or the app's log in CasaOS, ZimaOS and umbrelOS. So someone
  who finds a fresh install on the network cannot take it: they would also
  need to read its log. It is 20 random characters (about 99 bits),
  changes on every start, is compared in constant time, and the page is
  rate-limited per address like the sign-in.
- **Only while the user list is empty.** Every read of the list (the page's
  status check too) and the addition happen one at a time, so two requests
  at once make one administrator and the other is told to sign in. The
  status check (`GET /api/setup`, asked by the sign-in page) keeps the
  list's answer for 5 seconds, so it cannot be used to run the helper over
  and over. A helper that fails after it wrote the user (killed at
  `PASSWORD_CHANGE_TIMEOUT_SECS`, say) is asked for the list again: if the
  login is there, the administrator was made.
- **Once only.** Afterwards `DATA_DIR/first-admin.json` (written to a
  temporary file and renamed into place) closes the page for good, even if
  every user is removed later; a server found with users writes it too. If
  it cannot be written, the user is still made and the page answers
  `SETUP_RECORD_FAILED`: set `RAVE_ADMINS` to that login, or they are no
  administrator after a restart.
- **Who is administrator.** With `RAVE_ADMINS` empty, the file names the
  login made on the page, which is an administrator as long as
  `RAVE_ADMINS` stays empty. Once `RAVE_ADMINS` is set it alone decides
  (include that login to keep them). Deleting that user under
  Administration → Users takes the name out of the file, so a later user of
  the same login never becomes administrator by it. With `RAVE_ADMINS` set
  before the first start, the page only makes one of the logins it names,
  and the file names nobody.
- Never in `DEMO_MODE`, and not without `USER_DIRECTORY_COMMAND`.

## Cookies over http and https

Rave's cookies are `HttpOnly` where scripts need not read them and always
`SameSite=Strict` (the OAuth nonce cookies `Lax`, so they come back with the
provider's redirect). Whether they are also `Secure`, so the browser never
sends them over plain http, is `COOKIE_SECURE`. With `auto` (the default)
a cookie is `Secure` when anything says the browser came over https:
`WEBAUTHN_RP_ORIGIN` starts with `https://` (then every cookie is), the
proxy sends `X-Forwarded-Proto: https` or `Forwarded: proto=https`, or the
page's `Origin` or `Referer` is https. Only a request with none of these
(plain http straight to Rave, or a proxy that says http) gets cookies
without it.

These headers can only add `Secure`, never take it away, so forging one
gains nothing: it changes only the answer to the request that carries it,
and a cookie marked `Secure` over plain http is merely not kept by that
browser. That is also why a forwarded https from an address outside
`TRUSTED_PROXIES` still counts (it is logged once: list the proxy there, so
Rave sees the clients' addresses). An https request that arrives with none
of the signs (a proxy that sends no `X-Forwarded-Proto`, on a server
without `WEBAUTHN_RP_ORIGIN`) would get cookies without `Secure` on its
`GET` requests; the sign-in itself is a `POST`, whose `Origin` browsers
always send. Set `COOKIE_SECURE=true` where Rave is only ever reached over
https and you want that to hold whatever the proxy sends.

With a user directory only the logins it lists can sign in, in the spelling
it lists them (lower case). An alias the mail server also accepts, such as
`erik` for `erik@example.com` with Dovecot's `auth_default_realm`, or another
case, is refused: each would otherwise be another person to Rave.
Administrators cannot reset or disable themselves or each other in the web
(that includes *Reset two-step*).
A disabled user stays disabled across restarts (Rave's own record in
`DATA_DIR/server.sqlite`), even if the mail server would let them in.

## One data directory per person

Everything Rave keeps about a person, two-step verification included, is in
one data directory, found from the login. Rave finds the same directory for
every *case* of a login (`LOGIN_CASE`). It cannot know the other names a mail
server accepts for the same mailbox: Dovecot with `auth_default_realm` takes
`erik` for `erik@example.com`, and so do aliases in many setups. Each such
name would be another person to Rave, with an empty directory, no second
factor, and the mailbox behind it.

The guarantee holds when either is true:

- a **user directory** is configured (`USER_DIRECTORY_COMMAND`): only the
  logins it lists sign in, in the listed spelling (the Docker stack and the
  LXC install have one);
- the **mail server accepts one spelling** of each user apart from case.
  `LOGIN_REQUIRE_ADDRESS=true` covers the common case of a bare name for an
  address; other aliases (`erik.lind@` for `erik@`) are the mail server's
  configuration to avoid.

Removing a user removes every data directory of the login (`rav-email-server
user-dirs <login>` lists them). A directory still there after a login was
removed (left by an older script, or a failed removal) is recorded and never
given to a new user of the same login: sign-in to that login is refused
(`ACCOUNT_NEEDS_ADMIN`) until it is removed from `DATA_DIR`.

## Keeping one login's mail on another server (`MAIL_PROXY_*`)

The Docker stack and the LXC install can hand one login on to another IMAP
server: the person keeps signing in with the login and password of this
server, and Dovecot logs in to the other server with the login there. Rave,
native apps on IMAPS and the search then see the other server's mailbox.

| Variable | Default | Description |
|---|---|---|
| `MAIL_PROXY_LOGIN` | — | The login **on this server** whose mailbox is elsewhere (a user here: its password is checked here), not the login on the other server. Empty: nothing is handed on. Rave reads it too. |
| `MAIL_PROXY_HOST` | — | The other IMAP server, e.g. `imap.provider.example`. |
| `MAIL_PROXY_TLS` | `ssl` | `ssl` (TLS from the start) or `starttls`. The certificate is checked against the system's CA bundle. |
| `MAIL_PROXY_PORT` | `993` / `143` | By `MAIL_PROXY_TLS`. |
| `MAIL_PROXY_USER` | — | The login on the other server. Rave reads it too: an other account of `MAIL_PROXY_LOGIN` with this login is that very mailbox, so its receiving is switched off at start and cannot be switched on (sending and its addresses stay). |
| `MAIL_PROXY_PASSWORD` | — | The password there (an app password where the provider has them). Written to a root-only Dovecot file; any characters. Rave itself does not get it (the stack blanks it for Rave's container; on LXC, `rave.service` has `UnsetEnvironment=MAIL_PROXY_PASSWORD`). |

- **Docker stack:** in `.env` (single quotes around a password with `$`, `#`
  or spaces), then `docker compose up -d` (Dovecot's `start.sh` writes
  `/etc/dovecot/rave-proxy.conf` and stops with a message on a wrong value).
- **LXC:** in `/etc/rave/rave.env` under your settings, then
  `rave-admin mail-proxy`: it writes `/etc/dovecot/rave-proxy.conf`, checks it
  with `doveconf`, loads it into Dovecot and restarts Rave. It refuses a
  `MAIL_PROXY_LOGIN` that is not a user here. When the login handed on
  changes (or the proxy is switched on or off) Dovecot is restarted, which
  ends every IMAP connection for a moment, so no connection opened before
  goes on with the previous settings; when only the password, host, port or
  TLS changes, a reload does and the login never reaches its local mailbox
  meanwhile. Installs from before this include the file after
  `rave-admin migrate` (or the next update), which also gives `rave.service`
  a drop-in with `UnsetEnvironment=MAIL_PROXY_PASSWORD`.

When the login stays the same but the mailbox behind it changes, Rave's copy
of the old mailbox would be taken for the new one: its UIDs are reused there,
so tags and snoozes could land on other messages and old mail would stay in
search results. `rav-email-server user-reset-mail <login>`, with Rave
stopped, forgets that copy and the search index and keeps everything else
(settings, contacts, calendars, accounts, two-step verification, sessions);
the mailbox is read and indexed again at the next sign-in.

Before switching a login that already has mail here, copy that mail to the
other server, then run `rave-admin reset-mail <login>` (LXC; it stops Rave
for a moment and runs `rav-email-server user-reset-mail` as the service runs
it) or, with the stack, `docker compose stop rave && docker compose run --rm --no-deps
rave /app/rav-email-server user-reset-mail <login> && docker compose start rave`.

What changes for that login:

- An other account it had for that mailbox (to fetch it into the local
  mailbox before) would now copy every message into itself. Rave switches
  its receiving off when it starts and greys the switch out (*This is your
  mailbox itself*); sending through it and its addresses stay as they are.
- Fetched mail of its other accounts is stored on the other server with IMAP
  APPEND through the proxy, not over LMTP into the local mailbox (Rave skips
  LMTP for `MAIL_PROXY_LOGIN`). Its filters (Sieve) therefore do not run on
  fetched mail, and Rave keeps the login while fetching, as without LMTP.
- Only IMAP is handed on: ManageSieve stays here, so the filter editor edits
  scripts that no mail passes through.
- `nologin` in the passwd-file (a disabled user) does not stop the proxied
  IMAP login in native apps; Rave itself still refuses it, and
  `rave-admin deluser` / `./rave-stack deluser` remove it.

### A copy here, in case the other server is lost (LXC)

While the login is handed on, its own mailbox here is unused.
`rave-admin mail-backup on` has Dovecot keep it as a copy of the mailbox on
the other server, made every hour by a systemd timer
(`rave-mail-backup.timer`): every folder, with the read, starred and
answered states, only what changed since the last copy. It uses
`MAIL_PROXY_HOST`, `MAIL_PROXY_USER` and `MAIL_PROXY_PASSWORD`, so nothing
else is set up.

```sh
rave-admin mail-backup on       # the first copy now (it may take a while), then hourly
rave-admin mail-backup status   # the last copy, a failure since, the next one
rave-admin mail-backup run      # a copy now
rave-admin mail-backup off      # no more copies; the last one stays
```

- **It is a mirror, not an archive:** what is deleted or moved on the other
  server is deleted or moved here at the next copy. Older states are in your
  backups of the container (`vzdump`, `rave-admin backup`), which hold the copy
  like any mailbox here.
- **It stops rather than lose the copy:** no copy is made while the login is
  not handed on (its mailbox here is then the one in use), when the other
  server cannot be read, or when it suddenly has much less mail than the copy
  (none, or less than half of 50 or more messages). `rave-admin mail-backup run
  --force` makes it anyway, e.g. after clearing out mail there on purpose.
- **Mail must not be delivered here meanwhile:** the copy would delete what
  is not on the other server. Mail for the login goes to the other server
  (its MX), and Rave stores fetched mail there too. When messages were saved
  in the mailbox here since the last copy (`doveadm search SAVEDSINCE`), or
  it has more than the last copy left, the copy stops and says so
  (`rave-admin export <login>` keeps them, then `run --force` deletes them
  here). A copy that failed partway or was stopped has saved messages here
  too: counting starts where it ended, not at the last copy made.
- **Mail coming in there during a copy:** `doveadm backup` then exits 2
  (*some changes couldn't be synced*); the copy is run again once, straight
  away, before the run counts as failed.
- **A copy that no longer fits starts over:** when the copy here and the
  mailbox there no longer go together (a new UIDVALIDITY there, mail
  delivered here and forced over), `doveadm backup` fails with exit 65
  (*INBOX can't be deleted*) every time. The copy then starts over in an
  emptied mailbox, once per run, after the checks above have passed.
- **The first copy starts in an empty mailbox:** Dovecot cannot take over
  folders it did not make (an INBOX of the mailbox's own cannot be replaced),
  so the login's mailbox here is deleted first. When it still holds mail from
  before the login was handed on, `on` says how many messages and asks first
  (`rave-admin export <login>` keeps them); `run` then deletes it only with
  `--force`. An empty one (an INBOX made at a sign-in) goes without asking.
  When `rave-admin mail-proxy` no longer hands the login on (e.g. after the
  steps below), what was recorded about its copies goes: handed on again,
  its next copy is a first one, and `on` asks before it deletes the mail
  here.
- One at a time: `on` is refused while a copy is being made; `off`, and
  `rave-admin mail-proxy` when it takes the login off the list, stop a copy
  the timer started and wait for one started by hand.
- Folders keep the other server's names (e.g. *Gesendet*); Dovecot's own
  Sent, Drafts, Junk, Trash and Archive are there too, empty. Nothing is
  created on the other server.
- The settings for the other server are written to a root-only file for each
  copy and removed after it. Failures are in `journalctl -u rave-mail-backup`.
- **In Rave:** Settings → Status shows that login a section *Copy on this
  server*: whether it is on, the last copy (when, how many messages), a
  failure since, and *Out of date* when the last copy is over three hours old.
  `rave-admin mail-backup` writes it to `DATA_DIR/mail-backup.json` (readable
  by Rave, for the login it names only), from the first `on`.

When the other server is gone, the login uses the copy:

1. `rave-admin mail-backup off`
2. In `/etc/rave/rave.env`: `MAIL_PROXY_LOGIN=` (empty), then
   `rave-admin mail-proxy` (Dovecot no longer hands the login on; Rave restarts).
3. `rave-admin reset-mail <login>`: Rave reads the mailbox here at the next
   sign-in.

New mail reaches it only when something delivers it here, for example other
accounts Rave fetches into it.

Switching back, once the other server is there again:

1. Move the mail that arrived here meanwhile to the other server (in a mail
   program with both accounts), or keep it with `rave-admin export <login>`.
2. In `/etc/rave/rave.env`: `MAIL_PROXY_LOGIN=<login>`, then
   `rave-admin mail-proxy` (the login is handed on again).
3. `rave-admin reset-mail <login>`: Rave reads the mailbox there at the next
   sign-in.
4. `rave-admin mail-backup on`: the copy starts again in an empty mailbox,
   and `on` asks before it deletes the mail here.

Under the hood: the main passdb continues to a second one (`rave_proxy`)
for the logins in `/etc/dovecot/rave-proxy/proxy-imap`, which adds `proxy=y`,
`host`, `port`, `ssl`/`starttls`, `destuser` and `pass`, with `ssl_client {
ca_file = /etc/ssl/certs/ca-certificates.crt }`. For several such logins or
another Dovecot, the same can be written by hand with extra fields on the
passwd-file line (`proxy=y host=... destuser=... pass=...`).

## Custom mail servers

`ALLOW_CUSTOM_MAIL_SERVERS=true` lets anyone sign in to Rave with an IMAP
server of their own. Rave then cannot trust the address: whoever runs that
server decides which passwords it accepts. So a login on another server than
the configured one gets a data directory of its own, named by the login and the
server together; signing in as `erik@example.com` against some other server
never opens the data of `erik@example.com` on the configured one, nor its
administration. A server is its host, port and TLS setting together: the
configured server is `IMAP_HOST`, `IMAP_PORT` and `TLS_ENABLED`, and the same
host on another port (perhaps someone else's server on a shared machine) is
another. Plain IMAP to a custom server is refused unless
`CUSTOM_SERVERS_ALLOW_PLAIN_IMAP=true`. A user directory
(`USER_DIRECTORY_COMMAND`) and custom servers cannot be combined.

Up to 0.8 the data directory of such a login was named by the address alone.
After the upgrade its owner starts with an empty directory (their mail is
still on their server and syncs again; contacts, settings, drafts and passkeys
kept by Rave are in the old directory). An operator who knows the directory
is theirs binds it to their server (port 993 with TLS unless `--port` and
`--plain` say otherwise):

    rav-email-server server-db bind-host erik@example.org imap.example.org [--port 993] [--plain]

From then on sign-in to that server uses the old directory (logged as
`bind_host` in the administrators' log), and its sessions survive restarts.
The command finds the directory named by the login, or one an earlier build
bound to the host alone. It prints what will happen, and refuses without
`--force` a directory that has two-step verification (that server's password
alone would open it) or that the configured server's sign-in uses (that
login would get a new, empty directory there). Passwordless passkeys sign in
only to the configured server.

At the first start of this version, Rave revokes the app and AI agent tokens
of every directory the server database records as used with another mail
server (logged). Sign-ins from 0.8 and older were not recorded: an operator
who had custom servers on should revoke tokens and review users by hand (see
the CHANGELOG).

## Public demo (`DEMO_MODE`)

`DEMO_MODE=true` turns Rave into a public demo where anyone signs in to one shared, made-up
mailbox without typing anything. It is meant for hostile visitors: [deploy/demo](../deploy/demo/README.md)
is a ready-made setup around it. Never set it on a server with real mail.

| Variable                  | Default  | Description |
|---------------------------|----------|-------------|
| `DEMO_MODE`               | `false`  | The switch. Everything below only applies with it. |
| `DEMO_USER`               | none     | The shared demo login (**required**), e.g. `alex@example.com`. |
| `DEMO_PASSWORD`           | none     | Its IMAP password (**required**; public anyway). |
| `DEMO_NAME`               | none     | Display name of the demo identity (set at the first sign-in; visitors cannot change it). |
| `DEMO_ACCOUNTS`           | none     | Example connected accounts the demo login gets at its first sign-in, for the per-account inbox: `name\|address\|auth\|host` entries (auth `password`, `google` or `microsoft`) separated by `;`. Stored switched off, without a password, and never fetched (other accounts are off in demo mode); Settings lists them read-only. `deploy/demo/demo.sh seed` sets it while seeding. |
| `DEMO_FRAME_ANCESTORS`    | none     | Origins that may show the demo in an iframe, space or comma separated (`https://docs.example.com`; `http://localhost:port` for trying it). Empty: only the demo's own pages. |
| `DEMO_HOME_URL`           | none     | An http(s) page about Rave (e.g. the docs site) that the demo banner links to as *About Rave* (*Om Rave*), opened in the top window (`target="_top"`; a framing page needs `allow-top-navigation-by-user-activation` in the iframe's `sandbox`). Sent in `GET /api/health` as `demo_home_url` in demo mode. Empty: no link. |
| `DEMO_COOKIE_SAMESITE`    | `strict` | `strict`, `lax` or `none`. Only `none` (sent as `SameSite=None; Secure; Partitioned`) keeps the session in a frame on **another site**; see below. |
| `DEMO_MAX_BODY_KB`        | `32`     | Largest request body. |
| `DEMO_MAX_MESSAGE_KB`     | `64`     | Largest draft save or message sent (no more than `DEMO_MAX_BODY_KB` either). |
| `DEMO_SENDS_PER_HOUR`     | `20`     | Messages sent (now or later, invitation answers) per client address (IPv6: per /56). |
| `DEMO_CHAT_SENDS_PER_HOUR`| `60`     | Chat messages sent, edited or forwarded per client address. |
| `DEMO_DRAFTS_PER_HOUR`    | `30`     | New drafts per client address (saving the same draft again is free). |
| `DEMO_SEARCHES_PER_MINUTE`| `30`     | Searches per client address. |
| `DEMO_WRITES_PER_MINUTE`  | `120`    | All other changes per client address. |
| `DEMO_GLOBAL_FACTOR`      | `10`     | Each limit above times this, counted over all clients together (many addresses share it). |
| `DEMO_MAX_SESSIONS`       | `300`    | Signed-in browsers kept; a new sign-in past it signs out the least recently used one. |
| `DEMO_SEEDING`            | `false`  | Set by `deploy/demo/demo.sh seed` only, while it fills the demo: lets the seed upload its example files (`POST /api/files`, up to 16 MB a request). Never on while visitors are let in. |

With the switch on:

- **Signing in**: the start page signs in to `DEMO_USER` by itself (`POST /api/auth/demo`, rate
  limited like the login), so `https://demo.example.com/` (or `/demo`) opens the mailbox. The
  web shows a slim banner saying it is a demo and shows what the demo refuses disabled, with a
  short note on why (the server still refuses it). Signing in with a
  password (`POST /api/auth/login`) is refused, a browser id the server does not know is
  replaced, and at most `DEMO_MAX_SESSIONS` sessions are kept.
- **Bounded**: besides the body caps and the per-client and overall limits, every text value in
  a change is capped at 1 KB (bodies such as templates, signatures and descriptions at 8 KB),
  and the tables visitors fill have a ceiling for all visitors together (200 contacts, 50 tags,
  150 events, 20 filters, contact groups, templates, saved searches and meeting templates, 300
  group members, 100 stickers, 60 folders; `ROW_CAPS` in `backend/src/demo.rs`).
- **Nothing comes in**: attachment uploads, contact and calendar imports, PGP keys, the share
  target and every other upload are refused with 403 `DEMO_MODE`.
- **Files** (the demo runs with `FILES_ENABLED`): the seeded example files can be browsed,
  downloaded, tagged, moved, renamed, put in the trash and restored, and older versions pinned
  or restored (at most 300 files and folders, 500 versions); uploads, new versions, new
  documents, picture edits, *Save to Files*, imports (Drive, Takeout) and emptying the trash
  are refused, and Files → Import says importing is off. With `OFFICE_EDITOR_URL` the editors
  open the files read-only: the web passes `readOnly`, has no Save and says it is a read-only
  demo, and since the editors themselves may ignore `readOnly`, the server refuses every route
  that would keep what they hand back.
- **Nothing goes out**: sending never uses SMTP. Mail to the demo login's own domain is
  delivered over LMTP (`LMTP_HOST`) to that mailbox, everything else is dropped; Rave then files
  the usual copy in Sent. What lands in the shared mailbox is rewritten: from the demo identity,
  the subject marked `[Demo visitor]`, plain text only, no attachments. Filters cannot forward.
  Other accounts, sending through other servers, Google/Microsoft
  sign-in, the image proxy, the link proxy, push (Web Push and the Android relay), WKD lookups
  and unsubscribing are off or refused. `OFFICE_CONVERTER_URL` is ignored; office previews only
  come from the cache with `OFFICE_PREVIEW_CACHE_ONLY=true` (pre-converted by the seed).
- **Chat**, with the `matrix` feature and `MATRIX_MODE=internal` against a homeserver of
  the demo's own (no bridges, no federation; [deploy/demo](../deploy/demo/README.md#chat)):
  reading, and in the rooms the demo login is in: text messages, replies, threads, edits,
  forwards (`DEMO_CHAT_SENDS_PER_HOUR`), reactions (emoji or text up to 64 bytes), deleting
  its own messages, read markers, marking unread, saved messages and per-room notification
  levels. Refused with 403 `DEMO_MODE`: attachments and voice messages, custom-emoji (`mxc://`)
  reactions, new chats (`POST /api/chat/direct`), joining and leaving rooms, turning chat off,
  key recovery and verification, every `/api/chat/bridges` route, connecting an external
  Matrix account (all of `/api/chat/connect/*` but `internal`), and chat pictures from any
  homeserver but `MATRIX_SERVER_NAME`. Rave does not start in demo mode with
  `MATRIX_EXTERNAL` on, `MATRIX_ALLOWED_PRIVATE_HOSTS` set or another `MATRIX_MODE`. Agents
  (MCP, so also `chat.send`) are off.
- **The account stays as it is**: password change, two-step verification and passkeys, app
  tokens, the sessions list (it would show other visitors), signing other sessions out,
  administration, rebuilding the search index, and adding, deleting or renaming identities
  (name and address) are refused.
- **Privacy**: `/privacy.html` is the demo's own privacy text (cookies, what is stored and for
  how long, and that whatever visitors type is visible to the others until the reset); the
  banner links to it.
- **Closed by default**: only the changes on a fixed list (`WRITES` in `backend/src/demo.rs`:
  reading, flagging, moving, deleting, drafts, sending, search, folders, tags, contacts,
  templates, filters, calendar, settings, chat as above) are let through; any other non-GET route, including
  ones added later, is refused until it is listed.
- **Framing**: the pages' `Content-Security-Policy` has `frame-ancestors 'self'` plus
  `DEMO_FRAME_ANCESTORS` instead of `'none'`.

**Cookies in a frame.** Browsers send `SameSite=Strict` cookies to a frame only when the framing
page is on the same *site* (registrable domain) as the frame: a docs page on
`rave.example.com` framing `demo.rave.example.com` is the same site (`example.com`), so the
default keeps working and keeps the CSRF protection of strict cookies. A docs page on another
domain needs `DEMO_COOKIE_SAMESITE=none`: the cookies are then sent on cross-site requests too
(the `X-Requested-With` header still blocks cross-site form posts) and are partitioned per
top-level site (CHIPS), so browsers that block third-party cookies keep a separate demo session
for the framing page. The demo account holds nothing secret, which is the only reason this is
acceptable here.
