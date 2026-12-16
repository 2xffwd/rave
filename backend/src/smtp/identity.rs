//! Sending through another server, per identity (Settings → Identities →
//! Send through):
//!
//! - **Default**: Rave's configured SMTP server with the user's own login (no
//!   row in `identity_smtp`).
//! - **A connected account** (Other accounts): its login, the app password or
//!   the OAuth token (SASL XOAUTH2), which Google, Microsoft, iCloud and Yahoo
//!   take for SMTP as for IMAP. Host and port are stored on the identity
//!   (filled in from the autoconfig lookup, editable).
//! - **A custom server** (e.g. a Mailgun relay): host, port, implicit TLS (465)
//!   or STARTTLS (587), username and password. The password is stored
//!   AES-256-GCM encrypted with the server key `data_dir/identity_smtp.key`
//!   and never sent back to the browser.
//!
//! Every send path (send now, undo send and scheduled send through the outbox
//! worker, replies and forwards) goes through `routes::send::perform_send`,
//! which asks `credentials` for the transport of the From identity. The copy
//! in Sent is saved here as before; Gmail and Outlook also keep their own copy
//! in the account's Sent folder.
//!
//! Only the ports in `FETCH_SMTP_ALLOWED_PORTS` (465, 587 and 2525 by
//! default) are used, the TLS certificate is checked against the system roots
//! (plus `TLS_CA_CERT_PATH` when set, see `crate::extra_ca`), and (unless
//! `FETCH_ALLOW_PRIVATE_HOSTS`) hosts on private networks are refused. `IDENTITY_SMTP_ENABLED=false` turns the
//! feature off (identities then send through the default server).

use std::sync::OnceLock;

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::types::SmtpCredentials;
use crate::error::AppError;
use crate::secret_box::SecretBox;

/// Ports an identity may send through unless `FETCH_SMTP_ALLOWED_PORTS` says otherwise.
pub const DEFAULT_ALLOWED_PORTS: [u16; 3] = [465, 587, 2525];

static ALLOWED_PORTS: OnceLock<Vec<u16>> = OnceLock::new();

/// Set the ports from `FETCH_SMTP_ALLOWED_PORTS` once at startup.
pub fn set_allowed_ports(ports: Vec<u16>) {
    let _ = ALLOWED_PORTS.set(ports);
}

/// The ports an identity may send through.
pub fn allowed_ports() -> &'static [u16] {
    ALLOWED_PORTS.get().map(Vec::as_slice).unwrap_or(&DEFAULT_ALLOWED_PORTS)
}

/// Error codes (translated in the frontend, `errors.server`).
pub mod codes {
    pub const DISABLED: &str = "IDENTITY_SMTP_DISABLED";
    /// A field is missing or wrong; `detail` names it.
    pub const INVALID: &str = "IDENTITY_SMTP_INVALID";
    /// The identity sends through an account that was removed.
    pub const ACCOUNT_MISSING: &str = "IDENTITY_SMTP_ACCOUNT_MISSING";
    /// `detail` has the port.
    pub const PORT_NOT_ALLOWED: &str = "IDENTITY_SMTP_PORT_NOT_ALLOWED";
    pub const HOST_NOT_ALLOWED: &str = "IDENTITY_SMTP_HOST_NOT_ALLOWED";
    /// A connected account's login only goes to that account's own SMTP
    /// server (its provider's, or one in the same domain as its IMAP server).
    pub const HOST_MISMATCH: &str = "IDENTITY_SMTP_HOST_MISMATCH";
    /// The server or login changed: the stored password must be typed again.
    pub const PASSWORD_REQUIRED: &str = "IDENTITY_SMTP_PASSWORD_REQUIRED";
}

static SECRETS: OnceLock<SecretBox> = OnceLock::new();

/// Load (or create) the server key for custom SMTP passwords; the key used is
/// derived from it for this purpose (see `crate::secret_box`).
pub fn init(data_dir: &str) -> Result<(), String> {
    let key = crate::link_proxy::load_or_create_key_file(data_dir, "identity_smtp.key")?;
    let _ = SECRETS.set(SecretBox::derive(&key, "identity-smtp-secret", true));
    Ok(())
}

fn secrets() -> Option<&'static SecretBox> {
    #[cfg(test)]
    return Some(SECRETS.get_or_init(|| SecretBox::derive(&[9u8; 32], "identity-smtp-secret", true)));
    #[cfg(not(test))]
    SECRETS.get()
}

fn aad(user_hash: &str, identity_id: i64) -> String {
    format!("identity-smtp|{user_hash}|{identity_id}")
}

/// Seal an identity's SMTP password, bound to the user and identity.
pub fn seal(user_hash: &str, identity_id: i64, plain: &[u8]) -> Result<Vec<u8>, String> {
    Ok(secrets().ok_or("identity SMTP key not loaded")?.seal(&aad(user_hash, identity_id), plain))
}

/// Open it: the password, and whether it was stored in the old form.
pub fn open(user_hash: &str, identity_id: i64, sealed: &[u8]) -> Option<(Vec<u8>, bool)> {
    secrets()?.open(&aad(user_hash, identity_id), sealed)
}

/// How an identity sends, as stored.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub identity_id: i64,
    /// "account" or "custom".
    pub mode: String,
    pub account_id: Option<i64>,
    pub host: String,
    pub port: u16,
    /// "tls" or "starttls".
    pub security: String,
    pub username: String,
    pub password_enc: Option<Vec<u8>>,
}

/// What the browser sees: no password.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct View {
    pub mode: String,
    pub account_id: Option<i64>,
    pub host: String,
    pub port: u16,
    pub security: String,
    pub username: String,
    pub has_password: bool,
}

impl From<&Settings> for View {
    fn from(s: &Settings) -> Self {
        View {
            mode: s.mode.clone(),
            account_id: s.account_id,
            host: s.host.clone(),
            port: s.port,
            security: s.security.clone(),
            username: s.username.clone(),
            has_password: s.password_enc.is_some(),
        }
    }
}

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Settings> {
    Ok(Settings {
        identity_id: r.get(0)?,
        mode: r.get(1)?,
        account_id: r.get(2)?,
        host: r.get(3)?,
        port: r.get(4)?,
        security: r.get(5)?,
        username: r.get(6)?,
        password_enc: r.get(7)?,
    })
}

const COLS: &str = "identity_id, mode, account_id, host, port, security, username, password_enc";

pub fn get(conn: &Connection, identity_id: i64) -> Result<Option<Settings>, String> {
    conn.query_row(&format!("SELECT {COLS} FROM identity_smtp WHERE identity_id = ?1"), [identity_id], row)
        .optional()
        .map_err(|e| format!("identity smtp: {e}"))
}

/// Every identity's settings: identity id → settings.
pub fn all(conn: &Connection) -> Result<std::collections::HashMap<i64, Settings>, String> {
    let mut stmt = conn
        .prepare(&format!("SELECT {COLS} FROM identity_smtp"))
        .map_err(|e| format!("identity smtp: {e}"))?;
    let rows = stmt
        .query_map([], |r| row(r).map(|s| (s.identity_id, s)))
        .map_err(|e| format!("identity smtp: {e}"))?;
    rows.collect::<Result<_, _>>().map_err(|e| format!("identity smtp: {e}"))
}

/// Save (or with `None`, remove: back to the default server).
pub fn set(conn: &Connection, identity_id: i64, s: Option<&Settings>) -> Result<(), String> {
    match s {
        None => conn.execute("DELETE FROM identity_smtp WHERE identity_id = ?1", [identity_id]),
        Some(s) => conn.execute(
            "INSERT INTO identity_smtp (identity_id, mode, account_id, host, port, security, username, password_enc, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, strftime('%s', 'now'))
             ON CONFLICT(identity_id) DO UPDATE SET mode = ?2, account_id = ?3, host = ?4, port = ?5, security = ?6,
                 username = ?7, password_enc = ?8, updated_at = strftime('%s', 'now')",
            params![identity_id, s.mode, s.account_id, s.host, s.port, s.security, s.username, s.password_enc],
        ),
    }
    .map(|_| ())
    .map_err(|e| format!("identity smtp: {e}"))
}

/// The identity a send goes out as: the chosen one, else the one whose
/// address is the From address.
pub fn identity_for(conn: &Connection, identity_id: Option<i64>, from: &str) -> Result<Option<i64>, String> {
    if identity_id.is_some() {
        return Ok(identity_id);
    }
    // Several identities with the same address (made before duplicates were
    // refused): the one with a route of its own wins, then the oldest.
    conn.query_row(
        "SELECT i.id FROM identities i LEFT JOIN identity_smtp s ON s.identity_id = i.id
         WHERE lower(i.email) = lower(?1) ORDER BY (s.identity_id IS NOT NULL) DESC, i.id LIMIT 1",
        [from],
        |r| r.get(0),
    )
        .optional()
        .map_err(|e| format!("identity lookup: {e}"))
}

fn err(code: &'static str, msg: &str) -> AppError {
    AppError::BadRequest(msg.to_string()).with_code(code)
}

/// Check a server before it is used: allowed port, and (unless allowed) a
/// host that resolves to public addresses only. Returns the checked address
/// to connect to (see `pin`), so a second DNS answer cannot point elsewhere;
/// `None` when private hosts are allowed anyway.
pub async fn check_server(host: &str, port: u16, allow_private: bool) -> Result<Option<std::net::IpAddr>, AppError> {
    check_server_with(host, port, allow_private, allowed_ports()).await
}

/// [`check_server`] with the allowed ports given.
async fn check_server_with(
    host: &str,
    port: u16,
    allow_private: bool,
    ports: &[u16],
) -> Result<Option<std::net::IpAddr>, AppError> {
    if !ports.contains(&port) {
        return Err(err(codes::PORT_NOT_ALLOWED, "This port is not allowed for sending").with_detail(port.to_string()));
    }
    if host.trim().is_empty() || host.chars().any(|c| c.is_whitespace() || c == '/' || c == '@') {
        return Err(err(codes::INVALID, "Check the server").with_detail("host"));
    }
    if !allow_private {
        let addrs = tokio::time::timeout(std::time::Duration::from_secs(10), tokio::net::lookup_host((host, port)))
            .await
            .map_err(|_| AppError::BadRequest("timeout".into()).with_code(crate::error::codes::SERVER_TIMEOUT))?
            .map_err(|_| AppError::BadRequest("unreachable".into()).with_code(crate::error::codes::SERVER_UNREACHABLE))?;
        let addrs: Vec<std::net::SocketAddr> = addrs.collect();
        if addrs.iter().any(|a| crate::net_guard::is_non_public_ip(a.ip())) {
            return Err(err(codes::HOST_NOT_ALLOWED, "This server is on a private network"));
        }
        let first = addrs
            .first()
            .ok_or_else(|| AppError::BadRequest("unreachable".into()).with_code(crate::error::codes::SERVER_UNREACHABLE))?;
        return Ok(Some(first.ip()));
    }
    Ok(None)
}

/// Connect to the checked address, with TLS still verified for the host name
/// (system roots plus `TLS_CA_CERT_PATH`).
pub fn pin(creds: &mut SmtpCredentials, ip: Option<std::net::IpAddr>) -> Result<(), AppError> {
    let Some(ip) = ip else { return Ok(()) };
    let params = crate::extra_ca::smtp_params(crate::extra_ca::global().as_deref(), &creds.host)
        .map_err(|e| AppError::InternalError(format!("TLS parameters: {e}")))?;
    creds.connect_host = ip.to_string();
    creds.tls_params = Some(params);
    Ok(())
}

/// SMTP credentials for a server and login (system TLS roots, plus
/// `TLS_CA_CERT_PATH` when set).
pub fn smtp_credentials(host: &str, port: u16, security: &str, username: &str, password: String, xoauth2: bool) -> SmtpCredentials {
    smtp_credentials_with(crate::extra_ca::global().as_deref(), host, port, security, username, password, xoauth2)
}

/// [`smtp_credentials`] with the extra trusted certificate given. Without one,
/// lettre's defaults (system roots) are used.
fn smtp_credentials_with(
    ca: Option<&crate::extra_ca::ExtraCa>,
    host: &str,
    port: u16,
    security: &str,
    username: &str,
    password: String,
    xoauth2: bool,
) -> SmtpCredentials {
    let tls_params = ca.and_then(|ca| match crate::extra_ca::smtp_params(Some(ca), host) {
        Ok(params) => Some(params),
        Err(e) => {
            tracing::warn!(error = %e, host, "SMTP TLS parameters with TLS_CA_CERT_PATH failed, using the system roots");
            None
        }
    });
    SmtpCredentials {
        host: host.to_string(),
        connect_host: host.to_string(),
        port,
        tls: true,
        email: username.to_string(),
        password,
        tls_params,
        starttls: Some(security == "starttls"),
        xoauth2,
    }
}

/// The registrable domain (eTLD+1) of a host by the Public Suffix List
/// (the `psl` crate, ICANN and private suffixes such as duckdns.org or
/// herokuapp.com): `smtp.example.co.uk` → `example.co.uk`. `None` for an IP
/// address or a host under a suffix the list does not know: then only the
/// very same host counts. Used only to keep a login within its provider.
pub fn registrable_domain(host: &str) -> Option<String> {
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if host.parse::<std::net::IpAddr>().is_ok() || host.starts_with('[') {
        return None;
    }
    let domain = psl::domain(host.as_bytes())?;
    if !domain.suffix().is_known() {
        return None;
    }
    String::from_utf8(domain.as_bytes().to_vec()).ok()
}

/// Whether an SMTP host may receive a login that belongs to `imap_host`: the
/// same registrable domain, or exactly the same host when there is none.
pub fn same_provider(smtp_host: &str, imap_host: &str) -> bool {
    let smtp = smtp_host.trim().trim_end_matches('.').to_ascii_lowercase();
    let imap = imap_host.trim().trim_end_matches('.').to_ascii_lowercase();
    match registrable_domain(&imap) {
        Some(d) => registrable_domain(&smtp).as_deref() == Some(d.as_str()),
        None => smtp == imap,
    }
}

/// The SMTP server a connected account's login may be used on. OAuth
/// accounts and known providers: only the provider's own server, whatever
/// was asked for. Others: the asked-for server, if it is in the same domain
/// as the account's IMAP server.
pub fn account_smtp(
    account: &crate::db::fetch_accounts::FetchAccount,
    host: &str,
    port: u16,
    security: &str,
) -> Result<(String, u16, String), AppError> {
    let fixed = match account.auth.as_str() {
        "google" => Some(("smtp.gmail.com", 465, "tls")),
        "microsoft" => Some(("smtp.office365.com", 587, "starttls")),
        _ => provider_smtp(&account.host),
    };
    if let Some((h, p, s)) = fixed {
        return Ok((h.to_string(), p, s.to_string()));
    }
    let host = host.trim().to_ascii_lowercase();
    if host.is_empty() || !same_provider(&host, &account.host) {
        return Err(err(codes::HOST_MISMATCH, "This account's login can only be used on its own SMTP server")
            .with_detail(registrable_domain(&account.host).unwrap_or_else(|| account.host.to_ascii_lowercase())));
    }
    Ok((host, port, security.to_string()))
}

/// The login for an identity's settings (custom password, or the connected
/// account's password / OAuth token).
pub async fn credentials_from(
    s: &Settings,
    user_hash: &str,
    fetch: Option<&crate::fetch::FetchService>,
) -> Result<SmtpCredentials, AppError> {
    match s.mode.as_str() {
        "account" => {
            let fetch = fetch.ok_or_else(|| err(codes::ACCOUNT_MISSING, "Other accounts are turned off on this server"))?;
            let id = s.account_id.ok_or_else(|| err(codes::ACCOUNT_MISSING, "The account this identity sends through was removed"))?;
            let account = fetch
                .load(user_hash, id)
                .await
                .map_err(|_| err(codes::ACCOUNT_MISSING, "The account this identity sends through was removed"))?;
            // Stored settings are checked again: the login only goes to the
            // account's own server.
            let (host, port, security) = account_smtp(&account, &s.host, s.port, &s.security)?;
            if !host.eq_ignore_ascii_case(&s.host) {
                return Err(err(codes::HOST_MISMATCH, "This account's login can only be used on its own SMTP server"));
            }
            let login = fetch.login_for(user_hash, &account).await?;
            Ok(smtp_credentials(&host, port, &security, &login.username, login.password, login.xoauth2))
        }
        _ => {
            let (password, _) = custom_password(s, user_hash)?;
            Ok(smtp_credentials(&s.host, s.port, &s.security, &s.username, password, false))
        }
    }
}

/// A custom server's stored password, and whether it is in the old form.
fn custom_password(s: &Settings, user_hash: &str) -> Result<(String, bool), AppError> {
    s.password_enc
        .as_deref()
        .and_then(|enc| open(user_hash, s.identity_id, enc))
        .and_then(|(p, legacy)| String::from_utf8(p).ok().map(|p| (p, legacy)))
        .ok_or_else(|| err(codes::INVALID, "The stored SMTP password cannot be read; enter it again").with_detail("password"))
}

/// Store a password read in the old form again in the new one (unless it was
/// changed meanwhile).
async fn upgrade(db: &crate::db::pool::DbPoolManager, user_hash: &str, s: &Settings) {
    let (Some(old), Ok((password, true))) = (s.password_enc.clone(), custom_password(s, user_hash)) else { return };
    let Ok(new) = seal(user_hash, s.identity_id, password.as_bytes()) else { return };
    let id = s.identity_id;
    let _ = crate::db::pool::with_user_db(db, user_hash, move |c| {
        c.execute(
            "UPDATE identity_smtp SET password_enc = ?3 WHERE identity_id = ?1 AND password_enc = ?2",
            params![id, old, new],
        )
        .map_err(|e| e.to_string())
    })
    .await;
}

/// Store every custom SMTP password still in the old form again in the new
/// one (compare-and-set per row), then, with none failed, stop reading the
/// old form. Returns (re-sealed, unreadable, failed).
pub async fn migrate_secrets(db: &crate::db::pool::DbPoolManager, data_dir: &str) -> (u32, u32, u32) {
    let (mut migrated, mut unreadable, mut failed) = (0, 0, 0);
    for user in crate::db::pool::users_with_db(data_dir) {
        let Ok(all) = crate::db::pool::with_user_db(db, &user, all).await else {
            failed += 1;
            continue;
        };
        for s in all.into_values().filter(|s| s.password_enc.is_some()) {
            match custom_password(&s, &user) {
                Ok((_, true)) => {
                    upgrade(db, &user, &s).await;
                    let now = crate::db::pool::with_user_db(db, &user, move |c| get(c, s.identity_id)).await;
                    match now.ok().flatten().and_then(|n| n.password_enc) {
                        Some(enc) if open(&user, s.identity_id, &enc).is_some_and(|(_, legacy)| !legacy) => migrated += 1,
                        _ => failed += 1,
                    }
                }
                Ok((_, false)) => {}
                Err(_) => unreadable += 1,
            }
        }
    }
    if failed == 0
        && let Some(b) = secrets()
    {
        b.retire_legacy();
    }
    (migrated, unreadable, failed)
}

/// Whether a send as `identity_id` / `from` has a server of its own (Send
/// through), so it does not need SMTP_HOST. Reads the database only.
pub async fn has_own_transport(
    db: &crate::db::pool::DbPoolManager,
    user_hash: &str,
    identity_id: Option<i64>,
    from: &str,
    config: &crate::config::AppConfig,
) -> Result<bool, AppError> {
    if !config.identity_smtp_enabled {
        return Ok(false);
    }
    let from = from.to_string();
    crate::db::pool::with_user_db(db, user_hash, move |c| match identity_for(c, identity_id, &from)? {
        Some(id) => Ok(get(c, id)?.is_some()),
        None => Ok(false),
    })
    .await
    .map_err(AppError::InternalError)
}

/// The transport for a send as `identity_id` / `from`: `None` for the default server.
pub async fn credentials(
    db: &crate::db::pool::DbPoolManager,
    user_hash: &str,
    identity_id: Option<i64>,
    from: &str,
    config: &crate::config::AppConfig,
    fetch: Option<&crate::fetch::FetchService>,
) -> Result<Option<SmtpCredentials>, AppError> {
    if !config.identity_smtp_enabled {
        return Ok(None);
    }
    let from = from.to_string();
    let settings = crate::db::pool::with_user_db(db, user_hash, move |c| match identity_for(c, identity_id, &from)? {
        Some(id) => get(c, id),
        None => Ok(None),
    })
    .await
    .map_err(AppError::InternalError)?;
    let Some(s) = settings else { return Ok(None) };
    let ip = check_server(&s.host, s.port, config.fetch_allow_private_hosts).await?;
    let mut creds = credentials_from(&s, user_hash, fetch).await?;
    if s.mode == "custom" {
        upgrade(db, user_hash, &s).await;
    }
    pin(&mut creds, ip)?;
    Ok(Some(creds))
}

/// What Settings sends for an identity.
#[derive(Debug, Clone, Deserialize)]
pub struct Input {
    /// "default", "account" or "custom".
    pub mode: String,
    #[serde(default)]
    pub account_id: Option<i64>,
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub port: u16,
    #[serde(default)]
    pub security: String,
    #[serde(default)]
    pub username: String,
    /// Custom servers: omitted to keep the stored one.
    #[serde(default)]
    pub password: Option<String>,
}

/// Turn the form into settings (`None`: the default server). The stored
/// password is kept when none is given, but only for the same server and
/// login. In account mode the server comes from `account` (`account_smtp`).
pub fn settings_from(
    input: &Input,
    old: Option<&Settings>,
    account: Option<&crate::db::fetch_accounts::FetchAccount>,
    user_hash: &str,
    identity_id: i64,
) -> Result<Option<Settings>, AppError> {
    let invalid = |f: &str| err(codes::INVALID, "Check this field").with_detail(f);
    if input.mode == "default" {
        return Ok(None);
    }
    if !["account", "custom"].contains(&input.mode.as_str()) {
        return Err(invalid("mode"));
    }
    if !["tls", "starttls"].contains(&input.security.as_str()) {
        return Err(invalid("security"));
    }
    let host = input.host.trim().to_ascii_lowercase();
    if host.is_empty() {
        return Err(invalid("host"));
    }
    let mut s = Settings {
        identity_id,
        mode: input.mode.clone(),
        account_id: None,
        host,
        port: input.port,
        security: input.security.clone(),
        username: String::new(),
        password_enc: None,
    };
    if s.mode == "account" {
        let account = account.ok_or_else(|| err(codes::ACCOUNT_MISSING, "No such account"))?;
        if input.account_id != Some(account.id) {
            return Err(invalid("account"));
        }
        s.account_id = Some(account.id);
        (s.host, s.port, s.security) = account_smtp(account, &s.host, s.port, &s.security)?;
    } else {
        s.username = input.username.trim().to_string();
        if s.username.is_empty() {
            return Err(invalid("username"));
        }
        s.password_enc = match input.password.as_deref().filter(|p| !p.is_empty()) {
            Some(p) => Some(seal(user_hash, identity_id, p.as_bytes()).map_err(AppError::InternalError)?),
            None => {
                // Only to the server and login it was given for.
                let same = old.filter(|o| {
                    o.mode == "custom" && o.host == s.host && o.port == s.port && o.security == s.security && o.username == s.username
                });
                if old.is_some_and(|o| o.mode == "custom" && o.password_enc.is_some()) && same.is_none() {
                    return Err(err(codes::PASSWORD_REQUIRED, "Enter the password again: the server or login changed"));
                }
                same.and_then(|o| o.password_enc.clone())
            }
        };
        if s.password_enc.is_none() {
            return Err(invalid("password"));
        }
    }
    Ok(Some(s))
}

/// Outgoing servers of the providers that share their login with IMAP, for
/// an identity sending through a connected account: (host, port, security).
pub fn provider_smtp(imap_host: &str) -> Option<(&'static str, u16, &'static str)> {
    match imap_host.to_ascii_lowercase().as_str() {
        "imap.gmail.com" => Some(("smtp.gmail.com", 465, "tls")),
        "outlook.office365.com" | "imap-mail.outlook.com" => Some(("smtp.office365.com", 587, "starttls")),
        "imap.mail.me.com" => Some(("smtp.mail.me.com", 587, "starttls")),
        "imap.mail.yahoo.com" => Some(("smtp.mail.yahoo.com", 465, "tls")),
        "imap.fastmail.com" => Some(("smtp.fastmail.com", 465, "tls")),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::pool::open_test_db;

    /// Duplicates made before they were refused: the one with a route of its own sends.
    #[test]
    fn identity_for_prefers_the_duplicate_with_a_route() {
        let conn = open_test_db();
        for _ in 0..2 {
            conn.execute("INSERT INTO identities (display_name, email, signature_html, is_default) VALUES ('', 'anna@example.com', '', 0)", [])
                .unwrap();
        }
        let ids: Vec<i64> = conn.prepare("SELECT id FROM identities ORDER BY id").unwrap().query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
        assert_eq!(identity_for(&conn, None, "ANNA@example.com").unwrap(), Some(ids[0]));
        let s = Settings {
            identity_id: ids[1],
            mode: "custom".into(),
            account_id: None,
            host: "smtp.eu.mailgun.org".into(),
            port: 587,
            security: "starttls".into(),
            username: "postmaster@example.com".into(),
            password_enc: Some(vec![1]),
        };
        set(&conn, ids[1], Some(&s)).unwrap();
        assert_eq!(identity_for(&conn, None, "anna@example.com").unwrap(), Some(ids[1]));
        assert_eq!(identity_for(&conn, Some(ids[0]), "anna@example.com").unwrap(), Some(ids[0]), "a chosen identity stays chosen");
    }

    fn custom(password: Option<&str>) -> Input {
        Input {
            mode: "custom".into(),
            account_id: None,
            host: "smtp.eu.mailgun.org".into(),
            port: 587,
            security: "starttls".into(),
            username: "postmaster@company.example".into(),
            password: password.map(str::to_string),
        }
    }

    #[tokio::test]
    async fn own_transport_is_found_by_identity_or_address() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_str().unwrap().to_string();
        crate::auth::user_data::provision_user_data(&dir, "ab12").unwrap();
        let db = crate::db::pool::DbPoolManager::new(dir, 2, std::time::Duration::from_secs(60), 10);
        crate::db::pool::with_user_db(&db, "ab12", |c| {
            c.execute("INSERT INTO identities (display_name, email) VALUES ('', 'anna@example.com')", []).unwrap();
            c.execute("INSERT INTO identities (display_name, email) VALUES ('', 'other@example.com')", []).unwrap();
            c.execute(
                "INSERT INTO identity_smtp (identity_id, mode, host, port, security, username, password_enc, updated_at)
                 VALUES (1, 'custom', 'smtp.example.com', 587, 'starttls', 'anna', NULL, 1)",
                [],
            )
            .unwrap();
            Ok(())
        })
        .await
        .unwrap();
        let config: crate::config::AppConfig = figment::Figment::new().extract().unwrap();
        assert!(has_own_transport(&db, "ab12", Some(1), "x", &config).await.unwrap());
        assert!(has_own_transport(&db, "ab12", None, "Anna@example.com", &config).await.unwrap(), "by address");
        assert!(!has_own_transport(&db, "ab12", Some(2), "anna@example.com", &config).await.unwrap(), "the chosen identity decides");
        assert!(!has_own_transport(&db, "ab12", None, "nobody@example.com", &config).await.unwrap());
        let off: crate::config::AppConfig = figment::Figment::new().merge(("identity_smtp_enabled", false)).extract().unwrap();
        assert!(!has_own_transport(&db, "ab12", Some(1), "x", &off).await.unwrap());
    }

    #[test]
    fn passwords_are_sealed_and_kept() {
        let s = settings_from(&custom(Some("mg-secret")), None, None, "ab12", 4).unwrap().unwrap();
        let sealed = s.password_enc.clone().unwrap();
        assert!(!sealed.windows(9).any(|w| w == b"mg-secret"));
        assert_eq!(open("ab12", 4, &sealed).unwrap(), (b"mg-secret".to_vec(), false));
        assert!(open("ab12", 5, &sealed).is_none(), "bound to the identity");
        assert!(open("cd34", 4, &sealed).is_none(), "and the user");
        // Saved again without a password: the stored one stays.
        let again = settings_from(&custom(None), Some(&s), None, "ab12", 4).unwrap().unwrap();
        assert_eq!(again.password_enc, s.password_enc);
        // A new custom server needs one.
        assert!(settings_from(&custom(None), None, None, "ab12", 4).is_err());
        assert_eq!(settings_from(&Input { mode: "default".into(), ..custom(None) }, Some(&s), None, "ab12", 4).unwrap(), None);
        assert!(!format!("{:?}", View::from(&s)).contains("mg-secret"));
    }

    /// A password stored before (under the file key itself) still works and
    /// is stored again bound to the user and identity.
    #[tokio::test]
    async fn old_passwords_are_read_and_upgraded() {
        use aes_gcm::aead::{Aead, KeyInit};
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_str().unwrap().to_string();
        crate::auth::user_data::provision_user_data(&dir, "ab12").unwrap();
        let db = crate::db::pool::DbPoolManager::new(dir, 2, std::time::Duration::from_secs(60), 10);
        let file = aes_gcm::Aes256Gcm::new(aes_gcm::Key::<aes_gcm::Aes256Gcm>::from_slice(&[9u8; 32]));
        let mut old = vec![1u8; 12];
        old.extend(file.encrypt(aes_gcm::Nonce::from_slice(&[1u8; 12]), &b"mg-old"[..]).unwrap());
        let stored = old.clone();
        crate::db::pool::with_user_db(&db, "ab12", move |c| {
            c.execute("INSERT INTO identities (display_name, email) VALUES ('', 'anna@company.example')", []).unwrap();
            c.execute(
                "INSERT INTO identity_smtp (identity_id, mode, host, port, security, username, password_enc, updated_at)
                 VALUES (1, 'custom', 'smtp.eu.mailgun.org', 587, 'starttls', 'pm', ?1, 1)",
                [stored],
            )
            .unwrap();
            Ok(())
        })
        .await
        .unwrap();
        let config: crate::config::AppConfig =
            figment::Figment::new().merge(("fetch_allow_private_hosts", true)).extract().unwrap();
        let c = credentials(&db, "ab12", Some(1), "x", &config, None).await.unwrap().unwrap();
        assert_eq!(c.password, "mg-old");
        let now = crate::db::pool::with_user_db(&db, "ab12", |c| get(c, 1)).await.unwrap().unwrap();
        assert_ne!(now.password_enc.as_deref(), Some(&old[..]));
        assert_eq!(open("ab12", 1, now.password_enc.as_deref().unwrap()), Some((b"mg-old".to_vec(), false)));

        // The startup migration re-seals what is left in the old form, then
        // retires the old form (in this one test: the test key is shared).
        let mut old2 = vec![4u8; 12];
        old2.extend(file.encrypt(aes_gcm::Nonce::from_slice(&[4u8; 12]), &b"mg-two"[..]).unwrap());
        let stored = old2.clone();
        crate::db::pool::with_user_db(&db, "ab12", move |c| {
            c.execute("INSERT INTO identities (display_name, email) VALUES ('', 'alex@home.example')", []).unwrap();
            c.execute(
                "INSERT INTO identity_smtp (identity_id, mode, host, port, security, username, password_enc, updated_at)
                 VALUES (2, 'custom', 'smtp.eu.mailgun.org', 587, 'starttls', 'pm', ?1, 1)",
                [stored],
            )
            .unwrap();
            Ok(())
        })
        .await
        .unwrap();
        let data_dir = tmp.path().to_str().unwrap().to_string();
        assert_eq!(migrate_secrets(&db, &data_dir).await, (1, 0, 0));
        let two = crate::db::pool::with_user_db(&db, "ab12", |c| get(c, 2)).await.unwrap().unwrap();
        assert_eq!(open("ab12", 2, two.password_enc.as_deref().unwrap()), Some((b"mg-two".to_vec(), false)));
        assert!(open("ab12", 2, &old2).is_none(), "the old form is no longer read");
    }

    #[test]
    fn stored_per_identity_and_found_by_from_address() {
        let conn = open_test_db();
        conn.execute("INSERT INTO identities (display_name, email) VALUES ('', 'anna@company.example')", []).unwrap();
        let id = conn.last_insert_rowid();
        assert_eq!(identity_for(&conn, None, "ANNA@company.example").unwrap(), Some(id));
        assert_eq!(identity_for(&conn, None, "other@x").unwrap(), None);
        let s = settings_from(&custom(Some("p")), None, None, "ab12", id).unwrap().unwrap();
        set(&conn, id, Some(&s)).unwrap();
        assert_eq!(get(&conn, id).unwrap().unwrap(), s);
        assert_eq!(all(&conn).unwrap().len(), 1);
        set(&conn, id, None).unwrap();
        assert!(get(&conn, id).unwrap().is_none());
    }

    #[test]
    fn registrable_domains() {
        let d = |h: &str| registrable_domain(h);
        assert_eq!(d("imap.mail.example.org").as_deref(), Some("example.org"));
        assert_eq!(d("smtp.example.co.uk").as_deref(), Some("example.co.uk"));
        assert_eq!(d("mail.loopia.se").as_deref(), Some("loopia.se"));
        // Shared suffixes: each customer's name is its own registrable domain.
        assert_eq!(d("imap.anna.duckdns.org").as_deref(), Some("anna.duckdns.org"));
        assert_eq!(d("203.0.113.5"), None);
        assert_eq!(d("mail.example.notatld"), None);

        assert!(same_provider("smtp.mail.example.org", "imap.example.org"));
        assert!(!same_provider("smtp.evil-example.org", "imap.example.org"));
        assert!(!same_provider("attacker.duckdns.org", "imap.anna.duckdns.org"));
        assert!(same_provider("smtp.anna.duckdns.org", "imap.anna.duckdns.org"));
        assert!(!same_provider("attacker.herokuapp.com", "mail.myapp.herokuapp.com"));
        assert!(!same_provider("evil.ltd.uk", "mail.shop.ltd.uk"));
        // An IP address or an unknown suffix: only the very same host.
        assert!(!same_provider("113.5", "203.0.113.5"));
        assert!(!same_provider("198.51.113.5", "203.0.113.5"));
        assert!(same_provider("203.0.113.5", "203.0.113.5"));
        assert!(!same_provider("other.example.notatld", "mail.example.notatld"));
    }

    #[tokio::test]
    async fn ports_and_private_hosts_are_checked() {
        assert!(check_server("smtp.example.com", 25, true).await.is_err());
        let e = check_server("127.0.0.1", 587, false).await.unwrap_err();
        assert_eq!(e.error_code(), codes::HOST_NOT_ALLOWED);
        assert!(check_server("127.0.0.1", 587, true).await.is_ok());
    }

    /// The address that was checked is the one connected to; TLS still checks the name.
    #[tokio::test]
    async fn the_allowed_smtp_ports_come_from_the_config() {
        // Defaults (FETCH_SMTP_ALLOWED_PORTS unset).
        for port in [465, 587, 2525] {
            assert!(check_server_with("smtp.example.com", port, true, &DEFAULT_ALLOWED_PORTS).await.is_ok());
        }
        // A local Proton Mail Bridge on 1025, once allowed.
        let bridge = [465, 587, 1025];
        assert!(check_server_with("127.0.0.1", 1025, true, &bridge).await.is_ok());
        let e = check_server_with("127.0.0.1", 1025, true, &DEFAULT_ALLOWED_PORTS).await.unwrap_err();
        assert_eq!(e.error_code(), codes::PORT_NOT_ALLOWED);
        let e = check_server_with("smtp.example.com", 2525, true, &bridge).await.unwrap_err();
        assert_eq!(e.error_code(), codes::PORT_NOT_ALLOWED, "2525 left out of the list");
    }

    #[test]
    fn the_extra_ca_is_used_for_identity_smtp() {
        let ca = crate::extra_ca::ExtraCa::from_pem(crate::extra_ca::test_cert::CERT.as_bytes()).unwrap();
        let c = smtp_credentials_with(Some(&ca), "127.0.0.1", 1025, "starttls", "u", "p".into(), false);
        assert!(c.tls_params.is_some(), "system roots plus TLS_CA_CERT_PATH");
        assert_eq!((c.connect_host.as_str(), c.starttls), ("127.0.0.1", Some(true)));
        let c = smtp_credentials_with(None, "smtp.example.com", 587, "starttls", "u", "p".into(), false);
        assert!(c.tls_params.is_none(), "lettre's defaults without it");
    }

    #[tokio::test]
    async fn the_checked_address_is_pinned() {
        let ip = check_server("8.8.8.8", 587, false).await.unwrap();
        assert_eq!(ip, Some("8.8.8.8".parse().unwrap()));
        let mut c = smtp_credentials("smtp.example.com", 587, "starttls", "u", "p".into(), false);
        pin(&mut c, ip).unwrap();
        assert_eq!((c.host.as_str(), c.connect_host.as_str()), ("smtp.example.com", "8.8.8.8"));
        assert!(c.tls_params.is_some(), "verified for smtp.example.com, not the address");
        assert_eq!(c.starttls, Some(true));
    }

    #[tokio::test]
    async fn custom_credentials_use_the_chosen_tls_mode() {
        let s = settings_from(&custom(Some("p")), None, None, "ab12", 4).unwrap().unwrap();
        let c = credentials_from(&s, "ab12", None).await.unwrap();
        assert_eq!((c.host.as_str(), c.port, c.starttls, c.xoauth2, c.password.as_str()), ("smtp.eu.mailgun.org", 587, Some(true), false, "p"));
        assert!(c.tls_params.is_none(), "system roots, not the local server's CA");
    }
}
