//! App tokens in the server database (`app_tokens`, V010): narrow bearer
//! tokens for a user's own programs (see `crate::auth::app_tokens`). Only the
//! SHA-256 of a token's secret is kept.

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

/// A token as its owner sees it in Settings (never the secret or its hash).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AppToken {
    pub id: String,
    pub name: String,
    pub scope: String,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
    /// An agent (MCP) token unused for 90 days, or a WebDAV app password
    /// unused for `FILES_WEBDAV_IDLE_DAYS`: it no longer works
    /// (`crate::auth::app_tokens::idle_expired`).
    pub expired: bool,
    /// A connection an app made with OAuth (`crate::mcp::oauth`) rather than
    /// a token made by hand: it has no token to copy, and revoking it
    /// disconnects the app.
    pub oauth: bool,
}

/// What a bearer request needs to check a token.
#[derive(Debug, Clone)]
pub struct StoredToken {
    pub id: String,
    pub name: String,
    pub user_hash: String,
    pub login: String,
    pub scope: String,
    pub secret_sha256: String,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
    /// Set for an OAuth connection (`crate::db::oauth`): the client it is for.
    pub oauth_client_id: Option<String>,
}

pub struct NewToken<'a> {
    pub id: &'a str,
    pub user_hash: &'a str,
    pub login: &'a str,
    pub name: &'a str,
    pub scope: &'a str,
    pub secret_sha256: &'a str,
    pub created_at: i64,
}

fn sql(e: rusqlite::Error) -> String {
    e.to_string()
}

/// Store a new token unless the user has `max` already (one statement, so
/// two requests at once cannot both pass the count). False when at the limit.
pub fn create(conn: &Connection, t: &NewToken, max: u32) -> Result<bool, String> {
    let n = conn
        .execute(
            "INSERT INTO app_tokens (id, user_hash, login, name, scope, secret_sha256, created_at)
             SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7
             WHERE (SELECT COUNT(*) FROM app_tokens WHERE user_hash = ?2) < ?8",
            params![t.id, t.user_hash, t.login, t.name, t.scope, t.secret_sha256, t.created_at, max],
        )
        .map_err(sql)?;
    Ok(n == 1)
}

/// The user's tokens, newest first.
pub fn list(conn: &Connection, user_hash: &str) -> Result<Vec<AppToken>, String> {
    let now = chrono::Utc::now().timestamp();
    let mut stmt = conn
        .prepare(
            "SELECT id, name, scope, created_at, last_used_at, oauth_client_id IS NOT NULL FROM app_tokens
             WHERE user_hash = ?1 ORDER BY created_at DESC, id",
        )
        .map_err(sql)?;
    let rows = stmt
        .query_map([user_hash], |r| {
            let (scope, created_at, last_used_at): (String, i64, Option<i64>) = (r.get(2)?, r.get(3)?, r.get(4)?);
            let expired = crate::auth::app_tokens::idle_expired(&scope, created_at, last_used_at, now);
            Ok(AppToken { id: r.get(0)?, name: r.get(1)?, scope, created_at, last_used_at, expired, oauth: r.get(5)? })
        })
        .map_err(sql)?;
    rows.collect::<Result<_, _>>().map_err(sql)
}

pub fn find(conn: &Connection, id: &str) -> Result<Option<StoredToken>, String> {
    conn.query_row(
        "SELECT id, name, user_hash, login, scope, secret_sha256, created_at, last_used_at, oauth_client_id FROM app_tokens WHERE id = ?1",
        [id],
        |r| {
            Ok(StoredToken {
                id: r.get(0)?,
                name: r.get(1)?,
                user_hash: r.get(2)?,
                login: r.get(3)?,
                scope: r.get(4)?,
                secret_sha256: r.get(5)?,
                created_at: r.get(6)?,
                last_used_at: r.get(7)?,
                oauth_client_id: r.get(8)?,
            })
        },
    )
    .optional()
    .map_err(sql)
}

/// Whether the token still exists (an open badge stream checks now and then).
pub fn exists(conn: &Connection, id: &str) -> Result<bool, String> {
    conn.query_row("SELECT EXISTS(SELECT 1 FROM app_tokens WHERE id = ?1)", [id], |r| r.get(0)).map_err(sql)
}

/// Revoke one of the user's tokens. False if they have none with this id.
pub fn revoke(conn: &Connection, user_hash: &str, id: &str) -> Result<bool, String> {
    conn.execute("DELETE FROM app_tokens WHERE id = ?1 AND user_hash = ?2", params![id, user_hash])
        .map(|n| n == 1)
        .map_err(sql)
}

/// Change the scopes of one of the user's tokens, only if they are still
/// `old` (so two edits at once cannot both pass the caller's checks). False
/// if no such token of theirs, or its scopes changed meanwhile.
pub fn set_scope(conn: &Connection, user_hash: &str, id: &str, old: &str, new: &str) -> Result<bool, String> {
    conn.execute(
        "UPDATE app_tokens SET scope = ?4 WHERE id = ?1 AND user_hash = ?2 AND scope = ?3",
        params![id, user_hash, old, new],
    )
    .map(|n| n == 1)
    .map_err(sql)
}

/// Revoke every token reading this data directory (the user was shut down
/// or deleted), and the OAuth codes not yet exchanged for a connection.
/// Returns how many tokens.
pub fn revoke_user(conn: &Connection, user_hash: &str) -> Result<usize, String> {
    conn.execute("DELETE FROM oauth_codes WHERE user_hash = ?1", [user_hash]).map_err(sql)?;
    conn.execute("DELETE FROM app_tokens WHERE user_hash = ?1", [user_hash]).map_err(sql)
}

/// Revoke the user's MCP tokens (they read mail) and WebDAV app passwords
/// (they read and change files), keeping badge tokens: after the user
/// changes their password in Rave. Their OAuth codes go too,
/// so a code the user allowed before the change makes no connection after it.
pub fn revoke_user_mcp(conn: &Connection, user_hash: &str) -> Result<Vec<String>, String> {
    conn.execute("DELETE FROM oauth_codes WHERE user_hash = ?1", [user_hash]).map_err(sql)?;
    let ids: Vec<(String, String)> = {
        let mut stmt = conn.prepare("SELECT id, scope FROM app_tokens WHERE user_hash = ?1").map_err(sql)?;
        let rows = stmt.query_map([user_hash], |r| Ok((r.get(0)?, r.get(1)?))).map_err(sql)?;
        rows.collect::<Result<_, _>>().map_err(sql)?
    };
    let mut revoked = Vec::new();
    for (id, scope) in ids {
        if crate::auth::app_tokens::revoked_by_password_change(&scope) {
            conn.execute("DELETE FROM app_tokens WHERE id = ?1", [&id]).map_err(sql)?;
            revoked.push(id);
        }
    }
    Ok(revoked)
}

/// Note a use, coarsely: only when the last noted one is `every` seconds old,
/// so an open stream does not write on every tick.
pub fn touch(conn: &Connection, id: &str, now: i64, every: i64) -> Result<(), String> {
    conn.execute(
        "UPDATE app_tokens SET last_used_at = ?2 WHERE id = ?1 AND (last_used_at IS NULL OR last_used_at <= ?2 - ?3)",
        params![id, now, every],
    )
    .map(|_| ())
    .map_err(sql)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::server::{ServerDb, with_server_db};

    fn new<'a>(id: &'a str, user_hash: &'a str, at: i64) -> NewToken<'a> {
        NewToken {
            id,
            user_hash,
            login: "anna@example.com",
            name: "Laptop",
            scope: "unread:read",
            secret_sha256: "00ff",
            created_at: at,
        }
    }

    #[tokio::test]
    async fn create_list_limit_revoke_touch() {
        let db = ServerDb::open_in_memory();
        with_server_db(&db, |c| {
            assert!(create(c, &new("t1", "aa11", 10), 2)?);
            assert!(create(c, &new("t2", "aa11", 20), 2)?);
            assert!(!create(c, &new("t3", "aa11", 30), 2)?, "at the limit");
            assert!(create(c, &new("t4", "bb22", 30), 2)?, "the limit is per user");

            let mine = list(c, "aa11")?;
            assert_eq!(mine.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["t2", "t1"]);
            assert_eq!(find(c, "t1")?.unwrap().secret_sha256, "00ff");

            touch(c, "t1", 1000, 300)?;
            touch(c, "t1", 1100, 300)?;
            assert_eq!(list(c, "aa11")?[1].last_used_at, Some(1000), "not again within 300 s");
            touch(c, "t1", 1300, 300)?;
            assert_eq!(list(c, "aa11")?[1].last_used_at, Some(1300));

            assert!(!set_scope(c, "bb22", "t2", "unread:read", "mail.read")?, "only the owner changes scopes");
            assert!(!set_scope(c, "aa11", "t2", "mail.read", "calendar.read")?, "only from the scopes it has");
            assert!(set_scope(c, "aa11", "t2", "unread:read", "mail.read")?);
            assert_eq!(find(c, "t2")?.unwrap().scope, "mail.read");

            assert!(!revoke(c, "bb22", "t1")?, "only the owner revokes");
            assert!(revoke(c, "aa11", "t1")?);
            assert!(!exists(c, "t1")?);
            assert_eq!(revoke_user(c, "aa11")?, 1);
            assert!(list(c, "aa11")?.is_empty());
            assert!(exists(c, "t4")?);
            Ok(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn a_password_change_revokes_mcp_tokens_only() {
        let db = ServerDb::open_in_memory();
        with_server_db(&db, |c| {
            assert!(create(c, &new("badge", "aa11", 10), 10)?);
            assert!(create(c, &NewToken { scope: "mail.read calendar.read", ..new("agent", "aa11", 20) }, 10)?);
            assert!(create(c, &NewToken { scope: "mail.read", ..new("other", "bb22", 20) }, 10)?);
            assert!(create(c, &NewToken { scope: "files:webdav", ..new("laptop", "aa11", 30) }, 10)?);
            let code = |user: &str| crate::db::oauth::Code {
                client_id: "c1".into(),
                user_hash: user.into(),
                login: "anna@example.com".into(),
                scope: "mail.read".into(),
                redirect_uri: None,
                code_challenge: "x".repeat(43),
                resource: "https://mail.example.com/api/mcp".into(),
                expires_at: 100,
            };
            crate::db::oauth::create_code(c, "code-a", &code("aa11"), 10)?;
            crate::db::oauth::create_code(c, "code-b", &code("bb22"), 10)?;
            assert_eq!(revoke_user_mcp(c, "aa11")?, ["agent", "laptop"]);
            let codes: Vec<String> = {
                let mut st = c.prepare("SELECT user_hash FROM oauth_codes").map_err(sql)?;
                st.query_map([], |r| r.get(0)).map_err(sql)?.collect::<Result<_, _>>().map_err(sql)?
            };
            assert_eq!(codes, ["bb22"], "the user's codes not yet exchanged go too");
            assert!(exists(c, "badge")? && exists(c, "other")?);
            assert!(!exists(c, "agent")?);
            assert_eq!(find(c, "badge")?.unwrap().name, "Laptop");
            revoke_user(c, "bb22")?;
            let left: i64 = c.query_row("SELECT COUNT(*) FROM oauth_codes", [], |r| r.get(0)).map_err(sql)?;
            assert_eq!(left, 0, "and with every token of a user shut down");
            Ok(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn agent_tokens_unused_for_ninety_days_list_as_expired() {
        let db = ServerDb::open_in_memory();
        let now = chrono::Utc::now().timestamp();
        let old = now - crate::auth::app_tokens::MCP_IDLE_EXPIRY_SECS - 60;
        with_server_db(&db, move |c| {
            assert!(create(c, &NewToken { scope: "mail.read", ..new("stale", "aa11", old) }, 10)?);
            assert!(create(c, &NewToken { scope: "mail.read", ..new("used", "aa11", old) }, 10)?);
            assert!(create(c, &new("badge", "aa11", old), 10)?);
            touch(c, "used", now - 3600, 300)?;
            let tokens = list(c, "aa11")?;
            let expired = |id: &str| tokens.iter().find(|t| t.id == id).unwrap().expired;
            assert!(expired("stale"));
            assert!(!expired("used"), "used recently");
            assert!(!expired("badge"), "badge tokens do not expire");
            Ok(())
        })
        .await
        .unwrap();
    }
}
