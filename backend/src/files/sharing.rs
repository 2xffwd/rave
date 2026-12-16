//! Sharing (#118): public links to a file or folder, and read-only shares
//! with other users of this server. The rows are in the server database
//! (`file_links`, `file_shares`, `file_share_log`, V016): a link is opened
//! without a session and a share reaches from one user's Files into
//! another's. The item stays in the owner's database (`file_id` there) and
//! is read from it at each request, so renames, moves, new versions and the
//! trash show at once. The routes are `crate::routes::files_share`.
//!
//! - A link's token is 32 random bytes, base64url (256 bits). Visits look it
//!   up by its SHA-256, so the database never compares the secret itself.
//! - Passwords are Argon2id. A correct one sets an unlock cookie whose MAC
//!   is keyed by the stored hash: a new password or none ends every unlock.
//! - Everything that makes a link unusable (unknown, expired, revoked, the
//!   download limit reached, the owner disabled, the item in the trash or
//!   gone) answers the same way, so nothing is told about a link one does
//!   not hold.

use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{KeyInit, Mac, SimpleHmac};
use rand::RngCore;
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};

use super::db::{self as fdb, FileRow, FilesError};

/// Live links one user may have.
pub const MAX_LINKS_PER_USER: i64 = 200;
/// Shares one user may have made.
pub const MAX_SHARES_PER_USER: i64 = 500;
/// The expiry the web offers first.
pub const DEFAULT_EXPIRY_DAYS: u32 = 7;
/// The longest expiry that can be chosen (also with no cap set).
pub const MAX_EXPIRY_DAYS: u32 = 365;
/// The largest download limit.
pub const MAX_DOWNLOADS: i64 = 10_000;
/// Every this many wrong passwords in a row a link is locked...
pub const LOCK_AFTER: i64 = 10;
/// ...for this long (seconds): the first lock, then every one after (until a
/// right password). Capped at an hour so someone holding the URL cannot keep
/// the people it was meant for out for long.
pub const LOCK_STEPS: [i64; 2] = [15 * 60, 3600];
/// How long a correct password is remembered (seconds), never past expiry.
pub const UNLOCK_SECS: i64 = 12 * 3600;
/// How long the log is kept (seconds).
pub const LOG_KEEP_SECS: i64 = 90 * 86400;
/// A link's visit is logged at most once in this many seconds.
const OPENED_LOG_EVERY: i64 = 3600;
/// A link password's length in characters (bytes for the upper bound).
pub const MIN_PASSWORD: usize = 8;
pub const MAX_PASSWORD: usize = 256;

const DAY: i64 = 86400;

fn sql(e: rusqlite::Error) -> String {
    e.to_string()
}

fn random_b64(n: usize) -> String {
    let mut b = vec![0u8; n];
    rand::rng().fill_bytes(&mut b);
    URL_SAFE_NO_PAD.encode(b)
}

/// A new link token: 32 random bytes, base64url (43 characters).
pub fn new_token() -> String {
    random_b64(32)
}

/// A new id for a link or a share (what the API names them by).
pub fn new_id() -> String {
    random_b64(16)
}

/// Whether `token` can be one ([`new_token`]'s shape): anything else is
/// refused before the database is asked.
pub fn token_shape_ok(token: &str) -> bool {
    token.len() == 43 && token.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

pub fn token_sha256(token: &str) -> String {
    Sha256::digest(token.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// An Argon2id hash (PHC string) of a link's password.
pub fn hash_password(password: &str) -> Result<String, String> {
    let mut salt = [0u8; 16];
    rand::rng().fill_bytes(&mut salt);
    let salt = SaltString::encode_b64(&salt).map_err(|e| format!("salt: {e}"))?;
    Argon2::default().hash_password(password.as_bytes(), &salt).map(|h| h.to_string()).map_err(|e| format!("hashing failed: {e}"))
}

/// Whether `password` is the one `hash` was made of (constant time).
pub fn verify_password(hash: &str, password: &str) -> bool {
    PasswordHash::new(hash).is_ok_and(|h| Argon2::default().verify_password(password.as_bytes(), &h).is_ok())
}

type HmacSha256 = SimpleHmac<Sha256>;

fn unlock_mac(password_hash: &str, link_id: &str, exp: i64) -> HmacSha256 {
    let mut m = HmacSha256::new_from_slice(password_hash.as_bytes()).expect("HMAC accepts any key length");
    for part in [b"rave link unlock".as_slice(), link_id.as_bytes()] {
        m.update(part);
        m.update(b"\0");
    }
    m.update(&exp.to_be_bytes());
    m
}

/// The unlock cookie's value for a link until `exp`: `<exp>.<mac>`.
pub fn unlock_value(password_hash: &str, link_id: &str, exp: i64) -> String {
    let tag = unlock_mac(password_hash, link_id, exp).finalize().into_bytes();
    format!("{exp}.{}", URL_SAFE_NO_PAD.encode(tag))
}

/// Whether an unlock cookie's value is good for the link now.
pub fn unlock_ok(password_hash: &str, link_id: &str, value: &str, now: i64) -> bool {
    let Some((exp, tag)) = value.split_once('.') else { return false };
    let (Ok(exp), Ok(tag)) = (exp.parse::<i64>(), URL_SAFE_NO_PAD.decode(tag)) else { return false };
    exp > now && unlock_mac(password_hash, link_id, exp).verify_slice(&tag).is_ok()
}

/// The cookie's name for a link.
pub fn unlock_cookie_name(link_id: &str) -> String {
    format!("rave_link_{link_id}")
}

/// When an unlock made now ends: [`UNLOCK_SECS`], never past the expiry.
pub fn unlock_until(link: &Link, now: i64) -> i64 {
    let end = now + UNLOCK_SECS;
    link.expires_at.map_or(end, |e| e.min(end))
}

/// A picture the public page may show inline: PNG, JPEG, GIF or WebP by its
/// type and by its first bytes (a `.png` that is HTML is not one).
pub fn inline_picture(mime: &str, head: &[u8]) -> bool {
    let base = mime.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    match base.as_str() {
        "image/png" => head.starts_with(b"\x89PNG\r\n\x1a\n"),
        "image/jpeg" => head.starts_with(&[0xFF, 0xD8, 0xFF]),
        "image/gif" => head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a"),
        "image/webp" => head.len() >= 12 && &head[..4] == b"RIFF" && &head[8..12] == b"WEBP",
        _ => false,
    }
}

// ---------------------------------------------------------------------------
// Links
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct Link {
    pub id: String,
    pub token: String,
    pub owner_hash: String,
    pub owner_login: String,
    pub file_id: i64,
    pub created_at: i64,
    pub expires_at: Option<i64>,
    pub password_hash: Option<String>,
    pub max_downloads: Option<i64>,
    pub downloads: i64,
    pub last_access_at: Option<i64>,
    pub failed_unlocks: i64,
    pub locked_until: Option<i64>,
    pub revoked_at: Option<i64>,
}

impl Link {
    /// Not revoked, not expired, the download limit not reached.
    pub fn usable(&self, now: i64) -> bool {
        self.revoked_at.is_none()
            && self.expires_at.is_none_or(|e| e > now)
            && self.max_downloads.is_none_or(|m| self.downloads < m)
    }

    pub fn locked(&self, now: i64) -> bool {
        self.locked_until.is_some_and(|t| t > now)
    }
}

const LINK_COLS: &str = "id, token, owner_hash, owner_login, file_id, created_at, expires_at, password_hash, max_downloads, downloads,
     last_access_at, failed_unlocks, locked_until, revoked_at";

fn link_row(r: &rusqlite::Row) -> rusqlite::Result<Link> {
    Ok(Link {
        id: r.get(0)?,
        token: r.get(1)?,
        owner_hash: r.get(2)?,
        owner_login: r.get(3)?,
        file_id: r.get(4)?,
        created_at: r.get(5)?,
        expires_at: r.get(6)?,
        password_hash: r.get(7)?,
        max_downloads: r.get(8)?,
        downloads: r.get(9)?,
        last_access_at: r.get(10)?,
        failed_unlocks: r.get(11)?,
        locked_until: r.get(12)?,
        revoked_at: r.get(13)?,
    })
}

/// The expiry of a new link: `days` from now (`None`: never), within
/// 1..=[`MAX_EXPIRY_DAYS`] and the server's cap (`max_days`, 0: none; with
/// a cap, "never" is refused).
pub fn expiry(days: Option<u32>, max_days: u32, now: i64) -> Result<Option<i64>, &'static str> {
    match days {
        None if max_days > 0 => Err("These links must expire"),
        None => Ok(None),
        Some(d) if d == 0 || d > MAX_EXPIRY_DAYS => Err("Not a valid expiry"),
        Some(d) if max_days > 0 && d > max_days => Err("Longer than this server allows"),
        Some(d) => Ok(Some(now + i64::from(d) * DAY)),
    }
}

/// Store a new link unless the owner has [`MAX_LINKS_PER_USER`] live ones
/// (one statement). False at the limit.
pub fn create_link(conn: &Connection, l: &Link) -> Result<bool, String> {
    let n = conn
        .execute(
            "INSERT INTO file_links (id, token_sha256, token, owner_hash, owner_login, file_id, created_at, expires_at, password_hash, max_downloads)
             SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10
             WHERE (SELECT COUNT(*) FROM file_links WHERE owner_hash = ?4 AND revoked_at IS NULL) < ?11",
            params![
                l.id,
                token_sha256(&l.token),
                l.token,
                l.owner_hash,
                l.owner_login,
                l.file_id,
                l.created_at,
                l.expires_at,
                l.password_hash,
                l.max_downloads,
                MAX_LINKS_PER_USER
            ],
        )
        .map_err(sql)?;
    Ok(n == 1)
}

/// The link a token names (whatever its state).
pub fn link_by_token(conn: &Connection, token: &str) -> Result<Option<Link>, String> {
    if !token_shape_ok(token) {
        return Ok(None);
    }
    conn.query_row(&format!("SELECT {LINK_COLS} FROM file_links WHERE token_sha256 = ?1"), [token_sha256(token)], link_row)
        .optional()
        .map_err(sql)
}

/// The owner's links that are not revoked, newest first; of one item when
/// `file_id` is given.
pub fn links_of(conn: &Connection, owner_hash: &str, file_id: Option<i64>) -> Result<Vec<Link>, String> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {LINK_COLS} FROM file_links WHERE owner_hash = ?1 AND revoked_at IS NULL AND (?2 IS NULL OR file_id = ?2)
             ORDER BY created_at DESC, id"
        ))
        .map_err(sql)?;
    let rows = stmt.query_map(params![owner_hash, file_id], link_row).map_err(sql)?;
    rows.collect::<Result<_, _>>().map_err(sql)
}

/// Revoke one of the owner's links. The link, if it was theirs and live.
pub fn revoke_link(conn: &Connection, owner_hash: &str, id: &str, now: i64) -> Result<Option<Link>, String> {
    let n = conn
        .execute("UPDATE file_links SET revoked_at = ?3 WHERE id = ?1 AND owner_hash = ?2 AND revoked_at IS NULL", params![id, owner_hash, now])
        .map_err(sql)?;
    if n == 0 {
        return Ok(None);
    }
    conn.query_row(&format!("SELECT {LINK_COLS} FROM file_links WHERE id = ?1"), [id], link_row).optional().map_err(sql)
}

/// Count a download, unless the limit is reached (checked and counted in
/// one statement). False: not counted, the limit is reached.
pub fn count_download(conn: &Connection, id: &str, now: i64) -> Result<bool, String> {
    let n = conn
        .execute(
            "UPDATE file_links SET downloads = downloads + 1, last_access_at = ?2
             WHERE id = ?1 AND (max_downloads IS NULL OR downloads < max_downloads)",
            params![id, now],
        )
        .map_err(sql)?;
    Ok(n == 1)
}

/// A visit: the last access, and whether it is worth a log entry (the first
/// in [`OPENED_LOG_EVERY`]).
pub fn touch_link(conn: &Connection, link: &Link, now: i64) -> Result<bool, String> {
    conn.execute("UPDATE file_links SET last_access_at = ?2 WHERE id = ?1", params![link.id, now]).map_err(sql)?;
    Ok(link.last_access_at.is_none_or(|t| now - t >= OPENED_LOG_EVERY))
}

/// What [`unlock_attempt`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Attempt {
    /// Locked: not counted, and the password must not be checked.
    Locked,
    /// Counted; the password may be checked. `locks`: this attempt locked
    /// the link (a right password lifts that, [`unlock_succeeded`]).
    Counted { locks: bool },
}

/// Count a password attempt *before* the password is checked, unless the
/// link is locked (checked and counted in one statement, so guesses sent
/// together cannot all pass the lock). Every [`LOCK_AFTER`]th attempt in a
/// row locks the link, the first time for 15 minutes and every time after
/// for an hour ([`LOCK_STEPS`]); only a right password starts the count again.
pub fn unlock_attempt(conn: &Connection, id: &str, now: i64) -> Result<Attempt, String> {
    let [first, later] = LOCK_STEPS;
    let locked_until: Option<Option<i64>> = conn
        .query_row(
            "UPDATE file_links SET
               failed_unlocks = failed_unlocks + 1,
               locked_until = CASE WHEN (failed_unlocks + 1) % ?2 = 0
                 THEN ?3 + CASE WHEN failed_unlocks + 1 = ?2 THEN ?4 ELSE ?5 END
                 ELSE locked_until END
             WHERE id = ?1 AND (locked_until IS NULL OR locked_until <= ?3)
             RETURNING locked_until",
            params![id, LOCK_AFTER, now, first, later],
            |r| r.get(0),
        )
        .optional()
        .map_err(sql)?;
    Ok(match locked_until {
        None => Attempt::Locked,
        Some(until) => Attempt::Counted { locks: until.is_some_and(|t| t > now) },
    })
}

/// The right password: the count starts again and a lock its own attempt
/// set is lifted.
pub fn unlock_succeeded(conn: &Connection, id: &str) -> Result<(), String> {
    conn.execute("UPDATE file_links SET failed_unlocks = 0, locked_until = NULL WHERE id = ?1", [id]).map(|_| ()).map_err(sql)
}

// ---------------------------------------------------------------------------
// Shares with users
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct Share {
    pub id: String,
    pub owner_hash: String,
    pub owner_login: String,
    pub file_id: i64,
    pub recipient_hash: String,
    pub recipient_login: String,
    pub created_at: i64,
    pub last_access_at: Option<i64>,
}

const SHARE_COLS: &str = "id, owner_hash, owner_login, file_id, recipient_hash, recipient_login, created_at, last_access_at";

fn share_row(r: &rusqlite::Row) -> rusqlite::Result<Share> {
    Ok(Share {
        id: r.get(0)?,
        owner_hash: r.get(1)?,
        owner_login: r.get(2)?,
        file_id: r.get(3)?,
        recipient_hash: r.get(4)?,
        recipient_login: r.get(5)?,
        created_at: r.get(6)?,
        last_access_at: r.get(7)?,
    })
}

#[derive(Debug, PartialEq)]
pub enum Created {
    New(Share),
    /// Already shared with them: the share there is.
    Exists(Share),
    Limit,
}

/// Share an item with a user (once per item and user), unless the owner has
/// [`MAX_SHARES_PER_USER`].
pub fn create_share(conn: &Connection, s: &Share) -> Result<Created, String> {
    if let Some(old) = conn
        .query_row(
            &format!("SELECT {SHARE_COLS} FROM file_shares WHERE owner_hash = ?1 AND file_id = ?2 AND recipient_hash = ?3"),
            params![s.owner_hash, s.file_id, s.recipient_hash],
            share_row,
        )
        .optional()
        .map_err(sql)?
    {
        return Ok(Created::Exists(old));
    }
    let n = conn
        .execute(
            "INSERT INTO file_shares (id, owner_hash, owner_login, file_id, recipient_hash, recipient_login, created_at)
             SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7
             WHERE (SELECT COUNT(*) FROM file_shares WHERE owner_hash = ?2) < ?8
             ON CONFLICT (owner_hash, file_id, recipient_hash) DO NOTHING",
            params![s.id, s.owner_hash, s.owner_login, s.file_id, s.recipient_hash, s.recipient_login, s.created_at, MAX_SHARES_PER_USER],
        )
        .map_err(sql)?;
    Ok(if n == 1 { Created::New(s.clone()) } else { Created::Limit })
}

/// What the owner shared, newest first; of one item when `file_id` is given.
pub fn shares_of_owner(conn: &Connection, owner_hash: &str, file_id: Option<i64>) -> Result<Vec<Share>, String> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {SHARE_COLS} FROM file_shares WHERE owner_hash = ?1 AND (?2 IS NULL OR file_id = ?2) ORDER BY created_at DESC, id"
        ))
        .map_err(sql)?;
    let rows = stmt.query_map(params![owner_hash, file_id], share_row).map_err(sql)?;
    rows.collect::<Result<_, _>>().map_err(sql)
}

/// What was shared with the user, newest first.
pub fn shares_for(conn: &Connection, recipient_hash: &str) -> Result<Vec<Share>, String> {
    let mut stmt = conn
        .prepare(&format!("SELECT {SHARE_COLS} FROM file_shares WHERE recipient_hash = ?1 ORDER BY created_at DESC, id"))
        .map_err(sql)?;
    let rows = stmt.query_map([recipient_hash], share_row).map_err(sql)?;
    rows.collect::<Result<_, _>>().map_err(sql)
}

/// A share by id, only for its recipient.
pub fn share_for_recipient(conn: &Connection, id: &str, recipient_hash: &str) -> Result<Option<Share>, String> {
    conn.query_row(&format!("SELECT {SHARE_COLS} FROM file_shares WHERE id = ?1 AND recipient_hash = ?2"), params![id, recipient_hash], share_row)
        .optional()
        .map_err(sql)
}

/// Remove a share: its owner revokes it, or its recipient takes it off
/// their list. Nobody else. The share, when it went.
pub fn remove_share(conn: &Connection, id: &str, user_hash: &str) -> Result<Option<Share>, String> {
    let s = conn
        .query_row(
            &format!("SELECT {SHARE_COLS} FROM file_shares WHERE id = ?1 AND (owner_hash = ?2 OR recipient_hash = ?2)"),
            params![id, user_hash],
            share_row,
        )
        .optional()
        .map_err(sql)?;
    if s.is_some() {
        conn.execute("DELETE FROM file_shares WHERE id = ?1", [id]).map_err(sql)?;
    }
    Ok(s)
}

pub fn touch_share(conn: &Connection, id: &str, now: i64) -> Result<(), String> {
    conn.execute("UPDATE file_shares SET last_access_at = ?2 WHERE id = ?1", params![id, now]).map(|_| ()).map_err(sql)
}

// ---------------------------------------------------------------------------
// Users, the log, upkeep
// ---------------------------------------------------------------------------

/// Someone a user may share with: a login Rave knows (any spelling), not
/// disabled or being deleted, whose data is not bound to another mail
/// server (ALLOW_CUSTOM_MAIL_SERVERS). Their `(user_hash, login)`.
pub fn recipient(conn: &Connection, login: &str) -> Result<Option<(String, String)>, String> {
    conn.query_row(
        "SELECT u.user_hash, u.login FROM users u
         WHERE rave_lower(u.login) = rave_lower(?1) AND u.disabled_at IS NULL AND u.deletion_pending_at IS NULL
           AND NOT EXISTS (SELECT 1 FROM custom_host_dirs c WHERE c.user_hash = u.user_hash)
         ORDER BY u.last_login_at DESC LIMIT 1",
        [login.trim()],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
    .map_err(sql)
}

/// Whether the owner may still share: a login with that data directory that
/// is neither disabled nor being deleted.
pub fn owner_active(conn: &Connection, owner_hash: &str) -> Result<bool, String> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM users WHERE user_hash = ?1 AND disabled_at IS NULL AND deletion_pending_at IS NULL)",
        [owner_hash],
        |r| r.get(0),
    )
    .map_err(sql)
}

/// Whether the user's data is bound to another mail server.
pub fn on_custom_server(conn: &Connection, user_hash: &str) -> Result<bool, String> {
    conn.query_row("SELECT EXISTS(SELECT 1 FROM custom_host_dirs WHERE user_hash = ?1)", [user_hash], |r| r.get(0)).map_err(sql)
}

/// One entry of the owner's sharing log.
pub fn log(conn: &Connection, owner_hash: &str, link_id: Option<&str>, share_id: Option<&str>, event: &str, detail: Option<&str>, now: i64) {
    if let Err(e) = conn.execute(
        "INSERT INTO file_share_log (at, owner_hash, link_id, share_id, event, detail) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![now, owner_hash, link_id, share_id, event, detail],
    ) {
        tracing::warn!(error = %e, "Files: could not write the sharing log");
    }
}

/// Drop log entries older than [`LOG_KEEP_SECS`], and links revoked or
/// expired that long ago.
pub fn prune(conn: &Connection, now: i64) -> Result<usize, String> {
    let before = now - LOG_KEEP_SECS;
    let a = conn.execute("DELETE FROM file_share_log WHERE at < ?1", [before]).map_err(sql)?;
    let b = conn
        .execute("DELETE FROM file_links WHERE COALESCE(revoked_at, expires_at, ?2) < ?1", params![before, i64::MAX])
        .map_err(sql)?;
    Ok(a + b)
}

/// Every hour: [`prune`] (with Files on).
pub fn spawn_prune(config: std::sync::Arc<crate::config::AppConfig>, server_db: std::sync::Arc<crate::db::server::ServerDb>) {
    if !config.files_enabled {
        return;
    }
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(3600));
        loop {
            interval.tick().await;
            let now = super::now();
            if let Err(e) = crate::db::server::with_server_db(&server_db, move |c| prune(c, now)).await {
                tracing::warn!(error = %e, "Files: could not prune the sharing log");
            }
        }
    });
}

/// The user's data was deleted (`users::shutdown::delete_user_data`, or the
/// login forgotten): their links, the shares they made and those made with
/// them, and their log. Never on a sign-out, reset or disable. How many rows
/// went.
pub fn forget_user(conn: &Connection, user_hash: &str) -> Result<usize, String> {
    let mut n = conn.execute("DELETE FROM file_links WHERE owner_hash = ?1", [user_hash]).map_err(sql)?;
    n += conn.execute("DELETE FROM file_shares WHERE owner_hash = ?1 OR recipient_hash = ?1", [user_hash]).map_err(sql)?;
    conn.execute("DELETE FROM file_share_log WHERE owner_hash = ?1", [user_hash]).map_err(sql)?;
    Ok(n)
}

/// The data directory `from` became `to` (LOGIN_CASE): the rows follow.
pub fn move_user(conn: &Connection, from: &str, to: &str) -> Result<(), String> {
    for q in [
        "UPDATE file_links SET owner_hash = ?2 WHERE owner_hash = ?1",
        "UPDATE file_shares SET owner_hash = ?2 WHERE owner_hash = ?1",
        "UPDATE file_shares SET recipient_hash = ?2 WHERE recipient_hash = ?1",
        "UPDATE file_share_log SET owner_hash = ?2 WHERE owner_hash = ?1",
    ] {
        conn.execute(q, params![from, to]).map_err(sql)?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Inside the owner's database
// ---------------------------------------------------------------------------

/// The item `id` when it is the shared `root` or inside it, and neither it
/// nor anything above it is in the trash. Anything else is `NotFound`
/// (never `Trashed`: a visitor learns nothing about what is outside).
pub fn within(conn: &Connection, root: i64, id: i64) -> fdb::R<FileRow> {
    let path = fdb::path_of(conn, id).map_err(|_| FilesError::NotFound)?;
    let Some(at) = path.iter().position(|f| f.id == root) else { return Err(FilesError::NotFound) };
    if path[at..].iter().any(|f| f.trashed_at.is_some()) {
        return Err(FilesError::NotFound);
    }
    Ok(path.last().cloned().expect("path_of ends with the item"))
}

/// The path from the shared root down to `id` (both included), names only.
pub fn crumbs_within(conn: &Connection, root: i64, id: i64) -> fdb::R<Vec<(i64, String)>> {
    let path = fdb::path_of(conn, id)?;
    let at = path.iter().position(|f| f.id == root).ok_or(FilesError::NotFound)?;
    Ok(path[at..].iter().map(|f| (f.id, f.name.clone())).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::db::{NewContent, OnExisting};

    fn server() -> Connection {
        let mut c = Connection::open_in_memory().unwrap();
        c.create_scalar_function("rave_lower", 1, rusqlite::functions::FunctionFlags::SQLITE_UTF8, |ctx| {
            Ok(ctx.get::<Option<String>>(0)?.map(|s| s.to_lowercase()))
        })
        .unwrap();
        crate::db::server::run_migrations_for_tests(&mut c);
        c
    }

    fn link(owner: &str, file_id: i64, now: i64) -> Link {
        Link {
            id: new_id(),
            token: new_token(),
            owner_hash: owner.into(),
            owner_login: format!("{owner}@example.com"),
            file_id,
            created_at: now,
            expires_at: None,
            password_hash: None,
            max_downloads: None,
            downloads: 0,
            last_access_at: None,
            failed_unlocks: 0,
            locked_until: None,
            revoked_at: None,
        }
    }

    #[test]
    fn tokens_are_long_random_and_looked_up_by_hash() {
        let a = new_token();
        let b = new_token();
        assert_eq!(a.len(), 43);
        assert_ne!(a, b);
        assert!(token_shape_ok(&a));
        assert!(!token_shape_ok("short"));
        assert!(!token_shape_ok(&format!("{}/", &a[..42])));
        assert_eq!(token_sha256(&a).len(), 64);

        let c = server();
        let l = link("aa", 7, 1000);
        assert!(create_link(&c, &l).unwrap());
        let found = link_by_token(&c, &l.token).unwrap().unwrap();
        assert_eq!(found.id, l.id);
        assert_eq!(found.file_id, 7);
        // The token is never matched by its plain value or a prefix.
        assert!(link_by_token(&c, &b).unwrap().is_none());
        let stored: String = c.query_row("SELECT token_sha256 FROM file_links", [], |r| r.get(0)).unwrap();
        assert_eq!(stored, token_sha256(&l.token));
    }

    #[test]
    fn expiry_revoke_and_download_limit() {
        let c = server();
        let now = 1_800_000_000;
        assert_eq!(expiry(Some(7), 0, now), Ok(Some(now + 7 * DAY)));
        assert_eq!(expiry(None, 0, now), Ok(None));
        assert!(expiry(None, 30, now).is_err());
        assert!(expiry(Some(31), 30, now).is_err());
        assert!(expiry(Some(0), 0, now).is_err());
        assert!(expiry(Some(MAX_EXPIRY_DAYS + 1), 0, now).is_err());

        let mut l = link("aa", 1, now);
        l.expires_at = Some(now + 10);
        l.max_downloads = Some(2);
        assert!(create_link(&c, &l).unwrap());
        let got = link_by_token(&c, &l.token).unwrap().unwrap();
        assert!(got.usable(now));
        assert!(!got.usable(now + 10));
        assert!(count_download(&c, &l.id, now).unwrap());
        assert!(count_download(&c, &l.id, now).unwrap());
        assert!(!count_download(&c, &l.id, now).unwrap());
        assert!(!link_by_token(&c, &l.token).unwrap().unwrap().usable(now));

        let m = link("aa", 2, now);
        create_link(&c, &m).unwrap();
        // Only the owner revokes.
        assert!(revoke_link(&c, "bb", &m.id, now).unwrap().is_none());
        assert!(revoke_link(&c, "aa", &m.id, now).unwrap().is_some());
        assert!(!link_by_token(&c, &m.token).unwrap().unwrap().usable(now));
        assert!(links_of(&c, "aa", Some(2)).unwrap().is_empty());
    }

    #[test]
    fn link_limit_per_user() {
        let c = server();
        for i in 0..MAX_LINKS_PER_USER {
            assert!(create_link(&c, &link("aa", i, 1)).unwrap());
        }
        assert!(!create_link(&c, &link("aa", 0, 1)).unwrap());
        assert!(create_link(&c, &link("bb", 0, 1)).unwrap());
    }

    #[test]
    fn passwords_and_unlock_cookies() {
        let h = hash_password("open sesame").unwrap();
        assert!(h.starts_with("$argon2id$"));
        assert!(verify_password(&h, "open sesame"));
        assert!(!verify_password(&h, "open sesam"));
        assert!(!verify_password("not a hash", "x"));

        let now = 1_800_000_000;
        let v = unlock_value(&h, "L1", now + 60);
        assert!(unlock_ok(&h, "L1", &v, now));
        // Expired, another link, tampered, another password.
        assert!(!unlock_ok(&h, "L1", &v, now + 60));
        assert!(!unlock_ok(&h, "L2", &v, now));
        let (exp, tag) = v.split_once('.').unwrap();
        assert!(!unlock_ok(&h, "L1", &format!("{}.{tag}", exp.parse::<i64>().unwrap() + 1000), now));
        assert!(!unlock_ok(&h, "L1", "garbage", now));
        let h2 = hash_password("open sesame").unwrap();
        assert!(!unlock_ok(&h2, "L1", &v, now));
    }

    #[test]
    fn attempts_are_counted_before_the_check_and_lock_the_link() {
        let c = server();
        let l = link("aa", 1, 1);
        create_link(&c, &l).unwrap();
        let now = 1_800_000_000;
        for _ in 0..LOCK_AFTER - 1 {
            assert_eq!(unlock_attempt(&c, &l.id, now).unwrap(), Attempt::Counted { locks: false });
        }
        assert_eq!(unlock_attempt(&c, &l.id, now).unwrap(), Attempt::Counted { locks: true });
        // Locked: nothing more is counted or may be checked.
        for _ in 0..5 {
            assert_eq!(unlock_attempt(&c, &l.id, now + 1).unwrap(), Attempt::Locked);
        }
        let got = link_by_token(&c, &l.token).unwrap().unwrap();
        assert!(got.locked(now));
        assert!(!got.locked(now + LOCK_STEPS[0]));
        assert_eq!(got.failed_unlocks, LOCK_AFTER);
        // Every further round locks it for an hour, never longer.
        let mut at = now + LOCK_STEPS[0];
        for step in [LOCK_STEPS[1]; 4] {
            for _ in 0..LOCK_AFTER - 1 {
                assert_eq!(unlock_attempt(&c, &l.id, at).unwrap(), Attempt::Counted { locks: false });
            }
            assert_eq!(unlock_attempt(&c, &l.id, at).unwrap(), Attempt::Counted { locks: true });
            assert_eq!(link_by_token(&c, &l.token).unwrap().unwrap().locked_until, Some(at + step));
            assert_eq!(unlock_attempt(&c, &l.id, at + step - 1).unwrap(), Attempt::Locked);
            at += step;
        }
        // A right password ends it: the next lock is short again.
        unlock_succeeded(&c, &l.id).unwrap();
        let got = link_by_token(&c, &l.token).unwrap().unwrap();
        assert_eq!((got.failed_unlocks, got.locked_until), (0, None));
        for _ in 0..LOCK_AFTER {
            unlock_attempt(&c, &l.id, at).unwrap();
        }
        assert_eq!(link_by_token(&c, &l.token).unwrap().unwrap().locked_until, Some(at + LOCK_STEPS[0]));
    }

    #[test]
    fn pictures_inline_only_when_their_bytes_agree() {
        assert!(inline_picture("image/png", b"\x89PNG\r\n\x1a\nrest"));
        assert!(inline_picture("image/jpeg", &[0xFF, 0xD8, 0xFF, 0xE0]));
        assert!(inline_picture("image/gif", b"GIF89a.."));
        assert!(inline_picture("image/webp", b"RIFF\0\0\0\0WEBPVP8 "));
        assert!(!inline_picture("image/png", b"<html><script>"));
        assert!(!inline_picture("image/svg+xml", b"<svg onload=alert(1)>"));
        assert!(!inline_picture("text/html", b"\x89PNG\r\n\x1a\n"));
        assert!(!inline_picture("application/pdf", b"%PDF-1.7"));
    }

    #[test]
    fn shares_once_per_user_and_only_theirs_to_remove() {
        let c = server();
        let s = Share {
            id: new_id(),
            owner_hash: "aa".into(),
            owner_login: "alice@example.com".into(),
            file_id: 3,
            recipient_hash: "bb".into(),
            recipient_login: "bob@example.com".into(),
            created_at: 1,
            last_access_at: None,
        };
        assert!(matches!(create_share(&c, &s).unwrap(), Created::New(_)));
        let again = Share { id: new_id(), ..s.clone() };
        assert_eq!(create_share(&c, &again).unwrap(), Created::Exists(s.clone()));
        assert_eq!(shares_for(&c, "bb").unwrap().len(), 1);
        assert!(share_for_recipient(&c, &s.id, "cc").unwrap().is_none());
        assert!(share_for_recipient(&c, &s.id, "bb").unwrap().is_some());
        assert!(remove_share(&c, &s.id, "cc").unwrap().is_none());
        assert!(remove_share(&c, &s.id, "bb").unwrap().is_some());
        assert!(shares_for(&c, "bb").unwrap().is_empty());
    }

    #[test]
    fn recipients_are_known_active_users_of_this_server() {
        let c = server();
        c.execute_batch(
            "INSERT INTO users (login, user_hash, last_login_at) VALUES ('bob@example.com', 'bb', 1);
             INSERT INTO users (login, user_hash, disabled_at) VALUES ('carol@example.com', 'cc', 5);
             INSERT INTO users (login, user_hash) VALUES ('dave@example.org', 'dd');
             INSERT INTO custom_host_dirs (user_hash, login, imap_host) VALUES ('dd', 'dave@example.org', 'imap.example.org');",
        )
        .unwrap();
        assert_eq!(recipient(&c, " Bob@Example.com ").unwrap(), Some(("bb".into(), "bob@example.com".into())));
        assert_eq!(recipient(&c, "carol@example.com").unwrap(), None);
        assert_eq!(recipient(&c, "dave@example.org").unwrap(), None);
        assert_eq!(recipient(&c, "nobody@example.com").unwrap(), None);
        assert!(owner_active(&c, "bb").unwrap());
        assert!(!owner_active(&c, "cc").unwrap());
        assert!(!owner_active(&c, "zz").unwrap());
        assert!(on_custom_server(&c, "dd").unwrap());
    }

    #[test]
    fn forget_and_move_users() {
        let c = server();
        create_link(&c, &link("aa", 1, 1)).unwrap();
        let s = Share {
            id: new_id(),
            owner_hash: "bb".into(),
            owner_login: "bob@example.com".into(),
            file_id: 3,
            recipient_hash: "aa".into(),
            recipient_login: "alice@example.com".into(),
            created_at: 1,
            last_access_at: None,
        };
        create_share(&c, &s).unwrap();
        move_user(&c, "aa", "a2").unwrap();
        assert_eq!(links_of(&c, "a2", None).unwrap().len(), 1);
        assert_eq!(shares_for(&c, "a2").unwrap().len(), 1);
        assert_eq!(forget_user(&c, "a2").unwrap(), 2);
        assert!(shares_of_owner(&c, "bb", None).unwrap().is_empty());
    }

    #[test]
    fn items_are_reached_only_inside_the_shared_folder() {
        let conn = crate::db::pool::open_test_db();
        let content = NewContent { sha256: "ab".repeat(32), size: 3, mime: "text/plain".into(), created_by: "web".into(), note: None, source: "upload".into() };
        let shared = fdb::create_folder(&conn, None, "Shared", 1).unwrap();
        let sub = fdb::create_folder(&conn, Some(shared.id), "Sub", 1).unwrap();
        let (inside, _) = fdb::add_file(&conn, Some(sub.id), "a.txt", &content, OnExisting::Rename, None, 1).unwrap();
        let (outside, _) = fdb::add_file(&conn, None, "b.txt", &content, OnExisting::Rename, None, 1).unwrap();
        assert_eq!(within(&conn, shared.id, inside.id).unwrap().id, inside.id);
        assert_eq!(within(&conn, shared.id, shared.id).unwrap().id, shared.id);
        assert!(matches!(within(&conn, shared.id, outside.id), Err(FilesError::NotFound)));
        assert!(matches!(within(&conn, sub.id, shared.id), Err(FilesError::NotFound)));
        assert!(matches!(within(&conn, shared.id, 9999), Err(FilesError::NotFound)));
        assert_eq!(crumbs_within(&conn, shared.id, inside.id).unwrap().len(), 3);
        fdb::trash(&conn, sub.id, 2).unwrap();
        assert!(matches!(within(&conn, shared.id, inside.id), Err(FilesError::NotFound)));
    }
}
