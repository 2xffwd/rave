//! App tokens: `rave_<id>_<secret>`, a narrow bearer credential a user makes
//! in Settings → Security for a program of their own (the Linux badge script),
//! so it needs neither the mail password nor a browser session. The id is
//! public (it names the row); the secret is 32 random bytes, base64url, shown
//! once and stored only as its SHA-256.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rand::RngCore;
use sha2::{Digest, Sha256};
use tokio::sync::broadcast;

pub const PREFIX: &str = "rave_";
/// Badge tokens: read the unread count (`/api/badge`), nothing else.
pub const SCOPE_UNREAD: &str = "unread:read";
/// App passwords for WebDAV (`/dav/files/`, see `crate::webdav`): read and
/// change the user's Files from a mounted drive. Alone on its token, never
/// with MCP scopes, so no agent token reaches WebDAV and no app password
/// reaches MCP or the badge.
pub const SCOPE_FILES_WEBDAV: &str = "files:webdav";

/// MCP tokens (`/api/mcp`, see `crate::mcp`): what an AI agent may do. A
/// token has either [`SCOPE_UNREAD`] alone or one or more of these, never
/// both, so a badge token never reaches MCP and an MCP token never the badge.
pub const SCOPE_MAIL_READ: &str = "mail.read";
pub const SCOPE_MAIL_DRAFT: &str = "mail.draft";
pub const SCOPE_MAIL_ORGANIZE: &str = "mail.organize";
pub const SCOPE_MAIL_SEND: &str = "mail.send";
pub const SCOPE_CALENDAR_READ: &str = "calendar.read";
pub const SCOPE_CALENDAR_WRITE: &str = "calendar.write";
pub const SCOPE_TASKS_READ: &str = "tasks.read";
pub const SCOPE_TASKS_WRITE: &str = "tasks.write";
pub const SCOPE_CONTACTS_READ: &str = "contacts.read";
pub const SCOPE_CONTACTS_WRITE: &str = "contacts.write";
/// Reading the user's own settings (vacation reply, filters, tags).
pub const SCOPE_SETTINGS_READ: &str = "settings.read";
/// Making filters that file and tag (never forward, reply or delete), and
/// changing or deleting only the filters agents made.
pub const SCOPE_FILTERS_WRITE: &str = "filters.write";
/// Reading the user's Files (`FILES_ENABLED`): folders, search, details,
/// text and small files' bytes.
pub const SCOPE_FILES_READ: &str = "files.read";
/// Changing the user's Files without removing anything: new folders, new
/// small text files, moving and renaming, tags. Never deleting or trashing.
pub const SCOPE_FILES_WRITE: &str = "files.write";
/// Reading the user's notes (`NOTES_ENABLED`): the tree, search, a note's
/// text. Notes hidden from agents (and what is below them) are never seen.
pub const SCOPE_NOTES_READ: &str = "notes.read";
/// Making notes and changing them (each change kept as a revision first),
/// adding to day notes. Never deleting.
pub const SCOPE_NOTES_WRITE: &str = "notes.write";
/// Reading the user's chats (feature `matrix`).
#[cfg(feature = "matrix")]
pub const SCOPE_CHAT_READ: &str = "chat.read";
/// Sending chat messages as the user (feature `matrix`).
#[cfg(feature = "matrix")]
pub const SCOPE_CHAT_SEND: &str = "chat.send";
pub const MCP_SCOPES: &[&str] = &[
    SCOPE_MAIL_READ,
    SCOPE_MAIL_DRAFT,
    SCOPE_MAIL_ORGANIZE,
    SCOPE_MAIL_SEND,
    SCOPE_CALENDAR_READ,
    SCOPE_CALENDAR_WRITE,
    SCOPE_TASKS_READ,
    SCOPE_TASKS_WRITE,
    SCOPE_CONTACTS_READ,
    SCOPE_CONTACTS_WRITE,
    SCOPE_SETTINGS_READ,
    SCOPE_FILTERS_WRITE,
    SCOPE_FILES_READ,
    SCOPE_FILES_WRITE,
    SCOPE_NOTES_READ,
    SCOPE_NOTES_WRITE,
    #[cfg(feature = "matrix")]
    SCOPE_CHAT_READ,
    #[cfg(feature = "matrix")]
    SCOPE_CHAT_SEND,
];

/// Whether a token's scope list makes it an MCP token.
pub fn is_mcp(scope: &str) -> bool {
    scope.split_whitespace().any(|s| MCP_SCOPES.contains(&s))
}

/// Whether a token is a WebDAV app password.
pub fn is_webdav(scope: &str) -> bool {
    has_scope(scope, SCOPE_FILES_WEBDAV)
}

/// Whether the user's own password change revokes the token: agent tokens
/// (they read mail) and WebDAV app passwords (they read and change files),
/// not badge tokens (the unread count only).
pub fn revoked_by_password_change(scope: &str) -> bool {
    is_mcp(scope) || is_webdav(scope)
}

/// The stored scope list of a new MCP token: the requested MCP scopes in
/// canonical order, without duplicates. Err for an empty list or an unknown
/// (or badge) scope.
pub fn mcp_scope_list(requested: &[String]) -> Result<String, String> {
    if let Some(bad) = requested.iter().find(|s| !MCP_SCOPES.contains(&s.as_str())) {
        return Err(format!("Unknown scope: {bad}"));
    }
    let list: Vec<&str> = MCP_SCOPES.iter().copied().filter(|s| requested.iter().any(|r| r == s)).collect();
    if list.is_empty() {
        return Err("Choose at least one scope".to_string());
    }
    Ok(list.join(" "))
}
/// Whether going from scope list `old` to `new` adds a scope.
pub fn widens(old: &str, new: &str) -> bool {
    new.split_whitespace().any(|s| !has_scope(old, s))
}

/// Tokens one user may have: badge tokens, agent tokens and WebDAV app
/// passwords together.
pub const MAX_PER_USER: u32 = 25;

/// An agent (MCP) token unused this long stops working (seconds; 90 days).
/// Badge tokens do not expire: they read only the unread count.
pub const MCP_IDLE_EXPIRY_SECS: i64 = 90 * 24 * 3600;

/// How long a WebDAV app password may go unused before it stops working
/// (seconds; `FILES_WEBDAV_IDLE_DAYS`, 90 days by default; 0: never). An app
/// password left on a laptop that was sold or lost should not work for ever.
static WEBDAV_IDLE_SECS: AtomicI64 = AtomicI64::new(90 * 24 * 3600);

/// Set from `FILES_WEBDAV_IDLE_DAYS` at start.
pub fn set_webdav_idle_days(days: u64) {
    WEBDAV_IDLE_SECS.store(i64::try_from(days).unwrap_or(i64::MAX / 86_400).saturating_mul(86_400), Ordering::Relaxed);
}

/// Whether a token has expired for lack of use: an MCP token or a WebDAV app
/// password whose last use (or creation, if never used) is longer ago than
/// its limit ([`MCP_IDLE_EXPIRY_SECS`], `FILES_WEBDAV_IDLE_DAYS`). Badge
/// tokens never expire.
pub fn idle_expired(scope: &str, created_at: i64, last_used_at: Option<i64>, now: i64) -> bool {
    idle_expired_after(scope, created_at, last_used_at, now, WEBDAV_IDLE_SECS.load(Ordering::Relaxed))
}

fn idle_expired_after(scope: &str, created_at: i64, last_used_at: Option<i64>, now: i64, webdav_secs: i64) -> bool {
    let limit = if is_mcp(scope) {
        MCP_IDLE_EXPIRY_SECS
    } else if is_webdav(scope) && webdav_secs > 0 {
        webdav_secs
    } else {
        return false;
    };
    last_used_at.unwrap_or(created_at).max(created_at) < now.saturating_sub(limit)
}

/// A new token: its id, the whole token (shown once) and the secret's hash.
pub struct Minted {
    pub id: String,
    pub token: String,
    pub secret_sha256: String,
}

pub fn mint() -> Minted {
    let mut id = [0u8; 9];
    let mut secret = [0u8; 32];
    rand::rng().fill_bytes(&mut id);
    rand::rng().fill_bytes(&mut secret);
    // Hex id: no '_' in it, so the token splits unambiguously.
    let id: String = id.iter().map(|b| format!("{b:02x}")).collect();
    let secret = URL_SAFE_NO_PAD.encode(secret);
    Minted { token: format!("{PREFIX}{id}_{secret}"), secret_sha256: hash_secret(&secret), id }
}

pub fn hash_secret(secret: &str) -> String {
    Sha256::digest(secret.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// `(id, secret)` of a token in the `rave_<id>_<secret>` form.
pub fn parse(token: &str) -> Option<(&str, &str)> {
    let (id, secret) = token.strip_prefix(PREFIX)?.split_once('_')?;
    let hex = |s: &str| !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
    (hex(id) && !secret.is_empty() && secret.len() <= 128).then_some((id, secret))
}

/// Compare two hashes without stopping at the first difference.
pub fn same_hash(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub fn has_scope(scope: &str, wanted: &str) -> bool {
    scope.split_whitespace().any(|s| s == wanted)
}

/// Failed bearer authentications per client address: after `max` within
/// `window`, further failures from the address get 429 instead of 401 until
/// the window has passed. Only failures are throttled: a genuine token still
/// works from a blocked address, so guesses from someone sharing it (a NAT, a
/// proxy) cannot lock the token's owner out. Guessing a 256-bit secret is
/// hopeless anyway; this tells a misconfigured client to back off.
pub struct FailureLimiter {
    max: u32,
    window: Duration,
    failures: Mutex<HashMap<IpAddr, (u32, Instant)>>,
}

impl FailureLimiter {
    pub fn new(max: u32, window: Duration) -> Self {
        Self { max, window, failures: Mutex::new(HashMap::new()) }
    }

    pub fn blocked(&self, ip: IpAddr) -> bool {
        let map = self.failures.lock().unwrap();
        map.get(&ip).is_some_and(|(n, since)| *n >= self.max && since.elapsed() < self.window)
    }

    pub fn fail(&self, ip: IpAddr) {
        let mut map = self.failures.lock().unwrap();
        // Bounded: forget windows that are over once the map grows.
        if map.len() > 10_000 {
            map.retain(|_, (_, since)| since.elapsed() < self.window);
        }
        let entry = map.entry(ip).or_insert((0, Instant::now()));
        if entry.1.elapsed() >= self.window {
            *entry = (0, Instant::now());
        }
        entry.0 += 1;
    }
}

/// Shared by the token and badge routes (an `Extension`): the failure
/// limiter, and revocations, so an open badge stream ends at once.
pub struct AppTokenState {
    pub limiter: FailureLimiter,
    revoked: broadcast::Sender<String>,
    /// How often an open stream sends a keep-alive (and checks its token).
    pub keepalive: Duration,
}

impl Default for AppTokenState {
    fn default() -> Self {
        Self {
            limiter: FailureLimiter::new(20, Duration::from_secs(600)),
            revoked: broadcast::channel(64).0,
            keepalive: Duration::from_secs(30),
        }
    }
}

impl AppTokenState {
    pub fn announce_revoked(&self, id: &str) {
        // No receiver: no stream open, nothing to end.
        let _ = self.revoked.send(id.to_string());
    }

    pub fn revocations(&self) -> broadcast::Receiver<String> {
        self.revoked.subscribe()
    }
}

/// A bearer token that checked out: genuine, not revoked, its user open.
#[derive(Debug, Clone)]
pub struct VerifiedToken {
    pub id: String,
    pub name: String,
    pub user_hash: String,
    pub login: String,
    pub scope: String,
    /// An OAuth access token (`crate::mcp::oauth`): the MCP URL it was
    /// issued for (RFC 8707). `None` for a `rave_` token.
    pub resource: Option<String>,
}

/// Why a bearer request was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BearerRefusal {
    /// Too many failures from this address: 429.
    RateLimited,
    /// No token, a wrong or revoked one, or its user is shut down, disabled
    /// or has to change their password first: 401.
    Invalid,
    /// An agent token unused for [`MCP_IDLE_EXPIRY_SECS`], or a WebDAV app
    /// password unused for `FILES_WEBDAV_IDLE_DAYS`: 401 (the user makes a new one).
    Expired,
    /// An OAuth access token past its lifetime: 401 (the client refreshes it).
    AccessExpired,
}

/// Check `Authorization: Bearer rave_…` (the badge API and MCP share this),
/// or an OAuth access token (`rvat_…`, MCP only by its scopes): the token
/// exists and its secret matches, its user may still be read.
/// Failures count against the address's failure limiter, and once it is
/// blocked they are answered 429; a genuine token passes regardless. A
/// request without any `Authorization` header is no guess (an MCP client's
/// first request, which discovers OAuth from the 401): refused, not counted.
/// The scope is the caller's to check.
pub async fn verify_bearer(
    headers: &axum::http::HeaderMap,
    ip: IpAddr,
    state: &AppTokenState,
    server_db: &std::sync::Arc<crate::db::server::ServerDb>,
    pool: &crate::db::pool::DbPoolManager,
) -> Result<VerifiedToken, BearerRefusal> {
    if !headers.contains_key(axum::http::header::AUTHORIZATION) {
        return Err(BearerRefusal::Invalid);
    }
    let bearer = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim);
    verify_token(bearer, ip, state, server_db, pool).await
}

/// [`verify_bearer`] for a token already taken from its header (`None`: a
/// header that held none, counted as a failure): WebDAV's Basic password.
pub async fn verify_token(
    bearer: Option<&str>,
    ip: IpAddr,
    state: &AppTokenState,
    server_db: &std::sync::Arc<crate::db::server::ServerDb>,
    pool: &crate::db::pool::DbPoolManager,
) -> Result<VerifiedToken, BearerRefusal> {
    let refuse = || {
        if state.limiter.blocked(ip) {
            return BearerRefusal::RateLimited;
        }
        state.limiter.fail(ip);
        BearerRefusal::Invalid
    };
    // An OAuth access token: found by its hash, with its connection.
    let mut resource = None;
    let stored = if let Some(token) = bearer.filter(|t| t.starts_with(crate::mcp::oauth::ACCESS_PREFIX) && t.len() <= 256) {
        let hash = hash_secret(token);
        let found = crate::db::server::with_server_db(server_db, move |c| crate::db::oauth::find_access(c, &hash)).await.ok().flatten();
        let Some(access) = found else {
            tracing::debug!(%ip, "OAuth access token refused");
            return Err(refuse());
        };
        if access.expires_at <= chrono::Utc::now().timestamp() {
            return Err(BearerRefusal::AccessExpired);
        }
        resource = Some(access.resource);
        let mut grant = access.grant;
        // A token issued for fewer scopes: those the connection still has.
        if let Some(narrow) = &access.scope {
            grant.scope = grant.scope.split_whitespace().filter(|s| has_scope(narrow, s)).collect::<Vec<_>>().join(" ");
        }
        grant
    } else {
        let Some((id, hash)) = bearer.and_then(parse).map(|(id, secret)| (id.to_string(), hash_secret(secret))) else {
            return Err(refuse());
        };
        let stored = crate::db::server::with_server_db(server_db, move |c| crate::db::app_tokens::find(c, &id)).await.ok().flatten();
        // An OAuth connection is no rave_ token (its stored hash is empty anyway).
        let Some(stored) = stored.filter(|t| t.oauth_client_id.is_none() && same_hash(&t.secret_sha256, &hash)) else {
            tracing::debug!(%ip, "App token refused");
            return Err(refuse());
        };
        stored
    };
    // Genuine, but no longer good (not a guess, not counted): the user is
    // shut down or disabled, or an administrator set a new password the user
    // has to replace first.
    if pool.gate().is_closed(&stored.user_hash) || pool.flags().is_disabled(&stored.login) || pool.flags().must_change(&stored.login) {
        return Err(BearerRefusal::Invalid);
    }
    if idle_expired(&stored.scope, stored.created_at, stored.last_used_at, chrono::Utc::now().timestamp()) {
        return Err(BearerRefusal::Expired);
    }
    Ok(VerifiedToken { id: stored.id, name: stored.name, user_hash: stored.user_hash, login: stored.login, scope: stored.scope, resource })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minted_tokens_parse_and_hash() {
        let m = mint();
        let (id, secret) = parse(&m.token).unwrap();
        assert_eq!(id, m.id);
        assert!(secret.len() >= 43, "32 bytes of base64url");
        assert!(same_hash(&hash_secret(secret), &m.secret_sha256));
        assert!(!m.secret_sha256.contains(secret));
        assert_ne!(mint().token, m.token);
    }

    #[test]
    fn malformed_tokens_are_refused() {
        for bad in ["", "rave_", "rave__abc", "rave_abc_", "rav_abc_def", "rave_xyz_def", "Bearer rave_ab_cd"] {
            assert!(parse(bad).is_none(), "{bad}");
        }
        // The secret may contain '_' (base64url).
        assert_eq!(parse("rave_0a1b_c_d-e"), Some(("0a1b", "c_d-e")));
    }

    #[test]
    fn scopes_and_hashes() {
        assert!(has_scope("unread:read", SCOPE_UNREAD));
        assert!(has_scope("other unread:read", SCOPE_UNREAD));
        assert!(!has_scope("unread:readx", SCOPE_UNREAD));
        assert!(!same_hash("abcd", "abce"));
        assert!(!same_hash("abcd", "abc"));
    }

    #[test]
    fn mcp_scopes_are_kept_apart_from_the_badge_scope() {
        assert!(!is_mcp(SCOPE_UNREAD));
        // Tokens with only the newer scopes are agent tokens too (revoked on a password change).
        assert!(is_mcp(SCOPE_CONTACTS_READ) && is_mcp(SCOPE_CONTACTS_WRITE) && is_mcp(SCOPE_SETTINGS_READ));
        assert!(is_mcp("mail.read calendar.read"));
        assert_eq!(mcp_scope_list(&["calendar.read".into(), "mail.read".into(), "mail.read".into()]).unwrap(), "mail.read calendar.read");
        assert!(mcp_scope_list(&[]).is_err());
        assert!(mcp_scope_list(&[SCOPE_UNREAD.into()]).is_err(), "a badge scope never joins MCP scopes");
        assert!(mcp_scope_list(&["mail.read".into(), "mail.everything".into()]).is_err());
        assert!(widens("mail.read", "mail.read mail.send"));
        assert!(widens("mail.read calendar.read", "mail.send"), "a swap adds one");
        assert!(!widens("mail.read calendar.read", "mail.read"));
        assert!(!widens("mail.read", "mail.read"));
    }

    #[cfg(feature = "matrix")]
    #[test]
    fn chat_scopes_are_mcp_scopes() {
        assert!(is_mcp(SCOPE_CHAT_READ) && is_mcp(SCOPE_CHAT_SEND));
        assert_eq!(mcp_scope_list(&["chat.send".into(), "chat.read".into(), "mail.read".into()]).unwrap(), "mail.read chat.read chat.send");
    }

    #[test]
    fn limiter_blocks_after_max_failures_per_address() {
        let l = FailureLimiter::new(3, Duration::from_secs(60));
        let (a, b): (IpAddr, IpAddr) = ("192.0.2.1".parse().unwrap(), "192.0.2.2".parse().unwrap());
        for _ in 0..3 {
            assert!(!l.blocked(a));
            l.fail(a);
        }
        assert!(l.blocked(a));
        assert!(!l.blocked(b));
        let l = FailureLimiter::new(1, Duration::from_millis(1));
        l.fail(a);
        std::thread::sleep(Duration::from_millis(5));
        assert!(!l.blocked(a), "the window passed");
    }

    #[test]
    fn agent_tokens_and_app_passwords_expire_when_idle() {
        let now = 1_000_000_000;
        let old = now - MCP_IDLE_EXPIRY_SECS - 1;
        assert!(idle_expired("mail.read", old, None, now), "never used");
        assert!(idle_expired("mail.read", old - 10, Some(old), now));
        assert!(!idle_expired("mail.read", old, Some(now - 10), now), "used lately");
        assert!(!idle_expired("mail.read", now - 10, None, now), "new");
        assert!(!idle_expired(SCOPE_UNREAD, old, None, now), "badge tokens never expire");
        // WebDAV app passwords: after their own limit, or never with 0.
        let day = 86_400;
        let webdav = |created: i64, used: Option<i64>, limit: i64| idle_expired_after(SCOPE_FILES_WEBDAV, created, used, now, limit);
        assert!(webdav(now - 91 * day, None, 90 * day), "never used");
        assert!(webdav(now - 400 * day, Some(now - 91 * day), 90 * day));
        assert!(!webdav(now - 400 * day, Some(now - 89 * day), 90 * day), "used lately");
        assert!(!webdav(now - 400 * day, Some(now - 89 * day), 0), "0: never");
        assert!(!webdav(now - 400 * day, None, 0));
        assert!(webdav(now - 400 * day, Some(now - 366 * day), 365 * day));
    }
}
