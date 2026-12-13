//! OAuth for the MCP endpoint in the server database (V013; see
//! `crate::mcp::oauth`): registered clients, authorization codes, and access
//! and refresh tokens. Codes and tokens are kept only as SHA-256 hashes.
//!
//! A user's approval of a client is a row of `app_tokens` with
//! `oauth_client_id` set (a "connection", `crate::db::app_tokens`): its id is
//! the grant id here, and its tokens go when it does (`ON DELETE CASCADE`).

use rusqlite::{Connection, OptionalExtension, params};

fn sql(e: rusqlite::Error) -> String {
    e.to_string()
}

/// A registered client.
#[derive(Debug, Clone)]
pub struct Client {
    pub client_id: String,
    pub client_name: String,
    pub redirect_uris: Vec<String>,
    /// `none`, `client_secret_post` or `client_secret_basic`.
    pub auth_method: String,
    pub secret_sha256: Option<String>,
    pub created_at: i64,
}

/// Registrations that never led to a connection are dropped after this long.
pub const UNUSED_CLIENT_SECS: i64 = 24 * 3600;
/// Clients without a connection are dropped this long after their last use.
pub const IDLE_CLIENT_SECS: i64 = 90 * 24 * 3600;
/// Used codes are kept this long after they expire, to recognise a replay.
const USED_CODE_KEEP_SECS: i64 = 3600;
/// An exchanged refresh token is kept this long, to recognise its reuse.
const USED_REFRESH_KEEP_SECS: i64 = 7 * 24 * 3600;

/// Drop registrations no connection uses: never used after a day, or unused
/// for [`IDLE_CLIENT_SECS`]. Run before a registration.
pub fn prune_clients(conn: &Connection, now: i64) -> Result<usize, String> {
    conn.execute(
        "DELETE FROM oauth_clients
         WHERE client_id NOT IN (SELECT oauth_client_id FROM app_tokens WHERE oauth_client_id IS NOT NULL)
           AND ((last_used_at IS NULL AND created_at < ?1) OR COALESCE(last_used_at, created_at) < ?2)",
        params![now - UNUSED_CLIENT_SECS, now - IDLE_CLIENT_SECS],
    )
    .map_err(sql)
}

/// Store a client unless `max` are registered already (one statement). False at the limit.
pub fn register_client(conn: &Connection, c: &Client, max: u32) -> Result<bool, String> {
    let uris = serde_json::to_string(&c.redirect_uris).map_err(|e| e.to_string())?;
    let n = conn
        .execute(
            "INSERT INTO oauth_clients (client_id, client_name, redirect_uris, auth_method, secret_sha256, created_at)
             SELECT ?1, ?2, ?3, ?4, ?5, ?6 WHERE (SELECT COUNT(*) FROM oauth_clients) < ?7",
            params![c.client_id, c.client_name, uris, c.auth_method, c.secret_sha256, c.created_at, max],
        )
        .map_err(sql)?;
    Ok(n == 1)
}

pub fn find_client(conn: &Connection, client_id: &str) -> Result<Option<Client>, String> {
    let row = conn
        .query_row(
            "SELECT client_id, client_name, redirect_uris, auth_method, secret_sha256, created_at FROM oauth_clients WHERE client_id = ?1",
            [client_id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, i64>(5)?,
                ))
            },
        )
        .optional()
        .map_err(sql)?;
    Ok(row.map(|(client_id, client_name, uris, auth_method, secret_sha256, created_at)| Client {
        client_id,
        client_name,
        redirect_uris: serde_json::from_str(&uris).unwrap_or_default(),
        auth_method,
        secret_sha256,
        created_at,
    }))
}

pub fn touch_client(conn: &Connection, client_id: &str, now: i64) -> Result<(), String> {
    conn.execute("UPDATE oauth_clients SET last_used_at = ?2 WHERE client_id = ?1", params![client_id, now]).map(|_| ()).map_err(sql)
}

/// Whether the user has a connection with this client already (a reconnect replaces it).
pub fn has_grant(conn: &Connection, user_hash: &str, client_id: &str) -> Result<bool, String> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM app_tokens WHERE user_hash = ?1 AND oauth_client_id = ?2)",
        params![user_hash, client_id],
        |r| r.get(0),
    )
    .map_err(sql)
}

/// The user's app tokens and connections, leaving out their connection with
/// this client (which a new one replaces).
pub fn tokens_without(conn: &Connection, user_hash: &str, client_id: &str) -> Result<i64, String> {
    conn.query_row(
        "SELECT COUNT(*) FROM app_tokens WHERE user_hash = ?1 AND (oauth_client_id IS NULL OR oauth_client_id <> ?2)",
        params![user_hash, client_id],
        |r| r.get(0),
    )
    .map_err(sql)
}

/// An authorization code as stored.
#[derive(Debug, Clone)]
pub struct Code {
    pub client_id: String,
    pub user_hash: String,
    pub login: String,
    pub scope: String,
    pub redirect_uri: Option<String>,
    pub code_challenge: String,
    pub resource: String,
    pub expires_at: i64,
}

pub fn create_code(conn: &Connection, code_sha256: &str, c: &Code, now: i64) -> Result<(), String> {
    conn.execute("DELETE FROM oauth_codes WHERE expires_at < ?1", [now - USED_CODE_KEEP_SECS]).map_err(sql)?;
    conn.execute(
        "INSERT INTO oauth_codes (code_sha256, client_id, user_hash, login, scope, redirect_uri, code_challenge, resource, created_at, expires_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![code_sha256, c.client_id, c.user_hash, c.login, c.scope, c.redirect_uri, c.code_challenge, c.resource, now, c.expires_at],
    )
    .map(|_| ())
    .map_err(sql)
}

/// What presenting a code found.
#[derive(Debug)]
pub enum TakenCode {
    /// First use: it is now used up.
    Fresh(Code),
    /// Used before: the connection made with it, if any (to revoke).
    Replayed(Option<String>),
    Unknown,
}

/// Use up a code (atomically: of two requests at once, one gets it).
pub fn take_code(conn: &Connection, code_sha256: &str, now: i64) -> Result<TakenCode, String> {
    let row = conn
        .query_row(
            "SELECT client_id, user_hash, login, scope, redirect_uri, code_challenge, resource, expires_at, used_at, grant_id
             FROM oauth_codes WHERE code_sha256 = ?1",
            [code_sha256],
            |r| {
                Ok((
                    Code {
                        client_id: r.get(0)?,
                        user_hash: r.get(1)?,
                        login: r.get(2)?,
                        scope: r.get(3)?,
                        redirect_uri: r.get(4)?,
                        code_challenge: r.get(5)?,
                        resource: r.get(6)?,
                        expires_at: r.get(7)?,
                    },
                    r.get::<_, Option<i64>>(8)?,
                    r.get::<_, Option<String>>(9)?,
                ))
            },
        )
        .optional()
        .map_err(sql)?;
    let Some((code, used_at, grant_id)) = row else { return Ok(TakenCode::Unknown) };
    if used_at.is_some() {
        return Ok(TakenCode::Replayed(grant_id));
    }
    let n = conn
        .execute("UPDATE oauth_codes SET used_at = ?2 WHERE code_sha256 = ?1 AND used_at IS NULL", params![code_sha256, now])
        .map_err(sql)?;
    if n == 0 {
        // Another request took it meanwhile.
        let grant: Option<String> = conn
            .query_row("SELECT grant_id FROM oauth_codes WHERE code_sha256 = ?1", [code_sha256], |r| r.get(0))
            .optional()
            .map_err(sql)?
            .flatten();
        return Ok(TakenCode::Replayed(grant));
    }
    Ok(TakenCode::Fresh(code))
}

/// A new connection and its first tokens.
pub struct NewGrant<'a> {
    pub grant_id: &'a str,
    pub user_hash: &'a str,
    pub login: &'a str,
    pub name: &'a str,
    pub scope: &'a str,
    pub client_id: &'a str,
    pub resource: &'a str,
    pub code_sha256: &'a str,
    pub access_sha256: &'a str,
    pub access_expires_at: i64,
    pub refresh_sha256: &'a str,
    pub refresh_expires_at: i64,
    pub now: i64,
}

/// What [`create_grant`] did.
#[derive(Debug, PartialEq)]
pub enum GrantOutcome {
    /// Made; the user's earlier connections of this client that it replaced.
    Created(Vec<String>),
    /// The user has as many app tokens as allowed.
    AtLimit,
}

/// Make the connection for a code, replacing the user's earlier one with the
/// same client (a reconnect), with its first access and refresh token; and
/// note it on the code (a replay of the code revokes it). One transaction.
pub fn create_grant(conn: &Connection, g: &NewGrant, max_tokens: u32) -> Result<GrantOutcome, String> {
    let tx = super::write_tx(conn).map_err(sql)?;
    let replaced: Vec<String> = {
        let mut stmt = tx.prepare("SELECT id FROM app_tokens WHERE user_hash = ?1 AND oauth_client_id = ?2").map_err(sql)?;
        let rows = stmt.query_map(params![g.user_hash, g.client_id], |r| r.get(0)).map_err(sql)?;
        rows.collect::<Result<_, _>>().map_err(sql)?
    };
    for id in &replaced {
        tx.execute("DELETE FROM app_tokens WHERE id = ?1", [id]).map_err(sql)?;
    }
    let row = super::app_tokens::NewToken {
        id: g.grant_id,
        user_hash: g.user_hash,
        login: g.login,
        name: g.name,
        scope: g.scope,
        // Never matches a hash: a connection is no rave_ token.
        secret_sha256: "",
        created_at: g.now,
    };
    if !super::app_tokens::create(&tx, &row, max_tokens)? {
        return Ok(GrantOutcome::AtLimit);
    }
    tx.execute("UPDATE app_tokens SET oauth_client_id = ?2 WHERE id = ?1", params![g.grant_id, g.client_id]).map_err(sql)?;
    tx.execute("UPDATE oauth_codes SET grant_id = ?2 WHERE code_sha256 = ?1", params![g.code_sha256, g.grant_id]).map_err(sql)?;
    insert_pair(&tx, g.grant_id, g.client_id, g.resource, (g.access_sha256, g.access_expires_at), (g.refresh_sha256, g.refresh_expires_at), g.now)?;
    tx.commit().map_err(sql)?;
    Ok(GrantOutcome::Created(replaced))
}

fn insert_pair(
    conn: &Connection,
    grant_id: &str,
    client_id: &str,
    resource: &str,
    access: (&str, i64),
    refresh: (&str, i64),
    now: i64,
) -> Result<(), String> {
    for (kind, (hash, expires)) in [("access", access), ("refresh", refresh)] {
        conn.execute(
            "INSERT INTO oauth_tokens (token_sha256, kind, grant_id, client_id, resource, created_at, expires_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![hash, kind, grant_id, client_id, resource, now, expires],
        )
        .map_err(sql)?;
    }
    Ok(())
}

/// An access token that was found (expired or not), with its connection.
#[derive(Debug, Clone)]
pub struct Access {
    pub grant: super::app_tokens::StoredToken,
    pub resource: String,
    pub expires_at: i64,
}

pub fn find_access(conn: &Connection, token_sha256: &str) -> Result<Option<Access>, String> {
    let row = conn
        .query_row(
            "SELECT t.grant_id, t.resource, t.expires_at FROM oauth_tokens t WHERE t.token_sha256 = ?1 AND t.kind = 'access'",
            [token_sha256],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?)),
        )
        .optional()
        .map_err(sql)?;
    let Some((grant_id, resource, expires_at)) = row else { return Ok(None) };
    let Some(grant) = super::app_tokens::find(conn, &grant_id)?.filter(|g| g.oauth_client_id.is_some()) else { return Ok(None) };
    Ok(Some(Access { grant, resource, expires_at }))
}

/// What presenting a refresh token found.
#[derive(Debug)]
pub enum TakenRefresh {
    /// Valid and now used up: its connection and resource.
    Fresh { grant: super::app_tokens::StoredToken, resource: String },
    /// Exchanged before (stolen, or a client that lost the answer): the
    /// connection, to revoke.
    Reused(String),
    /// Unknown, expired, another client's, or its connection is gone.
    Invalid,
}

/// Use up a refresh token of `client_id` (atomically).
pub fn take_refresh(conn: &Connection, token_sha256: &str, client_id: &str, now: i64) -> Result<TakenRefresh, String> {
    let row = conn
        .query_row(
            "SELECT grant_id, client_id, resource, expires_at, used_at FROM oauth_tokens WHERE token_sha256 = ?1 AND kind = 'refresh'",
            [token_sha256],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, Option<i64>>(4)?,
                ))
            },
        )
        .optional()
        .map_err(sql)?;
    let Some((grant_id, owner, resource, expires_at, used_at)) = row else { return Ok(TakenRefresh::Invalid) };
    if owner != client_id {
        return Ok(TakenRefresh::Invalid);
    }
    if used_at.is_some() {
        return Ok(TakenRefresh::Reused(grant_id));
    }
    if expires_at <= now {
        return Ok(TakenRefresh::Invalid);
    }
    let n = conn
        .execute(
            "UPDATE oauth_tokens SET used_at = ?2 WHERE token_sha256 = ?1 AND used_at IS NULL",
            params![token_sha256, now],
        )
        .map_err(sql)?;
    if n == 0 {
        return Ok(TakenRefresh::Reused(grant_id));
    }
    match super::app_tokens::find(conn, &grant_id)? {
        Some(grant) if grant.oauth_client_id.as_deref() == Some(client_id) => Ok(TakenRefresh::Fresh { grant, resource }),
        _ => Ok(TakenRefresh::Invalid),
    }
}

/// The next access and refresh token of a connection (after a refresh), and
/// a sweep of its expired and long-used ones.
pub fn rotate(
    conn: &Connection,
    grant_id: &str,
    client_id: &str,
    resource: &str,
    access: (&str, i64),
    refresh: (&str, i64),
    now: i64,
) -> Result<(), String> {
    conn.execute(
        "DELETE FROM oauth_tokens WHERE grant_id = ?1 AND (expires_at <= ?2 OR (used_at IS NOT NULL AND used_at < ?3))",
        params![grant_id, now, now - USED_REFRESH_KEEP_SECS],
    )
    .map_err(sql)?;
    insert_pair(conn, grant_id, client_id, resource, access, refresh, now)
}

/// Revoke a connection (its tokens go with it). False when it was gone.
pub fn revoke_grant(conn: &Connection, grant_id: &str) -> Result<bool, String> {
    conn.execute("DELETE FROM app_tokens WHERE id = ?1 AND oauth_client_id IS NOT NULL", [grant_id]).map(|n| n == 1).map_err(sql)
}

/// What a revocation request (RFC 7009) found.
#[derive(Debug, PartialEq)]
pub enum Revoked {
    /// A refresh token: its whole connection was revoked.
    Grant(String),
    /// An access token: only it.
    Access,
    /// Not a token of this client: nothing to do.
    Nothing,
}

pub fn revoke_token(conn: &Connection, token_sha256: &str, client_id: &str) -> Result<Revoked, String> {
    let row = conn
        .query_row(
            "SELECT kind, grant_id FROM oauth_tokens WHERE token_sha256 = ?1 AND client_id = ?2",
            params![token_sha256, client_id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()
        .map_err(sql)?;
    match row {
        Some((kind, grant)) if kind == "refresh" => {
            revoke_grant(conn, &grant)?;
            Ok(Revoked::Grant(grant))
        }
        Some(_) => {
            conn.execute("DELETE FROM oauth_tokens WHERE token_sha256 = ?1", [token_sha256]).map_err(sql)?;
            Ok(Revoked::Access)
        }
        None => Ok(Revoked::Nothing),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::server::{ServerDb, with_server_db};

    fn client(id: &str, at: i64) -> Client {
        Client {
            client_id: id.into(),
            client_name: "Example client".into(),
            redirect_uris: vec!["https://client.example.com/cb".into()],
            auth_method: "none".into(),
            secret_sha256: None,
            created_at: at,
        }
    }

    fn code(at: i64) -> Code {
        Code {
            client_id: "c1".into(),
            user_hash: "aa11".into(),
            login: "alice@example.com".into(),
            scope: "mail.read".into(),
            redirect_uri: Some("https://client.example.com/cb".into()),
            code_challenge: "x".repeat(43),
            resource: "https://mail.example.com/api/mcp".into(),
            expires_at: at + 60,
        }
    }

    fn grant<'a>(id: &'a str, code: &'a str, access: &'a str, refresh: &'a str, now: i64) -> NewGrant<'a> {
        NewGrant {
            grant_id: id,
            user_hash: "aa11",
            login: "alice@example.com",
            name: "Example client",
            scope: "mail.read",
            client_id: "c1",
            resource: "https://mail.example.com/api/mcp",
            code_sha256: code,
            access_sha256: access,
            access_expires_at: now + 3600,
            refresh_sha256: refresh,
            refresh_expires_at: now + 86400,
            now,
        }
    }

    #[tokio::test]
    async fn codes_are_single_use_and_a_replay_names_the_grant() {
        let db = ServerDb::open_in_memory();
        with_server_db(&db, |c| {
            register_client(c, &client("c1", 0), 10)?;
            create_code(c, "h1", &code(100), 100)?;
            assert!(matches!(take_code(c, "h1", 101)?, TakenCode::Fresh(_)));
            assert!(matches!(take_code(c, "h1", 102)?, TakenCode::Replayed(None)));
            assert_eq!(create_grant(c, &grant("g1", "h1", "a1", "r1", 102), 10)?, GrantOutcome::Created(vec![]));
            assert!(matches!(take_code(c, "h1", 103)?, TakenCode::Replayed(Some(g)) if g == "g1"));
            assert!(matches!(take_code(c, "nope", 103)?, TakenCode::Unknown));
            Ok(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn refresh_rotates_and_reuse_is_detected() {
        let db = ServerDb::open_in_memory();
        with_server_db(&db, |c| {
            register_client(c, &client("c1", 0), 10)?;
            create_code(c, "h1", &code(100), 100)?;
            create_grant(c, &grant("g1", "h1", "a1", "r1", 100), 10)?;
            assert!(find_access(c, "a1")?.is_some());
            assert!(matches!(take_refresh(c, "r1", "other", 101)?, TakenRefresh::Invalid), "another client's");
            assert!(matches!(take_refresh(c, "r1", "c1", 101)?, TakenRefresh::Fresh { .. }));
            rotate(c, "g1", "c1", "https://mail.example.com/api/mcp", ("a2", 4000), ("r2", 90000), 101)?;
            assert!(matches!(take_refresh(c, "r1", "c1", 102)?, TakenRefresh::Reused(g) if g == "g1"));
            assert!(revoke_grant(c, "g1")?);
            assert!(find_access(c, "a2")?.is_none(), "the tokens went with the connection");
            assert!(matches!(take_refresh(c, "r2", "c1", 103)?, TakenRefresh::Invalid));
            Ok(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn reconnecting_replaces_the_connection_and_the_token_limit_holds() {
        let db = ServerDb::open_in_memory();
        with_server_db(&db, |c| {
            register_client(c, &client("c1", 0), 10)?;
            create_grant(c, &grant("g1", "h1", "a1", "r1", 100), 2)?;
            assert_eq!(create_grant(c, &grant("g2", "h2", "a2", "r2", 101), 2)?, GrantOutcome::Created(vec!["g1".into()]));
            assert!(find_access(c, "a1")?.is_none());
            let badge = crate::db::app_tokens::NewToken {
                id: "b1",
                user_hash: "aa11",
                login: "alice@example.com",
                name: "Badge",
                scope: "unread:read",
                secret_sha256: "00",
                created_at: 1,
            };
            assert!(crate::db::app_tokens::create(c, &badge, 2)?);
            let mut other = grant("g3", "h3", "a3", "r3", 102);
            other.client_id = "c2";
            assert_eq!(create_grant(c, &other, 2)?, GrantOutcome::AtLimit);
            assert!(crate::db::app_tokens::find(c, "g3")?.is_none(), "nothing kept");
            Ok(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn revocation_and_pruning() {
        let db = ServerDb::open_in_memory();
        with_server_db(&db, |c| {
            register_client(c, &client("c1", 0), 10)?;
            register_client(c, &client("unused", 0), 10)?;
            assert!(!register_client(c, &client("third", 0), 2)?, "at the cap");
            create_grant(c, &grant("g1", "h1", "a1", "r1", 100), 10)?;
            assert_eq!(revoke_token(c, "a1", "other")?, Revoked::Nothing, "only the client's own");
            assert_eq!(revoke_token(c, "a1", "c1")?, Revoked::Access);
            assert!(crate::db::app_tokens::find(c, "g1")?.is_some());
            assert_eq!(revoke_token(c, "r1", "c1")?, Revoked::Grant("g1".into()));
            assert!(crate::db::app_tokens::find(c, "g1")?.is_none());
            create_grant(c, &grant("g2", "h2", "a2", "r2", 100), 10)?;
            assert_eq!(prune_clients(c, UNUSED_CLIENT_SECS + 10)?, 1, "the unused one only");
            assert!(find_client(c, "c1")?.is_some() && find_client(c, "unused")?.is_none());
            Ok(())
        })
        .await
        .unwrap();
    }
}
