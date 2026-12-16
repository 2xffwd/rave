use figment::{Figment, providers::Env};
use serde::Deserialize;

/// Application configuration loaded via figment.
///
/// Layers (lowest to highest priority):
///   1. Serde defaults
///   2. Environment variables (flat, e.g. `PORT`, `IMAP_HOST`)
#[derive(Debug, Deserialize, Clone)]
#[allow(dead_code)]
pub struct AppConfig {
    /// Bind address for the HTTP server.
    #[serde(default = "default_host")]
    pub host: String,

    /// Port for the HTTP server.
    #[serde(default = "default_port")]
    pub port: u16,

    /// IMAP server hostname. Required in production.
    #[serde(default)]
    pub imap_host: Option<String>,

    /// IMAP server port.
    #[serde(default = "default_imap_port")]
    pub imap_port: u16,

    /// SMTP server hostname. Required in production.
    #[serde(default)]
    pub smtp_host: Option<String>,

    /// SMTP server port.
    #[serde(default = "default_smtp_port")]
    pub smtp_port: u16,

    /// Whether TLS is enabled for mail connections.
    #[serde(default = "default_tls_enabled")]
    pub tls_enabled: bool,

    /// Path to a PEM certificate to add to the in-process TLS trust store.
    /// Use this when the mail server uses a self-signed cert not in the system
    /// CA bundle. The cert is trusted only within Rav - no system-wide changes.
    #[serde(default)]
    pub tls_ca_cert_path: Option<String>,

    /// TCP address for IMAP connections. Defaults to imap_host when not set.
    /// Set to 127.0.0.1 on servers that cannot reach their own public IP (hairpin NAT).
    /// The imap_host value is still used for TLS SNI.
    #[serde(default)]
    pub imap_connect_host: Option<String>,

    /// TCP address for SMTP connections. Defaults to smtp_host when not set.
    /// Same rationale as imap_connect_host.
    #[serde(default)]
    pub smtp_connect_host: Option<String>,

    /// Directory for persistent data storage.
    #[serde(default = "default_data_dir")]
    pub data_dir: String,

    /// Session timeout in hours.
    #[serde(default = "default_session_timeout_hours")]
    pub session_timeout_hours: u64,

    /// Directory to serve static frontend files from.
    #[serde(default = "default_static_dir")]
    pub static_dir: String,

    /// Environment the application is running in (development, production)
    #[serde(default = "default_environment")]
    pub environment: String,

    /// Optional base path prefix (e.g. "/rav") for serving behind a reverse proxy subpath.
    #[serde(default)]
    pub base_path: Option<String>,

    /// Base URL for the rspamd HTTP API (e.g. "http://127.0.0.1:11334").
    /// When unset, spam/ham reporting is disabled and messages are still moved
    /// to Junk/Inbox but rspamd is not trained.
    #[serde(default)]
    pub rspamd_url: Option<String>,

    /// Allow users to sign in to a mail server of their own choosing. Off by
    /// default: IMAP_HOST must then be configured and users cannot override
    /// mail server settings. SMTP_HOST is optional and falls back to
    /// IMAP_HOST when not set. When on, a login on another host than
    /// IMAP_HOST gets a data directory of its own, bound to (login, host),
    /// and never administration; it cannot be combined with
    /// USER_DIRECTORY_COMMAND ([`AppConfig::check_custom_servers`]).
    #[serde(default = "default_allow_custom_mail_servers")]
    pub allow_custom_mail_servers: bool,

    /// With ALLOW_CUSTOM_MAIL_SERVERS: also allow plain (unencrypted) IMAP to
    /// a custom server. Off: such a sign-in is refused, as the password
    /// would cross the network in the clear.
    #[serde(default)]
    pub custom_servers_allow_plain_imap: bool,

    /// Rewrite http(s) links in rendered emails to pass through /api/link/{user}.
    /// Each link is HMAC-signed to prevent open redirect abuse.
    /// Requires a secret persisted in data_dir/link_proxy.key (auto-generated on first run).
    #[serde(default)]
    pub link_proxy_enabled: bool,

    /// Load remote images in mail through a privacy proxy on this server (the sender
    /// never sees the reader's IP or browser), remove tracking pixels, and prefetch
    /// new messages' images on sync so opening a message reveals nothing.
    /// Signing key in data_dir/image_proxy.key (auto-generated).
    #[serde(default)]
    pub image_proxy_enabled: bool,

    /// Sender images in the message list and reading pane (`AVATARS_ENABLED`):
    /// BIMI logos, Gravatar/Libravatar and site icons, each only when the user
    /// turns that source on, fetched and cached by this server (the browser
    /// contacts no one else). Set to false to never look any up; contact
    /// photos are shown either way. Always off in the demo.
    #[serde(default = "default_true")]
    pub avatars_enabled: bool,

    /// Send a Content-Security-Policy with the web app's pages (inline scripts
    /// allowed by the hashes the frontend build writes to csp-hashes.json).
    /// Set to false to turn it off.
    #[serde(default = "default_true")]
    pub csp_enabled: bool,

    /// Keep watching mail (push notifications, vacation responder) while no
    /// Rav window is open. This keeps the user's IMAP login encrypted on disk
    /// (in the user's database, with the key in data_dir/background.key); set
    /// to false to never store it.
    #[serde(default = "default_true")]
    pub background_watch: bool,

    /// Keep sessions across restarts: each session is stored encrypted with a key
    /// derived from its token (only in the user's cookie), under data_dir/sessions.
    #[serde(default)]
    pub session_persist: bool,

    /// Google OAuth client for calendars (see the README). All three must be
    /// set to offer "Connect Google account".
    #[serde(default)]
    pub google_client_id: Option<String>,
    #[serde(default)]
    pub google_client_secret: Option<String>,
    /// e.g. `https://mail.example.com/api/calendar/google/callback`; must be
    /// listed as an authorized redirect URI of the OAuth client.
    #[serde(default)]
    pub google_redirect_uri: Option<String>,

    /// Contact for Web Push services (VAPID `sub`): a `mailto:` or `https:` URL.
    #[serde(default = "default_push_subject")]
    pub push_subject: String,

    /// Push relay for the Android app (`NATIVE_PUSH_RELAY`, e.g.
    /// `https://push.rave.example`): wakes the app through Firebase Cloud
    /// Messaging with the same encrypted payload a browser gets by Web Push.
    /// Empty (the default): native push is off. See docs/android.md.
    #[serde(default)]
    pub native_push_relay: Option<String>,

    /// Prefetch images only for messages newer than this many days.
    #[serde(default = "default_image_prefetch_days")]
    pub image_prefetch_days: u32,

    /// WebAuthn relying party ID (e.g. "box.example.com").
    /// Required for passkey enrollment and authentication. When unset, passkey routes
    /// return 503.
    #[serde(default)]
    pub webauthn_rp_id: Option<String>,

    /// WebAuthn relying party origin URL (e.g. "https://box.example.com").
    /// Must match the browser's origin exactly. Required with webauthn_rp_id.
    #[serde(default)]
    pub webauthn_rp_origin: Option<String>,

    /// Android app builds, besides the Play app, that may use passkeys for
    /// this server: `package:SHA256` pairs, comma-separated (e.g. the
    /// side-by-side test build on a dev server). Listed in assetlinks.json
    /// and accepted as `android:apk-key-hash:` origins (`mfa::passkey`).
    #[serde(default)]
    pub passkey_android_apps: Option<String>,

    /// Comma-separated list of trusted proxy CIDRs whose forwarded IP headers
    /// are accepted for rate limiting (e.g. "127.0.0.1/32,172.28.0.0/24").
    /// When unset, X-Real-IP and X-Forwarded-For are ignored and the raw socket
    /// peer address is used. Set this to your reverse proxy's IP or subnet when
    /// running behind nginx, Apache, Caddy, or any other proxy.
    #[serde(default)]
    pub trusted_proxies: String,

    /// A header a proxy in TRUSTED_PROXIES sets to the client's address
    /// (`X-Real-IP`, `CF-Connecting-IP`, ...), read instead of
    /// X-Forwarded-For. Empty (default): X-Forwarded-For, read from the right
    /// (the first address that is not a trusted proxy). Only name a header
    /// the proxy always sets, replacing any the client sent.
    #[serde(default)]
    pub client_ip_header: String,

    /// Enable in-browser PGP (sign, encrypt, verify, decrypt).
    /// Controlled by WEBMAIL_PGP in the box wizard; defaults to true.
    #[serde(default = "default_pgp_enabled")]
    pub pgp_enabled: bool,

    /// ManageSieve server hostname. When set, filter rules are pushed as Sieve scripts
    /// in addition to being stored in SQLite. The IDLE filter application skips rules
    /// that are Sieve-capable when this is configured.
    #[serde(default)]
    pub sieve_host: Option<String>,

    /// ManageSieve server port.
    #[serde(default = "default_sieve_port")]
    pub sieve_port: u16,

    /// Edit a server-side Sieve script as the filter rules instead of keeping them in
    /// SQLite: a script name, or "active" for the active script. Needs SIEVE_HOST.
    /// Rules are read from and written back to the script (untouched rules keep their
    /// exact text), so other Sieve editors can be used alongside Rav.
    #[serde(default)]
    pub sieve_script: Option<String>,

    /// Max concurrent SQLite connections held per user in the connection pool.
    #[serde(default = "default_db_pool_max_connections_per_user")]
    pub db_pool_max_connections_per_user: u32,

    /// Seconds a user's connection pool may sit unused before the eviction
    /// sweep drops it. Freed on next access by opening a new pool.
    #[serde(default = "default_db_pool_idle_timeout_secs")]
    pub db_pool_idle_timeout_secs: u64,

    /// Max number of per-user connection pools held in memory at once.
    /// When exceeded, the least-recently-used pool is evicted to make room.
    #[serde(default = "default_db_pool_max_users")]
    pub db_pool_max_users: usize,

    /// Absolute path of a helper program that changes a mailbox password in
    /// whatever store the mail server authenticates against. When unset,
    /// password changes are disabled. The helper receives
    /// `{"username": ..., "new_password": ...}` as JSON on stdin and exits 0
    /// on success, 1 for a rejected password, 2 when the user is unknown.
    /// Arguments may follow the program, separated by spaces.
    #[serde(default)]
    pub password_change_command: Option<String>,

    /// Minimum length (in characters) of a new password.
    #[serde(default = "default_password_min_length")]
    pub password_min_length: usize,

    /// Seconds the password change helper may run before it is killed.
    #[serde(default = "default_password_change_timeout_secs")]
    pub password_change_timeout_secs: u64,

    /// A helper that manages the mail server's users (list, add, set_password,
    /// disable, enable), same contract and arguments as
    /// `PASSWORD_CHANGE_COMMAND` with an `op` in the request (see
    /// `users/directory.rs`). Without it there is no Administration in the web.
    #[serde(default)]
    pub user_directory_command: Option<String>,

    /// Administrators: logins, comma-separated, compared in lower case. Only
    /// settable here (no web path), so a taken-over admin session cannot add
    /// another administrator.
    #[serde(default)]
    pub rave_admins: String,

    /// Administrators must have two-step verification (an authenticator app
    /// or a passkey) before any `/api/admin/*` route answers them (403
    /// `ADMIN_2FA_REQUIRED`). False: only a recommendation in the web.
    #[serde(default = "default_true")]
    pub rave_admin_require_2fa: bool,

    /// Dovecot's doveadm HTTP API (`http://dovecot:8080/doveadm/v1` in the
    /// stack), for exporting and deleting a user's mail from Administration.
    /// Without it (and a key) those two actions are not offered.
    #[serde(default)]
    pub doveadm_api_url: Option<String>,

    /// File holding the doveadm API key (read on every use, so a new key
    /// needs no restart). The stack generates it on the volume both
    /// containers mount; `DOVEADM_API_KEY` gives it directly instead.
    #[serde(default)]
    pub doveadm_api_key_file: Option<String>,

    #[serde(default)]
    pub doveadm_api_key: Option<String>,

    /// Days a deleted user's mail is kept (restorable) before the daily job
    /// removes it for good. 0: at the next run of the job.
    #[serde(default = "default_user_delete_grace_days")]
    pub user_delete_grace_days: u32,

    /// How a login names the person, for everything Rave keeps about them
    /// (data directory, server database, sessions): `exact` (default) as
    /// typed, so `Anna@` and `anna@` are two users; `lower` in lower case,
    /// for mail servers that compare logins without case (Dovecot with
    /// `auth_username_format = %{user | lower}`). The login sent to the mail
    /// server is always the one typed. Never `lower` where the mail server's
    /// logins are case-sensitive: two people would share one data directory.
    #[serde(default = "default_login_case")]
    pub login_case: String,

    /// Logins must be full addresses (`local@domain`); anything else is
    /// refused before the mail server is asked. For mail servers that accept
    /// another spelling of a user (Dovecot's `auth_default_realm` takes
    /// `anna` for `anna@example.com`): without a user directory, that other
    /// spelling would be another person to Rave, with its own data and
    /// without the first one's two-step verification.
    #[serde(default)]
    pub login_require_address: bool,

    /// Let users fetch mail from their other IMAP accounts (Settings → Other
    /// accounts) into their mailbox here. Set to false to turn the feature off.
    #[serde(default = "default_true")]
    pub fetch_accounts_enabled: bool,

    /// Ports other accounts may be reached on (comma-separated). Rave connects
    /// only to the host and port the user entered, and only to these ports.
    #[serde(default = "default_fetch_allowed_ports", deserialize_with = "string_or_number")]
    pub fetch_allowed_ports: String,

    /// Allow other accounts on private, loopback or link-local addresses
    /// (a mail server on the LAN). Off: such hosts are refused, so the feature
    /// cannot be used to probe the server's own network.
    #[serde(default)]
    pub fetch_allow_private_hosts: bool,

    /// Messages larger than this (MB) are not fetched; they stay at the source
    /// and are listed as "too large" (never cleaned up there).
    #[serde(default = "default_fetch_max_message_mb")]
    pub fetch_max_message_mb: u32,

    /// Message bodies fetched from other accounts at once, server-wide (each
    /// can take up to FETCH_MAX_MESSAGE_MB of memory while it is delivered).
    #[serde(default = "default_fetch_max_parallel_downloads")]
    pub fetch_max_parallel_downloads: u32,

    /// Most other accounts one user may add.
    #[serde(default = "default_fetch_max_accounts")]
    pub fetch_max_accounts: u32,

    /// "Import the whole account" (Gmail): the most it downloads from one
    /// account in 24 hours, in MB (counting the ongoing fetch too). Gmail
    /// allows about 2500 MB a day per account across all mail programs and
    /// locks IMAP for up to a day when it is exceeded.
    #[serde(default = "default_fetch_import_daily_mb")]
    pub fetch_import_daily_mb: u32,

    /// FOR TESTING ONLY: allow other accounts over unencrypted IMAP (e.g. a
    /// GreenMail test server). Never set this in production: the password and
    /// all mail would cross the network in clear text.
    #[serde(default)]
    pub fetch_allow_plain_imap: bool,

    /// Calendar subscriptions (`.ics` / `webcal://` URLs) may reach these
    /// private hosts: host names (`radicale.internal`, optionally with a port,
    /// `radicale.internal:5232`) and address ranges (`192.168.1.0/24`,
    /// `fd12::/64`), separated by commas or spaces. Empty (the default): only
    /// public hosts over https. Listed hosts may also use plain http.
    /// Link-local and cloud metadata addresses are refused even when listed;
    /// loopback only when a listed range is itself a loopback range.
    #[serde(default)]
    pub calendar_allowed_private_hosts: String,

    /// Sender trust: the authserv-ids (normally the host names) of the mail
    /// server that receives this server's mail, separated by commas or
    /// spaces. Its `Authentication-Results` header (DKIM, SPF, DMARC) is
    /// shown in the reading pane, when it is the newest one of a message.
    /// List only a server that adds that header to every incoming message;
    /// empty (the default): users choose per message ("Trust this server").
    #[serde(default)]
    pub trusted_authserv_ids: String,

    /// LMTP server that fetched mail is delivered to (e.g. Dovecot's LMTP
    /// listener), so the server's Sieve filters, quota and duplicate checks run
    /// as for any incoming mail. Unset: fetched mail is APPENDed over IMAP.
    #[serde(default)]
    pub lmtp_host: Option<String>,

    /// LMTP server port.
    #[serde(default = "default_lmtp_port")]
    pub lmtp_port: u16,

    /// LMTP recipient for a user: `{login}` is the user's IMAP login name,
    /// `{local}` the part of it before the `@` (e.g. `{local}@example.com`).
    #[serde(default = "default_lmtp_recipient")]
    pub lmtp_recipient: String,

    /// MAIL_PROXY_LOGIN: a login the mail server (Dovecot, set up by the
    /// stack or the LXC install from MAIL_PROXY_*) hands on to another IMAP
    /// server. Its fetched mail is stored with IMAP APPEND through the proxy,
    /// never over LMTP into the local mailbox nobody reads any more.
    #[serde(default)]
    pub mail_proxy_login: String,

    /// MAIL_PROXY_USER: the login on the other server MAIL_PROXY_LOGIN is
    /// handed on to. An other account of MAIL_PROXY_LOGIN with this username
    /// is that very mailbox: it is never fetched from (it would copy every
    /// message into itself), its receiving is switched off at start.
    #[serde(default)]
    pub mail_proxy_user: String,

    /// Let users send mail from an identity through another SMTP server (a
    /// connected other account, or a server they enter) instead of SMTP_HOST.
    #[serde(default = "default_true")]
    pub identity_smtp_enabled: bool,

    /// `MCP_ENABLED`: the MCP endpoint for AI agents (`/api/mcp`, see
    /// `crate::mcp`). Nothing is reachable until a user creates a token with
    /// scopes; false turns the endpoint and those tokens off server-wide.
    /// Always off in DEMO_MODE.
    #[serde(default = "default_true")]
    pub mcp_enabled: bool,

    /// `MCP_OAUTH_ENABLED`: MCP clients (claude.ai connectors, the Claude
    /// apps) may sign in with OAuth 2.1 and the user's approval in the web
    /// app, instead of a token made by hand (`crate::mcp::oauth`). Only
    /// together with `MCP_ENABLED`; false refuses the OAuth endpoints and the
    /// access tokens they issued (connections stay listed, to revoke). Off
    /// unless set (beta in 0.16).
    #[serde(default)]
    pub mcp_oauth_enabled: bool,

    /// `WEBHOOKS_ENABLED`: users may set up outgoing webhooks (Settings →
    /// Webhooks, see `crate::webhooks`). Always off in DEMO_MODE.
    #[serde(default = "default_true")]
    pub webhooks_enabled: bool,

    /// `WEBHOOK_ALLOWED_PRIVATE_HOSTS`: private hosts webhooks may reach
    /// (Home Assistant, n8n on the LAN), in the format of
    /// `CALENDAR_ALLOWED_PRIVATE_HOSTS`. Empty (the default): public hosts
    /// over https only. Listed hosts may also use plain http.
    #[serde(default)]
    pub webhook_allowed_private_hosts: String,

    /// `IMMICH_ALLOWED_PRIVATE_HOSTS`: private hosts users' Immich servers
    /// may be on (most are on the LAN), in the format of
    /// `CALENDAR_ALLOWED_PRIVATE_HOSTS`. Empty (the default): public hosts
    /// over https only. Listed hosts may also use plain http.
    #[serde(default)]
    pub immich_allowed_private_hosts: String,

    /// Microsoft OAuth app (Azure app registration) for "Sign in with
    /// Microsoft" in Other accounts (Outlook.com / Hotmail / Microsoft 365
    /// IMAP). All three must be set; see docs/other-accounts.md.
    #[serde(default)]
    pub microsoft_client_id: Option<String>,
    #[serde(default)]
    pub microsoft_client_secret: Option<String>,
    /// e.g. `https://mail.example.com/api/fetch-accounts/oauth/microsoft/callback`.
    #[serde(default)]
    pub microsoft_redirect_uri: Option<String>,
    /// Directory tenant: `common` (default: personal and work accounts),
    /// `consumers`, `organizations` or a tenant id.
    #[serde(default)]
    pub microsoft_tenant: Option<String>,

    /// Largest attachment (decoded bytes) whose text Rave reads itself (PDF,
    /// Office, OpenDocument, RTF, ...; `search::builtin`). Unset:
    /// `TIKA_MAX_BYTES`.
    #[serde(default)]
    pub extract_max_bytes: Option<u64>,

    /// Seconds Rave's own text extraction may take for one attachment.
    /// Unset: 30.
    #[serde(default)]
    pub extract_timeout_secs: Option<u64>,

    /// Optional Apache Tika server (e.g. `http://tika:9998`). Rave reads PDF,
    /// Office, OpenDocument, RTF, text and HTML attachments itself; Tika
    /// reads the types Rave does not (Excel 95, xlsb, ...) and the files
    /// Rave's readers fail on.
    #[serde(default)]
    pub tika_url: Option<String>,

    /// Largest attachment (decoded bytes) sent to Tika.
    #[serde(default = "default_tika_max_bytes")]
    pub tika_max_bytes: u64,

    /// Seconds Tika may take for one attachment. Unset: 30, or 60 with
    /// `TIKA_OCR` (a scanned page takes Tesseract about 2 s).
    #[serde(default)]
    pub tika_timeout_secs: Option<u64>,

    /// Content types sent to Tika, comma-separated; `type/prefix*` matches a
    /// prefix. Unset: PDF, MS Office and OOXML, OpenDocument, RTF, plain text,
    /// CSV, HTML and attached messages (see `search::tika::DEFAULT_TYPES`).
    #[serde(default)]
    pub tika_content_types: Option<String>,

    /// The Tika server runs OCR (Tesseract): scanned PDF pages are read, and
    /// images (JPEG, PNG, TIFF) of at least `TIKA_MIN_IMAGE_BYTES` are
    /// sent too. Off: Rave asks Tika to skip OCR and never sends images.
    #[serde(default)]
    pub tika_ocr: bool,

    /// Images smaller than this (decoded bytes) are not sent to Tika: logos,
    /// icons and signature images, which rarely hold text worth searching.
    #[serde(default = "default_tika_min_image_bytes")]
    pub tika_min_image_bytes: u64,

    /// Bump to have every attachment that gave no text read again (after a
    /// change on the Tika server Rave cannot see, such as new OCR languages).
    #[serde(default)]
    pub tika_generation: u32,

    /// Built-in OCR (images and scanned PDF pages read by Tesseract inside
    /// Rave, in a worker process; builds with the `ocr` feature, as the
    /// published image and release tarballs). On by default there; `false`
    /// turns it off (then `TIKA_OCR` decides, as before).
    #[serde(default = "default_true")]
    pub ocr_enabled: bool,

    /// Tesseract languages, `+`-separated (`swe+eng+deu`). Each needs its
    /// `<lang>.traineddata` (tessdata_fast) in the language data directory.
    /// Unset: English plus the interface languages this server's users have
    /// chosen (or their browsers', with "auto"), at most four
    /// (`ocr::langs`).
    #[serde(default)]
    pub ocr_langs: Option<String>,

    /// Directory with the `.traineddata` files. Unset: the image's
    /// `/usr/share/rave/tessdata`, then `share/rave/tessdata` next to the
    /// binary's `bin/` (release tarball, LXC install).
    #[serde(default)]
    pub ocr_tessdata: Option<String>,

    /// Files read by OCR at the same time (one CPU core each).
    #[serde(default = "default_ocr_concurrency")]
    pub ocr_concurrency: usize,

    /// Seconds one file may take (a page takes about 0.6 s on one core); no
    /// new page is started after three quarters of it, and what was read by
    /// then is kept.
    #[serde(default = "default_ocr_timeout_secs")]
    pub ocr_timeout_secs: u64,

    /// Memory (address space, MB) of one OCR worker.
    #[serde(default = "default_ocr_memory_mb")]
    pub ocr_memory_mb: u64,

    /// Pages read per file at most (TIFF pages, scanned PDF pages).
    #[serde(default = "default_ocr_max_pages")]
    pub ocr_max_pages: u32,

    /// Largest file (decoded bytes) read by OCR.
    #[serde(default = "default_tika_max_bytes")]
    pub ocr_max_bytes: u64,

    /// JPEG, PNG and WebP images smaller than this are not read (logos,
    /// signature images). TIFFs are always read.
    #[serde(default = "default_tika_min_image_bytes")]
    pub ocr_min_image_bytes: u64,

    /// Gotenberg server (e.g. `http://gotenberg:3000`) that turns Office and
    /// OpenDocument attachments into PDF (LibreOffice) for the attachment
    /// preview. Unset or empty: office files are only offered for download.
    #[serde(default)]
    pub office_converter_url: Option<String>,

    /// Largest attachment (MB, decoded) sent to the converter.
    #[serde(default = "default_office_preview_max_mb")]
    pub office_preview_max_mb: u64,

    /// Seconds one conversion may take (waiting for a free slot included).
    #[serde(default = "default_office_preview_timeout_secs")]
    pub office_preview_timeout_secs: u64,

    /// Converted PDFs kept per user (MB, under DATA_DIR/<user>/office-preview),
    /// the least recently viewed removed first. 0: nothing is kept.
    #[serde(default = "default_office_preview_cache_mb")]
    pub office_preview_cache_mb: u64,

    /// Conversions sent to the converter at the same time (from all users).
    #[serde(default = "default_office_preview_concurrency")]
    pub office_preview_concurrency: usize,

    /// Office previews only from the PDFs already cached (put there by an
    /// earlier converter run, or pre-converted as the demo's seed does); a
    /// document not in the cache gets the download fallback and no converter
    /// is ever contacted, even with OFFICE_CONVERTER_URL set. The cache is
    /// then only read: nothing is added and nothing is aged out.
    #[serde(default)]
    pub office_preview_cache_only: bool,

    /// `OFFICE_CLI_URL`: the converter of the rave-office image
    /// (`http://office-convert:3000`, deploy/office/), whose ArtCraft CLIs
    /// make the previews of Word and PowerPoint files (doc, docx, ppt, pptx)
    /// instead of Gotenberg. Spreadsheets and the other formats stay on
    /// OFFICE_CONVERTER_URL; a file the CLI fails on goes there too.
    #[serde(default)]
    pub office_cli_url: Option<String>,

    /// `OFFICE_EDITOR_URL`: where the browser loads the editors (the
    /// rave-office web origin, e.g. `https://office.example.com`). Files
    /// then offers *Edit* for Word, Excel, PowerPoint, PDF and pictures. Its
    /// origin goes into the CSP's `frame-src`. Unset: no editors.
    #[serde(default)]
    pub office_editor_url: Option<String>,

    /// `FILES_ENABLED`: Files, each user's own files and folders with
    /// versions and a trash (`crate::files`, `/api/files`). Off by default;
    /// the administrator turns it on.
    #[serde(default)]
    pub files_enabled: bool,

    /// `FILES_QUOTA_MB`: what each user's files may take (MB), versions and
    /// the trash included (the same bytes count once). An administrator can
    /// set another quota per user (Administration → Users). 0: no limit.
    #[serde(default = "default_files_quota_mb")]
    pub files_quota_mb: u64,

    /// `FILES_MAX_UPLOAD_MB`: the largest single file (MB) an upload or a
    /// save may bring.
    #[serde(default = "default_files_max_upload_mb")]
    pub files_max_upload_mb: u64,

    /// `FILES_WEBDAV_IDLE_DAYS`: a WebDAV app password not used for this many
    /// days stops working (Settings shows it as expired; the user makes a
    /// new one). 0: they never expire for lack of use.
    #[serde(default = "default_files_webdav_idle_days")]
    pub files_webdav_idle_days: u64,

    /// `FILES_DIR`: where Files keeps the users' file contents (their
    /// blobs, thumbnails, unfinished uploads and import archives), one
    /// directory per user (`FILES_DIR/<user>`), e.g. a NAS share. Unset:
    /// `DATA_DIR/<user>/files`, as before. The database rows and the search
    /// index stay in `DATA_DIR` either way. See [`AppConfig::check_files_dir`].
    #[serde(default)]
    pub files_dir: Option<String>,

    /// `FILES_PUBLIC_LINKS`: users may make public links to their files and
    /// folders (`crate::files::sharing`, the page at `/s/<token>`). Off by
    /// default: an administrator turns them on. Off: no new links, and
    /// existing ones stop answering (kept, so turning it on again brings them
    /// back). Never in the demo.
    #[serde(default)]
    pub files_public_links: bool,

    /// `FILES_PUBLIC_LINK_MAX_DAYS`: the longest expiry a public link may
    /// have, in days. 0 (default): no cap, and links without an expiry are
    /// allowed.
    #[serde(default)]
    pub files_public_link_max_days: u32,

    /// `FILES_SHARING`: users may share files and folders read-only with
    /// other users of this server ("Shared with me"). On by default with
    /// Files; never in the demo.
    #[serde(default = "default_true")]
    pub files_sharing: bool,

    /// `NOTES_ENABLED`: Notes, each user's notebook (`crate::notebook`,
    /// `/api/notebook`): a tree of Markdown notes with clones, links and
    /// backlinks, tags, revisions, a trash, attachments (in the Files store,
    /// counted in the Files quota) and day notes. On by default; not in the
    /// demo.
    #[serde(default = "default_true")]
    pub notes_enabled: bool,

    /// When search also asks the IMAP server (Dovecot FTS) for body matches:
    /// `auto` (default) until Rave's own index covers the mailbox (bodies and,
    /// with TIKA_URL, attachments), `always`, or `off`.
    #[serde(default = "default_server_search")]
    pub server_search: String,

    /// Message bodies of mail at most this many days old stay cached in the
    /// database; older ones are dropped once indexed and fetched from IMAP
    /// again when opened (see `crate::body_cache`). `all`: keep every body.
    #[serde(default = "default_body_cache_days")]
    pub body_cache_days: String,

    /// Bodies of mail opened in the last this many days also stay cached.
    #[serde(default = "default_body_cache_recent_open_days")]
    pub body_cache_recent_open_days: u32,

    /// Hours (server local time, `from-to`) in which the one-time VACUUM that
    /// gives the space of dropped bodies back may run.
    #[serde(default = "default_body_cache_vacuum_hours")]
    pub body_cache_vacuum_hours: String,

    /// The public demo (`DEMO_*` variables, see [`DemoConfig`]). Read from
    /// the environment by [`AppConfig::load`], not with the flat names above.
    #[serde(skip)]
    pub demo: DemoConfig,

    /// Whether cookies get the `Secure` flag: `auto` (default) when the
    /// request came over https (see [`CookieSecure`]), `true` always,
    /// `false` never.
    #[serde(default = "default_cookie_secure", deserialize_with = "string_or_bool")]
    pub cookie_secure: String,

    /// The administrator made on the first-run page (`routes::setup`), kept
    /// in `DATA_DIR/first-admin.json`. An administrator only while
    /// RAVE_ADMINS is empty.
    #[serde(skip)]
    pub first_admin: FirstAdmin,
}

/// The login the first-run page made administrator (see
/// [`AppConfig::first_admin`]); shared by every clone of the config, so the
/// page can set it on the running server.
#[derive(Debug, Clone, Default)]
pub struct FirstAdmin(std::sync::Arc<std::sync::RwLock<Option<String>>>);

impl FirstAdmin {
    pub fn get(&self) -> Option<String> {
        self.0.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn set(&self, login: Option<String>) {
        *self.0.write().unwrap_or_else(|e| e.into_inner()) = login.map(|l| l.trim().to_lowercase()).filter(|l| !l.is_empty());
    }
}

/// COOKIE_SECURE.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CookieSecure {
    /// Secure when the request came over https: WEBAUTHN_RP_ORIGIN is
    /// https, a proxy said so (`X-Forwarded-Proto`, `Forwarded`), or the
    /// page's own `Origin` / `Referer` is https.
    Auto,
    Always,
    Never,
}

/// `DEMO_MODE=true` and its settings (`DEMO_USER`, `DEMO_FRAME_ANCESTORS`,
/// ...): a public demo where anyone signs in to one shared, made-up mailbox.
/// Everything that brings files or data in, reaches other servers or
/// changes the account itself is refused (see `crate::demo`).
#[derive(Debug, Deserialize, Clone)]
pub struct DemoConfig {
    /// `DEMO_MODE`.
    #[serde(default)]
    pub mode: bool,
    /// `DEMO_USER`: the shared demo login that `POST /api/auth/demo` signs in.
    #[serde(default)]
    pub user: Option<String>,
    /// `DEMO_PASSWORD`: its IMAP password (public anyway: anyone can sign in).
    #[serde(default)]
    pub password: Option<String>,
    /// `DEMO_FRAME_ANCESTORS`: origins (space or comma separated, e.g.
    /// `https://rave.example.com`) that may show the demo in an iframe.
    /// Empty: no framing, as outside the demo.
    #[serde(default)]
    pub frame_ancestors: String,
    /// `DEMO_COOKIE_SAMESITE`: `strict` (default), `lax` or `none`. `none`
    /// (with `Secure; Partitioned`) is only needed when the page that frames
    /// the demo is on another site (registrable domain) than the demo.
    #[serde(default = "default_demo_samesite")]
    pub cookie_samesite: String,
    /// `DEMO_MAX_BODY_KB`: largest request body.
    #[serde(default = "default_demo_max_body_kb")]
    pub max_body_kb: u64,
    /// `DEMO_MAX_MESSAGE_KB`: largest draft or message sent (the request body).
    #[serde(default = "default_demo_max_message_kb")]
    pub max_message_kb: u64,
    /// `DEMO_SENDS_PER_HOUR`: messages sent (now or later, invitation
    /// answers) per client address.
    #[serde(default = "default_demo_sends_per_hour")]
    pub sends_per_hour: u32,
    /// `DEMO_CHAT_SENDS_PER_HOUR`: chat messages sent, edited or forwarded
    /// per client address.
    #[serde(default = "default_demo_chat_sends_per_hour")]
    pub chat_sends_per_hour: u32,
    /// `DEMO_DRAFTS_PER_HOUR`: new drafts per client address.
    #[serde(default = "default_demo_drafts_per_hour")]
    pub drafts_per_hour: u32,
    /// `DEMO_SEARCHES_PER_MINUTE`: searches per client address.
    #[serde(default = "default_demo_searches_per_minute")]
    pub searches_per_minute: u32,
    /// `DEMO_WRITES_PER_MINUTE`: all other changes per client address.
    #[serde(default = "default_demo_writes_per_minute")]
    pub writes_per_minute: u32,
    /// `DEMO_GLOBAL_FACTOR`: the limits above times this, counted over all
    /// clients together (a botnet's many addresses share them).
    #[serde(default = "default_demo_global_factor")]
    pub global_factor: u32,
    /// `DEMO_MAX_SESSIONS`: signed-in browsers kept; past it the least
    /// recently used one is signed out.
    #[serde(default = "default_demo_max_sessions")]
    pub max_sessions: usize,
    /// `DEMO_NAME`: the display name of the demo identity (visitors cannot
    /// change the identity's name or address).
    #[serde(default)]
    pub name: Option<String>,
    /// `DEMO_HOME_URL`: an http(s) page about Rave that the demo banner links
    /// to ("About Rave"), e.g. the docs site. Empty: no link.
    #[serde(default)]
    pub home_url: String,
    /// `DEMO_ACCOUNTS`: example connected accounts the demo login gets at
    /// its first sign-in (`demo.sh seed` sets it while seeding), so the
    /// per-account inbox has something to show. Entries separated by `;`,
    /// each `name|address|auth|host` (auth `password`, `google` or
    /// `microsoft`). They are stored switched off and never fetched: other
    /// accounts are off in the demo. See [`crate::demo::DemoAccount`].
    #[serde(default)]
    pub accounts: String,
    /// `DEMO_SEEDING`: `demo.sh seed` sets it while it fills the demo, so
    /// the seed can upload the example files (`POST /api/files`); never on
    /// while visitors are let in.
    #[serde(default)]
    pub seeding: bool,
}

impl Default for DemoConfig {
    fn default() -> Self {
        Self {
            mode: false,
            user: None,
            password: None,
            frame_ancestors: String::new(),
            cookie_samesite: default_demo_samesite(),
            max_body_kb: default_demo_max_body_kb(),
            max_message_kb: default_demo_max_message_kb(),
            sends_per_hour: default_demo_sends_per_hour(),
            chat_sends_per_hour: default_demo_chat_sends_per_hour(),
            drafts_per_hour: default_demo_drafts_per_hour(),
            searches_per_minute: default_demo_searches_per_minute(),
            writes_per_minute: default_demo_writes_per_minute(),
            global_factor: default_demo_global_factor(),
            max_sessions: default_demo_max_sessions(),
            name: None,
            home_url: String::new(),
            accounts: String::new(),
            seeding: false,
        }
    }
}

fn default_demo_samesite() -> String {
    "strict".to_string()
}
fn default_demo_max_body_kb() -> u64 {
    32
}
fn default_demo_max_message_kb() -> u64 {
    64
}
fn default_demo_sends_per_hour() -> u32 {
    20
}
fn default_demo_chat_sends_per_hour() -> u32 {
    60
}
fn default_demo_drafts_per_hour() -> u32 {
    30
}
fn default_demo_searches_per_minute() -> u32 {
    30
}
fn default_demo_writes_per_minute() -> u32 {
    120
}
fn default_demo_global_factor() -> u32 {
    10
}
fn default_demo_max_sessions() -> usize {
    300
}

/// Where the demo's outgoing mail goes: nowhere outside (see `crate::demo::DemoSink`).
pub const DEMO_SMTP_HOST: &str = "demo-sink.invalid";

impl AppConfig {
    /// DEMO_MODE: switch off, whatever else the environment says, every
    /// feature that reaches other servers, brings data in or changes the
    /// account (the routes left are guarded by `crate::demo::guard`).
    pub fn apply_demo_mode(&mut self) {
        if !self.demo.mode {
            return;
        }
        self.allow_custom_mail_servers = false;
        self.fetch_accounts_enabled = false;
        self.identity_smtp_enabled = false;
        // No agents reading the shared demo mailbox (see crate::mcp).
        self.mcp_enabled = false;
        self.mcp_oauth_enabled = false;
        // Nothing leaves the demo for addresses visitors type.
        self.webhooks_enabled = false;
        // No public links or shares out of the shared demo account.
        self.files_public_links = false;
        self.files_sharing = false;
        self.image_proxy_enabled = false;
        self.avatars_enabled = false;
        self.link_proxy_enabled = false;
        self.pgp_enabled = false;
        self.google_client_id = None;
        self.google_client_secret = None;
        self.google_redirect_uri = None;
        self.microsoft_client_id = None;
        self.microsoft_client_secret = None;
        self.microsoft_redirect_uri = None;
        self.native_push_relay = None;
        self.password_change_command = None;
        self.user_directory_command = None;
        self.rave_admins = String::new();
        self.first_admin.set(None);
        self.doveadm_api_url = None;
        self.doveadm_api_key = None;
        self.doveadm_api_key_file = None;
        // Never a converter; OFFICE_PREVIEW_CACHE_ONLY (previews pre-converted
        // into the cache by the seed) is let through.
        self.office_converter_url = None;
        self.office_cli_url = None;
        // OFFICE_EDITOR_URL is let through: the editors open the example
        // files read-only (the web says so and passes `readOnly` to the
        // bridge). The editors themselves cannot be trusted to keep it, so
        // the guard refuses every route that would store their bytes (new
        // versions, uploads, new documents, saves of attachments; see
        // `crate::demo`).
        self.webauthn_rp_id = None;
        self.webauthn_rp_origin = None;
        self.passkey_android_apps = None;
        self.rspamd_url = None;
        // Sending goes to the in-process sink (main.rs), never to SMTP; a
        // host is still needed for the send path, and `.invalid` never resolves.
        self.smtp_host = Some(DEMO_SMTP_HOST.to_string());
    }

    /// DEMO_MODE needs the demo login and an IMAP server, and only known values.
    pub fn check_demo(&self) -> Result<(), String> {
        let d = &self.demo;
        if !d.mode {
            return Ok(());
        }
        if d.user.as_deref().is_none_or(|u| u.trim().is_empty()) || d.password.as_deref().is_none_or(str::is_empty) {
            return Err("DEMO_MODE needs DEMO_USER and DEMO_PASSWORD".into());
        }
        if self.imap_host.is_none() {
            return Err("DEMO_MODE needs IMAP_HOST".into());
        }
        if !matches!(d.cookie_samesite.trim().to_ascii_lowercase().as_str(), "strict" | "lax" | "none") {
            return Err(format!("DEMO_COOKIE_SAMESITE must be strict, lax or none, not `{}`", d.cookie_samesite));
        }
        d.home_url()?;
        if let Some(problem) = crate::demo::chat_env_problem(|k| std::env::var(k).ok()) {
            return Err(problem);
        }
        crate::demo::DemoAccount::parse_list(&d.accounts)?;
        crate::demo::frame_ancestors(&d.frame_ancestors).map(|_| ())
    }
}

impl DemoConfig {
    /// `DEMO_HOME_URL` when set: an absolute http(s) URL, or an error.
    pub fn home_url(&self) -> Result<Option<String>, String> {
        let raw = self.home_url.trim();
        if raw.is_empty() {
            return Ok(None);
        }
        match url::Url::parse(raw) {
            Ok(u) if matches!(u.scheme(), "http" | "https") && u.host_str().is_some() => Ok(Some(u.to_string())),
            _ => Err(format!("DEMO_HOME_URL must be an http(s) URL, not `{raw}`")),
        }
    }
}

fn default_body_cache_days() -> String {
    "30".to_string()
}

fn default_body_cache_recent_open_days() -> u32 {
    14
}

fn default_body_cache_vacuum_hours() -> String {
    "2-5".to_string()
}

fn default_tika_max_bytes() -> u64 {
    20 * 1024 * 1024
}

fn default_office_preview_max_mb() -> u64 {
    25
}

fn default_office_preview_timeout_secs() -> u64 {
    60
}

fn default_office_preview_cache_mb() -> u64 {
    500
}

fn default_files_quota_mb() -> u64 {
    5 * 1024
}

fn default_files_max_upload_mb() -> u64 {
    2 * 1024
}

fn default_files_webdav_idle_days() -> u64 {
    90
}

fn default_office_preview_concurrency() -> usize {
    2
}

fn default_tika_min_image_bytes() -> u64 {
    30 * 1024
}

/// `OFFICE_EDITOR_URL`, checked: the URL the web app frames the editors'
/// bridge page from (no trailing slash), and its origin for the CSP's
/// `frame-src`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfficeEditor {
    pub url: String,
    pub origin: String,
}

impl AppConfig {
    /// The editors' place (`OFFICE_EDITOR_URL`), when it is a plain http(s)
    /// URL without user, query or fragment on another origin than Rave's
    /// (`WEBAUTHN_RP_ORIGIN`, when set); `None` otherwise (`load` logs why).
    /// Only with Files on.
    pub fn office_editor(&self) -> Option<OfficeEditor> {
        if !self.files_enabled {
            return None;
        }
        self.check_office_editor().ok().flatten()
    }

    /// `OFFICE_EDITOR_URL` checked: `Ok(None)` when unset, `Err` with the
    /// reason when it cannot be used. The editors run third-party code on
    /// untrusted documents, so they must never share Rave's origin (its
    /// cookies, storage and API with the user's session).
    fn check_office_editor(&self) -> Result<Option<OfficeEditor>, &'static str> {
        let Some(raw) = self.office_editor_url.as_deref().map(str::trim).filter(|u| !u.is_empty()) else { return Ok(None) };
        let u = match url::Url::parse(raw) {
            Ok(u) if matches!(u.scheme(), "http" | "https")
                && u.host_str().is_some()
                && u.username().is_empty()
                && u.password().is_none()
                && u.query().is_none()
                && u.fragment().is_none() => u,
            _ => return Err("OFFICE_EDITOR_URL is not a plain http(s) URL; the editors are off"),
        };
        let rave = self.webauthn_rp_origin.as_deref().and_then(|o| url::Url::parse(o.trim()).ok());
        if rave.is_some_and(|r| r.origin() == u.origin()) {
            return Err("OFFICE_EDITOR_URL is on Rave's own origin (WEBAUTHN_RP_ORIGIN); the editors must have an origin of their own (another host name), so they are off");
        }
        Ok(Some(OfficeEditor { url: u.as_str().trim_end_matches('/').to_string(), origin: u.origin().ascii_serialization() }))
    }

    /// `FILES_DIR` when set (not blank).
    pub fn files_dir(&self) -> Option<&str> {
        self.files_dir.as_deref().map(str::trim).filter(|d| !d.is_empty())
    }

    /// Public links to files (`FILES_ENABLED` and `FILES_PUBLIC_LINKS`).
    pub fn files_public_links_on(&self) -> bool {
        self.files_enabled && self.files_public_links && !self.demo.mode
    }

    /// Notes (`NOTES_ENABLED`), never in the demo: it has no notes to show
    /// and refuses every change a notebook makes.
    pub fn notebook_on(&self) -> bool {
        self.notes_enabled && !self.demo.mode
    }

    /// Sharing files with other users (`FILES_ENABLED` and `FILES_SHARING`).
    pub fn files_sharing_on(&self) -> bool {
        self.files_enabled && self.files_sharing && !self.demo.mode
    }

    /// At start, with `FILES_DIR` set: it must be an absolute path that is
    /// neither `DATA_DIR` nor inside it (the point is another place) nor
    /// inside or around what Rave serves (`STATIC_DIR`); checked with Files
    /// off too (deleting or exporting a user still reaches it). With Files
    /// on, when it is there, it must be a directory Rave can write to. An
    /// error stops the server: Files would otherwise write where nobody
    /// expects it. It is never made here: a missing `FILES_DIR` (the share
    /// not mounted) or one that is not this `DATA_DIR`'s
    /// (`files::marker`) is logged, and Files refused until that is fixed.
    pub fn check_files_dir(&self) -> Result<(), String> {
        let Some(dir) = self.files_dir() else { return Ok(()) };
        let path = std::path::Path::new(dir);
        if !path.is_absolute() {
            return Err(format!("FILES_DIR must be an absolute path, not {dir}"));
        }
        let canon = |p: &std::path::Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let inside = |a: &std::path::Path, b: &std::path::Path| a.starts_with(b);
        // Compared as given and resolved (symlinks, `..`), the parent for a
        // FILES_DIR that is not there.
        let resolved = match path.parent() {
            Some(parent) if !path.exists() => canon(parent).join(path.file_name().unwrap_or_default()),
            _ => canon(path),
        };
        let data = canon(std::path::Path::new(&self.data_dir));
        if inside(&resolved, &data) || inside(path, std::path::Path::new(&self.data_dir)) {
            return Err(format!("FILES_DIR ({dir}) must not be DATA_DIR or inside it; unset it to keep the files in DATA_DIR"));
        }
        if inside(&data, &resolved) {
            return Err(format!("FILES_DIR ({dir}) must not contain DATA_DIR ({})", self.data_dir));
        }
        let served = canon(std::path::Path::new(&self.static_dir));
        if inside(&resolved, &served) || inside(&served, &resolved) {
            return Err(format!("FILES_DIR ({dir}) must not be inside or around STATIC_DIR, which Rave serves"));
        }
        if !self.files_enabled {
            tracing::warn!(files_dir = dir, "FILES_DIR is set but Files is off (FILES_ENABLED); it is only used to delete or export users' files");
            return Ok(());
        }
        if std::fs::symlink_metadata(path).is_err() {
            // Not made: an empty folder in place of an unmounted share
            // would take the uploads on the wrong disk.
            tracing::error!(files_dir = dir, "FILES_DIR is not there (is the share mounted?); Files is refused until it is. It is not made by Rave");
            return Ok(());
        }
        if !path.is_dir() {
            return Err(format!("FILES_DIR ({dir}) is not a directory"));
        }
        // Writable: a file made and removed again.
        let probe = path.join(format!(".rave-write-test-{}", std::process::id()));
        std::fs::write(&probe, b"").map_err(|e| format!("FILES_DIR ({dir}) is not writable for Rave: {e}"))?;
        let _ = std::fs::remove_file(&probe);
        // This DATA_DIR's, or made so on first use; otherwise logged and
        // Files refused (`files::check_placement`).
        if let Err(p) = crate::files::marker::adopt(std::path::Path::new(&self.data_dir), path) {
            tracing::error!("{}", p.log_message());
        }
        Ok(())
    }

    /// At start: an `OFFICE_EDITOR_URL` that cannot be used is logged once
    /// and dropped, so the editors are off.
    fn settle_office_editor(&mut self) {
        if let Err(why) = self.check_office_editor() {
            tracing::error!("{why}");
            self.office_editor_url = None;
        }
    }
}

fn default_ocr_concurrency() -> usize {
    1
}

fn default_ocr_timeout_secs() -> u64 {
    60
}

fn default_ocr_memory_mb() -> u64 {
    1024
}

fn default_ocr_max_pages() -> u32 {
    20
}

impl AppConfig {
    /// `EXTRACT_MAX_BYTES`, or `TIKA_MAX_BYTES`.
    pub fn extract_max_bytes(&self) -> u64 {
        self.extract_max_bytes.unwrap_or(self.tika_max_bytes)
    }

    /// `TIKA_TIMEOUT_SECS`, or its default: 30 s, 60 s with `TIKA_OCR`.
    pub fn tika_timeout(&self) -> u64 {
        self.tika_timeout_secs.unwrap_or(if self.tika_ocr { 60 } else { 30 }).max(1)
    }
}

fn default_server_search() -> String {
    "auto".to_string()
}

/// `SERVER_SEARCH`: when search asks the IMAP server for body matches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerSearchMode {
    /// Until Rave's own index covers the mailbox.
    Auto,
    Always,
    Off,
}

impl AppConfig {
    pub fn server_search_mode(&self) -> ServerSearchMode {
        match self.server_search.trim().to_ascii_lowercase().as_str() {
            "always" | "on" | "true" => ServerSearchMode::Always,
            "off" | "never" | "false" => ServerSearchMode::Off,
            _ => ServerSearchMode::Auto,
        }
    }
}

/// A list like "993,143" stays text, but a single port ("3143") comes from
/// the environment as a number.
fn string_or_number<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Either {
        S(String),
        N(u64),
    }
    Ok(match Either::deserialize(d)? {
        Either::S(s) => s,
        Either::N(n) => n.to_string(),
    })
}

/// A string setting that may also be `true`/`false`: figment reads those env
/// values as booleans, so `COOKIE_SECURE=false` would not fit a `String`.
fn string_or_bool<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Either {
        S(String),
        B(bool),
    }
    Ok(match Either::deserialize(d)? {
        Either::S(s) => s,
        Either::B(b) => b.to_string(),
    })
}

fn default_fetch_allowed_ports() -> String {
    "993,143".to_string()
}

/// A comma-separated port list ("993,143"); entries that are not ports are skipped.
pub fn parse_ports(list: &str) -> Vec<u16> {
    list.split(',').filter_map(|p| p.trim().parse().ok()).collect()
}

/// `FETCH_SMTP_ALLOWED_PORTS`: the ports identities may send through (another
/// account's or a custom SMTP server). Read on its own at startup (see
/// [`FetchSmtpConfig::load`]) and kept in `smtp::identity`.
#[derive(Debug, Deserialize)]
pub struct FetchSmtpConfig {
    #[serde(default = "default_fetch_smtp_allowed_ports", deserialize_with = "string_or_number")]
    pub fetch_smtp_allowed_ports: String,
}

impl FetchSmtpConfig {
    #[allow(clippy::result_large_err)]
    pub fn load() -> Result<Self, figment::Error> {
        Figment::new().merge(Env::raw()).extract()
    }

    pub fn allowed_ports(&self) -> Vec<u16> {
        parse_ports(&self.fetch_smtp_allowed_ports)
    }
}

fn default_fetch_smtp_allowed_ports() -> String {
    "465,587,2525".to_string()
}

fn default_fetch_max_message_mb() -> u32 {
    50
}

fn default_fetch_max_parallel_downloads() -> u32 {
    4
}

fn default_fetch_max_accounts() -> u32 {
    10
}

fn default_fetch_import_daily_mb() -> u32 {
    2048
}

fn default_lmtp_port() -> u16 {
    24
}

fn default_lmtp_recipient() -> String {
    "{login}".to_string()
}

fn default_pgp_enabled() -> bool {
    true
}

fn default_push_subject() -> String {
    "https://github.com/henrikekblad/rav".to_string()
}

fn default_image_prefetch_days() -> u32 {
    14
}

fn default_sieve_port() -> u16 {
    4190
}

fn default_allow_custom_mail_servers() -> bool {
    false
}

fn default_host() -> String {
    "0.0.0.0".to_string()
}

fn default_port() -> u16 {
    3001
}

fn default_imap_port() -> u16 {
    993
}

fn default_smtp_port() -> u16 {
    587
}

fn default_tls_enabled() -> bool {
    true
}

fn default_data_dir() -> String {
    "/data".to_string()
}

fn default_session_timeout_hours() -> u64 {
    24
}

fn default_static_dir() -> String {
    "./static".to_string()
}

fn default_environment() -> String {
    "development".to_string()
}

fn default_db_pool_max_connections_per_user() -> u32 {
    4
}

fn default_db_pool_idle_timeout_secs() -> u64 {
    600
}

fn default_db_pool_max_users() -> usize {
    500
}

fn default_password_min_length() -> usize {
    8
}

fn default_password_change_timeout_secs() -> u64 {
    10
}

impl AppConfig {
    /// Load configuration by layering serde defaults with environment variables.
    ///
    /// Environment variables are read without a prefix and mapped directly to
    /// struct fields via case-insensitive matching (e.g. `IMAP_HOST` → `imap_host`).
    #[allow(clippy::result_large_err)]
    pub fn load() -> Result<Self, figment::Error> {
        let mut config: Self = Figment::new()
            .merge(Env::raw())
            .extract()?;
        config.demo = Figment::new().merge(Env::prefixed("DEMO_")).extract()?;
        config.apply_demo_mode();
        config.settle_office_editor();
        Ok(config)
    }

    /// Whether `login` is named in RAVE_ADMINS or, while RAVE_ADMINS is
    /// empty, is the administrator made on the first-run page. Read on every
    /// request, never kept in a session.
    pub fn is_admin(&self, login: &str) -> bool {
        let login = login.trim().to_lowercase();
        if login.is_empty() {
            return false;
        }
        if self.has_rave_admins() {
            return self.rave_admins.split(',').any(|a| a.trim().to_lowercase() == login);
        }
        self.first_admin.get().is_some_and(|a| a == login)
    }

    /// Whether RAVE_ADMINS names anyone.
    pub fn has_rave_admins(&self) -> bool {
        self.rave_admins.split(',').any(|a| !a.trim().is_empty())
    }

    /// COOKIE_SECURE; anything unknown is `true` (and stops the server at
    /// start, see [`AppConfig::check_cookie_secure`]).
    pub fn cookie_secure_mode(&self) -> CookieSecure {
        match self.cookie_secure.trim().to_ascii_lowercase().as_str() {
            "auto" | "" => CookieSecure::Auto,
            "false" => CookieSecure::Never,
            _ => CookieSecure::Always,
        }
    }

    pub fn check_cookie_secure(&self) -> Result<(), String> {
        match self.cookie_secure.trim().to_ascii_lowercase().as_str() {
            "auto" | "" | "true" | "false" => Ok(()),
            other => Err(format!("COOKIE_SECURE must be `auto`, `true` or `false`, not `{other}`")),
        }
    }

    /// WEBAUTHN_RP_ORIGIN (the address people open Rave on) is https: with
    /// COOKIE_SECURE=auto, every cookie is Secure.
    pub fn public_origin_is_https(&self) -> bool {
        self.webauthn_rp_origin.as_deref().is_some_and(|o| o.trim().get(..8).is_some_and(|p| p.eq_ignore_ascii_case("https://")))
    }

    /// Whether the IMAP server `host`:`port` (with TLS or not) is the
    /// configured one: IMAP_HOST (compared without case), IMAP_PORT and
    /// TLS_ENABLED, all three. Another port on the same host may be another
    /// server run by someone else. Only sessions there may administer, and
    /// only logins there share a data directory with the login's other
    /// spellings (`users::login_case`).
    pub fn is_configured_server(&self, host: &str, port: u16, tls: bool) -> bool {
        self.imap_host.as_deref().is_some_and(|h| h.trim().eq_ignore_ascii_case(host.trim()))
            && port == self.imap_port
            && tls == self.tls_enabled
    }

    /// A user directory (USER_DIRECTORY_COMMAND) names the people who may
    /// sign in to the configured server; custom mail servers would let
    /// anyone else in, so the two together stop Rave at start.
    pub fn check_custom_servers(&self) -> Result<(), String> {
        if self.allow_custom_mail_servers && self.user_directory_command.is_some() {
            return Err("ALLOW_CUSTOM_MAIL_SERVERS=true cannot be combined with USER_DIRECTORY_COMMAND: \
                        set ALLOW_CUSTOM_MAIL_SERVERS=false"
                .to_string());
        }
        Ok(())
    }

    /// LOGIN_CASE=lower (see `login_case`). Checked at start by
    /// [`AppConfig::check_login_case`].
    pub fn lower_logins(&self) -> bool {
        self.login_case.trim().eq_ignore_ascii_case("lower")
    }

    /// An unknown LOGIN_CASE stops the server: a typo silently meaning
    /// `exact` would split people's data again.
    pub fn check_login_case(&self) -> Result<(), String> {
        match self.login_case.trim().to_ascii_lowercase().as_str() {
            "exact" | "lower" => Ok(()),
            other => Err(format!("LOGIN_CASE must be `exact` or `lower`, not `{other}`")),
        }
    }

    /// The login as Rave keys the person by it: lower case with
    /// LOGIN_CASE=lower, else as typed. Never what is sent to the mail server.
    pub fn login_key(&self, login: &str) -> String {
        if self.lower_logins() { login.to_lowercase() } else { login.to_string() }
    }

    /// The person's data directory name under DATA_DIR: the hash of
    /// [`AppConfig::login_key`].
    pub fn user_hash(&self, login: &str) -> String {
        crate::auth::user_data::hash_email(&self.login_key(login))
    }

    /// The helper that changes a user's own password: PASSWORD_CHANGE_COMMAND,
    /// else the user directory helper (it takes the same input).
    pub fn password_helper(&self) -> Option<&str> {
        self.password_change_command.as_deref().or(self.user_directory_command.as_deref())
    }
}

fn default_true() -> bool {
    true
}

fn default_user_delete_grace_days() -> u32 {
    30
}

fn default_login_case() -> String {
    "exact".to_string()
}

fn default_cookie_secure() -> String {
    "auto".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_values_load_correctly() {
        // With no env vars set, all defaults should apply.
        // We use figment with no providers (only serde defaults).
        let config: AppConfig = Figment::new().extract().expect("defaults should load");

        assert_eq!(config.host, "0.0.0.0");
        assert_eq!(config.port, 3001);
        assert!(config.imap_host.is_none());
        assert_eq!(config.imap_port, 993);
        assert!(config.smtp_host.is_none());
        assert_eq!(config.smtp_port, 587);
        assert!(config.tls_enabled);
        assert_eq!(config.data_dir, "/data");
        assert_eq!(config.session_timeout_hours, 24);
        assert_eq!(config.static_dir, "./static");
        assert_eq!(config.environment, "development");
        assert!(!config.allow_custom_mail_servers, "off unless turned on");
        assert!(config.csp_enabled);
        assert!(!config.mcp_oauth_enabled, "OAuth for agents is off unless turned on (beta)");
        assert_eq!(config.db_pool_max_connections_per_user, 4);
        assert_eq!(config.db_pool_idle_timeout_secs, 600);
        assert_eq!(config.db_pool_max_users, 500);
        assert!(config.password_change_command.is_none());
        assert_eq!(config.password_min_length, 8);
        assert_eq!(config.password_change_timeout_secs, 10);
        assert!(config.fetch_accounts_enabled);
        assert_eq!((config.fetch_max_message_mb, config.fetch_max_accounts, config.fetch_max_parallel_downloads), (50, 10, 4));
        assert_eq!(config.fetch_allowed_ports, "993,143");
        assert_eq!(config.fetch_import_daily_mb, 2048);
        assert!(!config.fetch_allow_private_hosts);
        assert!(!config.fetch_allow_plain_imap);
        assert!(config.lmtp_host.is_none());
        assert_eq!(config.lmtp_port, 24);
        assert_eq!(config.lmtp_recipient, "{login}");
        assert!(config.tika_url.is_none());
        assert_eq!(config.tika_max_bytes, 20 * 1024 * 1024);
        assert_eq!(config.tika_timeout(), 30);
        assert!(!config.tika_ocr);
        assert_eq!((config.tika_min_image_bytes, config.tika_generation), (30 * 1024, 0));
        assert!(config.office_converter_url.is_none());
        assert_eq!((config.office_preview_max_mb, config.office_preview_timeout_secs), (25, 60));
        assert_eq!((config.office_preview_cache_mb, config.office_preview_concurrency), (500, 2));
        assert!(!config.office_preview_cache_only);
        assert_eq!(config.server_search_mode(), ServerSearchMode::Auto);
        assert_eq!((config.body_cache_days.as_str(), config.body_cache_recent_open_days), ("30", 14));
        assert_eq!(config.body_cache_vacuum_hours, "2-5");
        assert!(config.rave_admin_require_2fa);
        assert_eq!(config.user_delete_grace_days, 30);
        assert!(config.doveadm_api_url.is_none());
        assert!(!config.files_public_links, "public links are off unless an administrator turns them on");
        assert!(config.files_sharing, "sharing between users is on with Files");
        assert!(!config.lower_logins() && config.check_login_case().is_ok());
    }

    #[test]
    fn tika_timeout_defaults_to_60_with_ocr() {
        let plain: AppConfig = Figment::new().extract().unwrap();
        assert_eq!(plain.tika_timeout(), 30);
        let ocr: AppConfig = Figment::new().merge(("tika_ocr", true)).extract().unwrap();
        assert_eq!(ocr.tika_timeout(), 60);
        let set: AppConfig = Figment::new().merge(("tika_ocr", true)).merge(("tika_timeout_secs", 90)).extract().unwrap();
        assert_eq!(set.tika_timeout(), 90);
        let zero: AppConfig = Figment::new().merge(("tika_timeout_secs", 0)).extract().unwrap();
        assert_eq!(zero.tika_timeout(), 1);
    }

    #[test]
    fn login_case_modes() {
        let exact: AppConfig = Figment::new().extract().unwrap();
        assert_eq!(exact.login_key("Anna@Example.com"), "Anna@Example.com");
        assert_ne!(exact.user_hash("Anna@example.com"), exact.user_hash("anna@example.com"));
        assert_eq!(exact.user_hash("Anna@example.com"), crate::auth::user_data::hash_email("Anna@example.com"));

        let lower: AppConfig = Figment::new().merge(("login_case", "LOWER")).extract().unwrap();
        assert!(lower.lower_logins() && lower.check_login_case().is_ok());
        assert_eq!(lower.login_key("Anna@Example.com"), "anna@example.com");
        assert_eq!(lower.user_hash("Anna@example.com"), lower.user_hash("anna@example.com"));
        assert_eq!(lower.user_hash("ANNA@example.com"), crate::auth::user_data::hash_email("anna@example.com"));

        let typo: AppConfig = Figment::new().merge(("login_case", "lowercase")).extract().unwrap();
        assert!(typo.check_login_case().is_err());
        let off: AppConfig = Figment::new().merge(("rave_admin_require_2fa", false)).extract().unwrap();
        assert!(!off.rave_admin_require_2fa);
    }

    #[test]
    fn administrators_and_password_helper() {
        let config: AppConfig = Figment::new().extract().unwrap();
        assert!(!config.is_admin("anna@example.com") && !config.is_admin(""));
        assert!(config.user_directory_command.is_none() && config.password_helper().is_none());

        let config: AppConfig = Figment::new()
            .merge(("rave_admins", " Anna@example.com ,bob@example.com,"))
            .merge(("user_directory_command", "/usr/local/bin/dir passwd-file /etc/passwd"))
            .extract()
            .unwrap();
        assert!(config.is_admin("anna@example.com") && config.is_admin("BOB@example.com"));
        assert!(!config.is_admin("carol@example.com") && !config.is_admin(" "));
        assert_eq!(config.password_helper(), Some("/usr/local/bin/dir passwd-file /etc/passwd"));
        assert!(config.check_custom_servers().is_ok(), "custom servers are off by default");
    }

    #[test]
    fn custom_servers_and_a_user_directory_do_not_go_together() {
        let config: AppConfig = Figment::new()
            .merge(("allow_custom_mail_servers", true))
            .merge(("user_directory_command", "/bin/dir"))
            .extract()
            .unwrap();
        assert!(config.check_custom_servers().is_err());
        let config: AppConfig = Figment::new().merge(("allow_custom_mail_servers", true)).extract().unwrap();
        assert!(config.check_custom_servers().is_ok());
        let config: AppConfig = Figment::new().merge(("imap_host", "IMAP.example.com ")).extract().unwrap();
        // The defaults: port 993 with TLS.
        assert!(config.is_configured_server("imap.example.com", 993, true));
        assert!(!config.is_configured_server("imap.example.org", 993, true));
        // The same host on another port, or without TLS, is another server.
        assert!(!config.is_configured_server("imap.example.com", 1993, true));
        assert!(!config.is_configured_server("imap.example.com", 993, false));
    }

    #[test]
    fn demo_mode_switches_off_what_reaches_out_and_needs_its_login() {
        let mut config: AppConfig = Figment::new()
            .merge(("imap_host", "dovecot"))
            .merge(("google_client_id", "id"))
            .merge(("native_push_relay", "https://push.example.com"))
            .merge(("user_directory_command", "/bin/dir"))
            .extract()
            .unwrap();
        config.apply_demo_mode();
        assert!(config.fetch_accounts_enabled && config.google_client_id.is_some(), "nothing changes outside the demo");
        config.demo = Figment::new().merge(("mode", true)).extract().unwrap();
        assert_eq!((config.demo.max_body_kb, config.demo.sends_per_hour, config.demo.cookie_samesite.as_str()), (32, 20, "strict"));
        config.apply_demo_mode();
        assert!(!config.fetch_accounts_enabled && !config.identity_smtp_enabled && !config.pgp_enabled && !config.image_proxy_enabled);
        assert!(!config.avatars_enabled, "sender images reach out");
        assert!(config.google_client_id.is_none() && config.native_push_relay.is_none() && config.user_directory_command.is_none());
        assert_eq!(config.smtp_host.as_deref(), Some(DEMO_SMTP_HOST));
        assert!(config.check_demo().unwrap_err().contains("DEMO_USER"));
        config.demo.user = Some("alex@example.com".into());
        config.demo.password = Some("demo".into());
        assert!(config.check_demo().is_ok());
        config.demo.accounts = "Gmail|alex@gmail.example".into();
        assert!(config.check_demo().unwrap_err().contains("DEMO_ACCOUNTS"));
        config.demo.accounts = "Gmail|alex@gmail.example|google|imap.gmail.example".into();
        assert!(config.check_demo().is_ok());
        config.demo.frame_ancestors = "https://*.example.com".into();
        assert!(config.check_demo().is_err());
        config.demo.frame_ancestors = "https://docs.example.com".into();
        config.demo.cookie_samesite = "sometimes".into();
        assert!(config.check_demo().is_err());
        config.demo.cookie_samesite = "strict".into();
        assert_eq!(config.demo.home_url(), Ok(None));
        config.demo.home_url = " https://rave.example.com ".into();
        assert!(config.check_demo().is_ok());
        assert_eq!(config.demo.home_url(), Ok(Some("https://rave.example.com/".into())));
        for bad in ["javascript:alert(1)", "rave.example.com", "ftp://rave.example.com/", "https://"] {
            config.demo.home_url = bad.into();
            assert!(config.check_demo().is_err(), "{bad}");
        }
    }

    #[test]
    fn cookie_secure_accepts_booleans_from_the_environment() {
        // Env::raw() turns "false"/"true" into booleans; Rave used to fail to start on them.
        for (value, mode) in [("false", CookieSecure::Never), ("true", CookieSecure::Always), ("auto", CookieSecure::Auto)] {
            let config: AppConfig = Figment::new().merge(("cookie_secure", value)).extract().unwrap();
            assert_eq!(config.cookie_secure_mode(), mode, "{value}");
        }
        let config: AppConfig = Figment::new().merge(("cookie_secure", false)).extract().unwrap();
        assert_eq!(config.cookie_secure_mode(), CookieSecure::Never);
        let config: AppConfig = Figment::new().merge(("cookie_secure", true)).extract().unwrap();
        assert_eq!(config.cookie_secure_mode(), CookieSecure::Always);
    }

    #[test]
    fn server_search_modes() {
        for (value, mode) in [("auto", ServerSearchMode::Auto), ("ALWAYS", ServerSearchMode::Always), ("off", ServerSearchMode::Off), ("junk", ServerSearchMode::Auto)] {
            let config: AppConfig = Figment::new().merge(("server_search", value)).extract().unwrap();
            assert_eq!(config.server_search_mode(), mode, "{value}");
        }
    }

    #[test]
    fn env_var_overrides_work() {
        // Simulate env overrides via figment's tuple provider
        // to verify all fields are overridable.
        let config: AppConfig = Figment::new()
            .merge(("host", "127.0.0.1"))
            .merge(("port", 8080u16))
            .merge(("imap_host", "mail.example.com"))
            .merge(("imap_port", 143u16))
            .merge(("smtp_host", "smtp.example.com"))
            .merge(("smtp_port", 465u16))
            .merge(("tls_enabled", false))
            .merge(("data_dir", "/var/rav"))
            .merge(("session_timeout_hours", 48u64))
            .merge(("static_dir", "/srv/static"))
            .merge(("environment", "production"))
            .merge(("allow_custom_mail_servers", false))
            .merge(("db_pool_max_connections_per_user", 8u32))
            .merge(("db_pool_idle_timeout_secs", 120u64))
            .merge(("db_pool_max_users", 50usize))
            .merge(("fetch_allowed_ports", 3143u16))
            .extract()
            .expect("overrides should load");

        assert_eq!(config.host, "127.0.0.1");
        assert_eq!(config.port, 8080);
        assert_eq!(config.imap_host.as_deref(), Some("mail.example.com"));
        assert_eq!(config.imap_port, 143);
        assert_eq!(config.smtp_host.as_deref(), Some("smtp.example.com"));
        assert_eq!(config.smtp_port, 465);
        assert!(!config.tls_enabled);
        assert_eq!(config.data_dir, "/var/rav");
        assert_eq!(config.session_timeout_hours, 48);
        assert_eq!(config.static_dir, "/srv/static");
        assert_eq!(config.environment, "production");
        assert!(!config.allow_custom_mail_servers);
        assert_eq!(config.db_pool_max_connections_per_user, 8);
        assert_eq!(config.db_pool_idle_timeout_secs, 120);
        assert_eq!(config.db_pool_max_users, 50);
        assert_eq!(config.fetch_allowed_ports, "3143", "a single port is read as a number");
    }

    #[test]
    fn port_lists_and_the_smtp_ports() {
        assert_eq!(parse_ports("993, 143,1143"), vec![993, 143, 1143]);
        assert_eq!(parse_ports("587,,x,70000, 1025"), vec![587, 1025], "junk is skipped");
        assert!(parse_ports("").is_empty());

        let default: FetchSmtpConfig = Figment::new().extract().unwrap();
        assert_eq!(default.allowed_ports(), vec![465, 587, 2525]);
        let list: FetchSmtpConfig = Figment::new().merge(("fetch_smtp_allowed_ports", "465,587,1025")).extract().unwrap();
        assert_eq!(list.allowed_ports(), vec![465, 587, 1025]);
        let one: FetchSmtpConfig = Figment::new().merge(("fetch_smtp_allowed_ports", 1025u16)).extract().unwrap();
        assert_eq!(one.allowed_ports(), vec![1025], "a single port is read as a number");
    }

    #[test]
    fn real_env_vars_override_multi_word_fields() {
        // Verify that actual environment variables with underscores
        // (e.g. IMAP_HOST) correctly map to struct fields (imap_host).
        // SAFETY: This test runs single-threaded (--test-threads=1)
        // and cleans up env vars after use.
        unsafe {
            std::env::set_var("IMAP_HOST", "test-imap.example.com");
            std::env::set_var("DATA_DIR", "/tmp/rav-test");
        }

        let config = AppConfig::load().expect("load with env vars should succeed");

        assert_eq!(config.imap_host.as_deref(), Some("test-imap.example.com"));
        assert_eq!(config.data_dir, "/tmp/rav-test");

        // Clean up
        unsafe {
            std::env::remove_var("IMAP_HOST");
            std::env::remove_var("DATA_DIR");
        }
    }

    #[test]
    fn files_dir_is_checked_at_start_and_never_made() {
        let tmp = tempfile::tempdir().unwrap();
        let mut config: AppConfig = figment::Figment::new().extract().unwrap();
        config.data_dir = tmp.path().join("data").to_string_lossy().into_owned();
        config.static_dir = tmp.path().join("static").to_string_lossy().into_owned();
        std::fs::create_dir_all(&config.data_dir).unwrap();
        std::fs::create_dir_all(&config.static_dir).unwrap();
        assert_eq!(config.files_dir(), None);
        assert!(config.check_files_dir().is_ok(), "unset: nothing to check");
        config.files_dir = Some("  ".into());
        assert_eq!(config.files_dir(), None, "blank is unset");

        let files = tmp.path().join("share/files");
        config.files_dir = Some(files.to_string_lossy().into_owned());
        // Files off: the path is still checked (users are deleted there), nothing else.
        assert!(config.check_files_dir().is_ok());
        config.files_dir = Some(format!("{}/files", config.data_dir));
        assert!(config.check_files_dir().is_err(), "with Files off too");
        config.files_dir = Some(files.to_string_lossy().into_owned());
        config.files_enabled = true;
        // Not there (the share not mounted): Rave starts, Files is refused, nothing is made.
        std::fs::create_dir_all(tmp.path().join("share")).unwrap();
        config.check_files_dir().unwrap();
        assert!(!files.exists(), "never made");
        std::fs::create_dir(&files).unwrap();
        config.check_files_dir().unwrap();
        assert!(crate::files::marker::files_dir_marked(&files), "first use: made this DATA_DIR's");
        assert!(crate::files::marker::data_dir_marked(std::path::Path::new(&config.data_dir)));
        let names: Vec<_> = std::fs::read_dir(&files).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(names, [std::ffi::OsString::from(crate::files::marker::IN_FILES_DIR)], "the write test leaves nothing");

        for bad in [
            "relative/files".to_string(),
            config.data_dir.clone(),
            format!("{}/files", config.data_dir),
            tmp.path().to_string_lossy().into_owned(),
            format!("{}/files", config.static_dir),
        ] {
            config.files_dir = Some(bad.clone());
            assert!(config.check_files_dir().is_err(), "{bad}");
        }
        let plain = tmp.path().join("a-file");
        std::fs::write(&plain, b"x").unwrap();
        config.files_dir = Some(plain.to_string_lossy().into_owned());
        assert!(config.check_files_dir().unwrap_err().contains("not a directory"));
    }

    #[test]
    fn the_office_editor_url_must_be_a_plain_http_url() {
        let mut config: AppConfig = figment::Figment::new().extract().unwrap();
        config.office_editor_url = Some("https://office.example.com/".into());
        assert_eq!(config.office_editor(), None, "only with Files on");
        config.files_enabled = true;
        let e = config.office_editor().unwrap();
        assert_eq!((e.url.as_str(), e.origin.as_str()), ("https://office.example.com", "https://office.example.com"));
        config.office_editor_url = Some(" http://10.0.0.5:3104/editors/ ".into());
        let e = config.office_editor().unwrap();
        assert_eq!((e.url.as_str(), e.origin.as_str()), ("http://10.0.0.5:3104/editors", "http://10.0.0.5:3104"));
        for bad in ["ftp://office.example.com", "https://u:p@office.example.com", "https://office.example.com/?x=1", "https://office.example.com/#a", "not a url", "  "] {
            config.office_editor_url = Some(bad.into());
            assert_eq!(config.office_editor(), None, "{bad}");
        }
        // Never on Rave's own origin: third-party code on untrusted documents
        // would run with Rave's cookies and storage.
        config.webauthn_rp_origin = Some("https://mail.example.com".into());
        for same in ["https://mail.example.com/editors/", "https://mail.example.com:443/office"] {
            config.office_editor_url = Some(same.into());
            assert_eq!(config.office_editor(), None, "{same}");
            config.settle_office_editor();
            assert_eq!(config.office_editor_url, None, "dropped at start: {same}");
        }
        config.office_editor_url = Some("https://mail.example.com:8443".into());
        assert!(config.office_editor().is_some(), "another port is another origin");
        config.office_editor_url = Some("https://office.example.com".into());
        config.settle_office_editor();
        assert!(config.office_editor().is_some());
        // In the demo too (read-only: the guard refuses every save).
        config.office_editor_url = Some("https://office.demo.example.com".into());
        config.demo.mode = true;
        config.demo.user = Some("demo".into());
        config.apply_demo_mode();
        assert_eq!(config.office_editor().map(|e| e.origin), Some("https://office.demo.example.com".to_string()));
    }
}
