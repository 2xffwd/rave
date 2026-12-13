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

/// Registrations that were never used (no consent, no token request) are
/// dropped after this long: an MCP client registers right before it sends the
/// user to sign in.
pub const UNUSED_CLIENT_SECS: i64 = 30 * 60;
/// Clients without a connection are dropped this long after their last use.
pub const IDLE_CLIENT_SECS: i64 = 90 * 24 * 3600;
/// Used codes are kept this long after they expire, to recognise a replay.
const USED_CODE_KEEP_SECS: i64 = 3600;
/// Used refresh tokens kept per connection, to recognise a replay (the
/// newest ones; a refresh token is used once per access token, an hour).
pub const USED_REFRESH_KEEP: i64 = 5;
/// The refresh token just before the live one, presented again this soon
/// while its successor is unused, is refused without revoking the connection
/// (two workers of a client refreshing at once, or an answer lost on the way).
pub const REFRESH_GRACE_SECS: i64 = 60;

/// A registration that was never used and has no connection.
const NEVER_USED: &str = "last_used_at IS NULL AND client_id NOT IN (SELECT oauth_client_id FROM app_tokens WHERE oauth_client_id IS NOT NULL)";

/// Drop registrations no connection uses: never used after
/// [`UNUSED_CLIENT_SECS`], or unused for [`IDLE_CLIENT_SECS`]. Run before a registration.
pub fn prune_clients(conn: &Connection, now: i64) -> Result<usize, String> {
    conn.execute(
        "DELETE FROM oauth_clients
         WHERE client_id NOT IN (SELECT oauth_client_id FROM app_tokens WHERE oauth_client_id IS NOT NULL)
           AND ((last_used_at IS NULL AND created_at < ?1) OR COALESCE(last_used_at, created_at) < ?2)",
        params![now - UNUSED_CLIENT_SECS, now - IDLE_CLIENT_SECS],
    )
    .map_err(sql)
}

/// What [`register_client`] did.
#[derive(Debug, PartialEq)]
pub enum Registered {
    Stored,
    /// The address has as many never-used registrations as allowed.
    AddressFull,
    /// At the cap, and every registration is in use.
    Full,
}

/// Store a client registered from `from` (an address, see
/// `crate::routes::rate_limit_key`), after pruning: unless `from` has
/// `max_from` never-used registrations already; at `max` registrations the
/// oldest never-used one makes room. One write transaction.
pub fn register_client(conn: &Connection, c: &Client, from: &str, max: u32, max_from: u32) -> Result<Registered, String> {
    let uris = serde_json::to_string(&c.redirect_uris).map_err(|e| e.to_string())?;
    super::write_atomic(conn, |tx| {
        prune_clients(tx, c.created_at)?;
        let mine: i64 = tx
            .query_row(&format!("SELECT COUNT(*) FROM oauth_clients WHERE registered_from = ?1 AND {NEVER_USED}"), [from], |r| r.get(0))
            .map_err(sql)?;
        if mine >= i64::from(max_from) {
            return Ok(Registered::AddressFull);
        }
        let all: i64 = tx.query_row("SELECT COUNT(*) FROM oauth_clients", [], |r| r.get(0)).map_err(sql)?;
        if all >= i64::from(max) {
            let evicted = tx
                .execute(
                    &format!(
                        "DELETE FROM oauth_clients WHERE client_id IN
                         (SELECT client_id FROM oauth_clients WHERE {NEVER_USED} ORDER BY created_at, rowid LIMIT ?1)"
                    ),
                    [all - i64::from(max) + 1],
                )
                .map_err(sql)?;
            if evicted == 0 {
                return Ok(Registered::Full);
            }
        }
        tx.execute(
            "INSERT INTO oauth_clients (client_id, client_name, redirect_uris, auth_method, secret_sha256, created_at, registered_from)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![c.client_id, c.client_name, uris, c.auth_method, c.secret_sha256, c.created_at, from],
        )
        .map_err(sql)?;
        Ok(Registered::Stored)
    })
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

/// The scopes of the user's connection with this client, if they have one
/// (a reconnect replaces it).
pub fn grant_scope(conn: &Connection, user_hash: &str, client_id: &str) -> Result<Option<String>, String> {
    conn.query_row(
        "SELECT scope FROM app_tokens WHERE user_hash = ?1 AND oauth_client_id = ?2 ORDER BY created_at DESC LIMIT 1",
        params![user_hash, client_id],
        |r| r.get(0),
    )
    .optional()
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

/// The tokens and names of the connection a code exchange makes.
pub struct NewGrant<'a> {
    pub grant_id: &'a str,
    pub name: &'a str,
    pub client_id: &'a str,
    pub access_sha256: &'a str,
    pub access_expires_at: i64,
    pub refresh_sha256: &'a str,
    pub refresh_expires_at: i64,
    pub now: i64,
}

/// What presenting a code did ([`exchange_code`]).
#[derive(Debug)]
pub enum Exchanged<E> {
    /// The connection was made (for this code), replacing the user's earlier
    /// connections of the client (a reconnect), listed here.
    Created { code: Code, replaced: Vec<String> },
    /// The code failed the caller's check: it is used up all the same.
    Refused(E),
    /// The user has as many app tokens as allowed (the code is used up).
    AtLimit,
    /// Used before: the connection made with it, if any, is revoked (listed here).
    Replayed(Option<String>),
    Unknown,
}

/// Exchange a code, in one write transaction: a used one revokes the
/// connection made with it; a fresh one is used up, checked by `check`, and
/// then makes the connection (replacing the user's earlier one with the same
/// client) with its first access and refresh token, noted on the code.
pub fn exchange_code<E>(
    conn: &Connection,
    code_sha256: &str,
    check: impl FnOnce(&Code) -> Result<(), E>,
    g: &NewGrant,
    max_tokens: u32,
) -> Result<Exchanged<E>, String> {
    let tx = super::write_tx(conn).map_err(sql)?;
    let row = tx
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
    let Some((code, used_at, grant_id)) = row else { return Ok(Exchanged::Unknown) };
    if used_at.is_some() {
        if let Some(grant) = &grant_id {
            revoke_grant(&tx, grant)?;
        }
        tx.commit().map_err(sql)?;
        return Ok(Exchanged::Replayed(grant_id));
    }
    tx.execute("UPDATE oauth_codes SET used_at = ?2 WHERE code_sha256 = ?1", params![code_sha256, g.now]).map_err(sql)?;
    if let Err(e) = check(&code) {
        tx.commit().map_err(sql)?;
        return Ok(Exchanged::Refused(e));
    }
    // A connection takes a token's place; the one it replaces frees one.
    if tokens_without(&tx, &code.user_hash, g.client_id)? >= i64::from(max_tokens) {
        tx.commit().map_err(sql)?;
        return Ok(Exchanged::AtLimit);
    }
    let replaced: Vec<String> = {
        let mut stmt = tx.prepare("SELECT id FROM app_tokens WHERE user_hash = ?1 AND oauth_client_id = ?2").map_err(sql)?;
        let rows = stmt.query_map(params![code.user_hash, g.client_id], |r| r.get(0)).map_err(sql)?;
        rows.collect::<Result<_, _>>().map_err(sql)?
    };
    for id in &replaced {
        tx.execute("DELETE FROM app_tokens WHERE id = ?1", [id]).map_err(sql)?;
    }
    let row = super::app_tokens::NewToken {
        id: g.grant_id,
        user_hash: &code.user_hash,
        login: &code.login,
        name: g.name,
        scope: &code.scope,
        // Never matches a hash: a connection is no rave_ token.
        secret_sha256: "",
        created_at: g.now,
    };
    if !super::app_tokens::create(&tx, &row, max_tokens)? {
        return Err("The token limit changed during the exchange".into());
    }
    tx.execute("UPDATE app_tokens SET oauth_client_id = ?2 WHERE id = ?1", params![g.grant_id, g.client_id]).map_err(sql)?;
    tx.execute("UPDATE oauth_codes SET grant_id = ?2 WHERE code_sha256 = ?1", params![code_sha256, g.grant_id]).map_err(sql)?;
    insert_pair(&tx, g.grant_id, g.client_id, &code.resource, (g.access_sha256, g.access_expires_at, None), (g.refresh_sha256, g.refresh_expires_at), g.now)?;
    touch_client(&tx, g.client_id, g.now)?;
    tx.commit().map_err(sql)?;
    Ok(Exchanged::Created { code, replaced })
}

/// An access token's hash, expiry and scopes (`None`: the connection's), and
/// a refresh token's hash and expiry.
fn insert_pair(
    conn: &Connection,
    grant_id: &str,
    client_id: &str,
    resource: &str,
    access: (&str, i64, Option<&str>),
    refresh: (&str, i64),
    now: i64,
) -> Result<(), String> {
    for (kind, hash, expires, scope) in [("access", access.0, access.1, access.2), ("refresh", refresh.0, refresh.1, None)] {
        conn.execute(
            "INSERT INTO oauth_tokens (token_sha256, kind, grant_id, client_id, resource, created_at, expires_at, scope) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![hash, kind, grant_id, client_id, resource, now, expires, scope],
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
    /// Fewer scopes than the connection's, when a refresh asked for fewer
    /// (RFC 6749 §6); `None`: the connection's.
    pub scope: Option<String>,
}

pub fn find_access(conn: &Connection, token_sha256: &str) -> Result<Option<Access>, String> {
    let row = conn
        .query_row(
            "SELECT t.grant_id, t.resource, t.expires_at, t.scope FROM oauth_tokens t WHERE t.token_sha256 = ?1 AND t.kind = 'access'",
            [token_sha256],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, Option<String>>(3)?)),
        )
        .optional()
        .map_err(sql)?;
    let Some((grant_id, resource, expires_at, scope)) = row else { return Ok(None) };
    let Some(grant) = super::app_tokens::find(conn, &grant_id)?.filter(|g| g.oauth_client_id.is_some()) else { return Ok(None) };
    Ok(Some(Access { grant, resource, expires_at, scope }))
}

/// What presenting a refresh token found.
#[derive(Debug)]
pub enum TakenRefresh {
    /// Valid and unused: its connection and resource.
    Fresh { grant: super::app_tokens::StoredToken, resource: String },
    /// The one just before the live token, again within
    /// [`REFRESH_GRACE_SECS`] while its successor is unused: refused, but
    /// the connection stays.
    JustReplaced,
    /// Exchanged before (stolen, or replayed): the connection, to revoke.
    Reused(String),
    /// Unknown, expired, another client's, or its connection is gone.
    Invalid,
}

/// Look up a refresh token of `client_id` (reading only: [`rotate`] uses it up).
pub fn find_refresh(conn: &Connection, token_sha256: &str, client_id: &str, now: i64) -> Result<TakenRefresh, String> {
    let row = conn
        .query_row(
            "SELECT grant_id, client_id, resource, expires_at, used_at, replaced_by FROM oauth_tokens WHERE token_sha256 = ?1 AND kind = 'refresh'",
            [token_sha256],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, Option<i64>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                ))
            },
        )
        .optional()
        .map_err(sql)?;
    let Some((grant_id, owner, resource, expires_at, used_at, replaced_by)) = row else { return Ok(TakenRefresh::Invalid) };
    if owner != client_id {
        return Ok(TakenRefresh::Invalid);
    }
    if let Some(used_at) = used_at {
        let successor_unused = match replaced_by {
            Some(next) if now - used_at <= REFRESH_GRACE_SECS => conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM oauth_tokens WHERE token_sha256 = ?1 AND kind = 'refresh' AND used_at IS NULL AND expires_at > ?2)",
                    params![next, now],
                    |r| r.get::<_, bool>(0),
                )
                .map_err(sql)?,
            _ => false,
        };
        return Ok(if successor_unused { TakenRefresh::JustReplaced } else { TakenRefresh::Reused(grant_id) });
    }
    if expires_at <= now {
        return Ok(TakenRefresh::Invalid);
    }
    match super::app_tokens::find(conn, &grant_id)? {
        Some(grant) if grant.oauth_client_id.as_deref() == Some(client_id) => Ok(TakenRefresh::Fresh { grant, resource }),
        _ => Ok(TakenRefresh::Invalid),
    }
}

/// What [`rotate`] did.
#[derive(Debug)]
pub enum Rotated {
    Done,
    /// The token was no longer fresh when its turn came (another request
    /// used it meanwhile, or the connection went): what it is now.
    NotFresh(Box<TakenRefresh>),
}

/// Use up a refresh token found fresh by [`find_refresh`] and store the
/// next access token (with `access.2`, fewer scopes, if asked) and refresh
/// token in its place, in one write transaction (a
/// request that used it meanwhile wins); then sweep the connection's expired
/// tokens and all but the newest [`USED_REFRESH_KEEP`] used refresh tokens.
pub fn rotate(
    conn: &Connection,
    token_sha256: &str,
    client_id: &str,
    access: (&str, i64, Option<&str>),
    refresh: (&str, i64),
    now: i64,
) -> Result<Rotated, String> {
    let tx = super::write_tx(conn).map_err(sql)?;
    let (grant_id, resource) = match find_refresh(&tx, token_sha256, client_id, now)? {
        TakenRefresh::Fresh { grant, resource } => (grant.id, resource),
        other => return Ok(Rotated::NotFresh(Box::new(other))),
    };
    tx.execute(
        "UPDATE oauth_tokens SET used_at = ?2, replaced_by = ?3 WHERE token_sha256 = ?1",
        params![token_sha256, now, refresh.0],
    )
    .map_err(sql)?;
    insert_pair(&tx, &grant_id, client_id, &resource, access, refresh, now)?;
    tx.execute(
        "DELETE FROM oauth_tokens WHERE grant_id = ?1 AND (expires_at <= ?2 OR (kind = 'refresh' AND used_at IS NOT NULL AND token_sha256 NOT IN
           (SELECT token_sha256 FROM oauth_tokens WHERE grant_id = ?1 AND kind = 'refresh' AND used_at IS NOT NULL ORDER BY used_at DESC, rowid DESC LIMIT ?3)))",
        params![grant_id, now, USED_REFRESH_KEEP],
    )
    .map_err(sql)?;
    touch_client(&tx, client_id, now)?;
    tx.commit().map_err(sql)?;
    Ok(Rotated::Done)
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

    fn code(client_id: &str, at: i64) -> Code {
        Code {
            client_id: client_id.into(),
            user_hash: "aa11".into(),
            login: "alice@example.com".into(),
            scope: "mail.read".into(),
            redirect_uri: Some("https://client.example.com/cb".into()),
            code_challenge: "x".repeat(43),
            resource: "https://mail.example.com/api/mcp".into(),
            expires_at: at + 60,
        }
    }

    fn grant<'a>(id: &'a str, client_id: &'a str, access: &'a str, refresh: &'a str, now: i64) -> NewGrant<'a> {
        NewGrant {
            grant_id: id,
            name: "Example client",
            client_id,
            access_sha256: access,
            access_expires_at: now + 3600,
            refresh_sha256: refresh,
            refresh_expires_at: now + 86400,
            now,
        }
    }

    fn ok(_: &Code) -> Result<(), ()> {
        Ok(())
    }

    /// A code for `client_id` and its exchange: the connection `id`.
    fn connect(c: &Connection, id: &str, client_id: &str, access: &str, refresh: &str, now: i64, max: u32) -> Result<Exchanged<()>, String> {
        let hash = format!("code-{id}");
        create_code(c, &hash, &code(client_id, now), now)?;
        exchange_code(c, &hash, ok, &grant(id, client_id, access, refresh, now), max)
    }

    fn reg(c: &Connection, id: &str, at: i64, from: &str, max: u32) -> Result<Registered, String> {
        register_client(c, &client(id, at), from, max, 20)
    }

    #[tokio::test]
    async fn codes_are_single_use_and_a_replay_revokes_the_grant() {
        let db = ServerDb::open_in_memory();
        with_server_db(&db, |c| {
            reg(c, "c1", 0, "192.0.2.1", 10)?;
            create_code(c, "h1", &code("c1", 100), 100)?;
            let made = exchange_code(c, "h1", ok, &grant("g1", "c1", "a1", "r1", 101), 10)?;
            assert!(matches!(made, Exchanged::Created { ref replaced, .. } if replaced.is_empty()), "{made:?}");
            assert!(find_access(c, "a1")?.is_some());
            let again = exchange_code(c, "h1", ok, &grant("g2", "c1", "a2", "r2", 102), 10)?;
            assert!(matches!(again, Exchanged::Replayed(Some(ref g)) if g == "g1"), "{again:?}");
            assert!(find_access(c, "a1")?.is_none(), "the replay revoked what the code made");
            assert!(crate::db::app_tokens::find(c, "g2")?.is_none(), "and made nothing");
            assert!(matches!(exchange_code(c, "nope", ok, &grant("g3", "c1", "a3", "r3", 103), 10)?, Exchanged::Unknown));
            Ok(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn a_code_that_fails_the_check_is_used_up() {
        let db = ServerDb::open_in_memory();
        with_server_db(&db, |c| {
            reg(c, "c1", 0, "192.0.2.1", 10)?;
            create_code(c, "h1", &code("c1", 100), 100)?;
            let refused = exchange_code(c, "h1", |_| Err("wrong verifier"), &grant("g1", "c1", "a1", "r1", 101), 10)?;
            assert!(matches!(refused, Exchanged::Refused("wrong verifier")));
            assert!(crate::db::app_tokens::find(c, "g1")?.is_none());
            assert!(matches!(exchange_code(c, "h1", ok, &grant("g1", "c1", "a1", "r1", 102), 10)?, Exchanged::Replayed(None)));
            Ok(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn refresh_rotates_and_reuse_is_detected() {
        let db = ServerDb::open_in_memory();
        with_server_db(&db, |c| {
            reg(c, "c1", 0, "192.0.2.1", 10)?;
            connect(c, "g1", "c1", "a1", "r1", 100, 10)?;
            assert!(matches!(find_refresh(c, "r1", "other", 101)?, TakenRefresh::Invalid), "another client's");
            assert!(matches!(find_refresh(c, "r1", "c1", 101)?, TakenRefresh::Fresh { .. }));
            // Looking does not use it up.
            assert!(matches!(find_refresh(c, "r1", "c1", 101)?, TakenRefresh::Fresh { .. }));
            assert!(matches!(rotate(c, "r1", "c1", ("a2", 4000, None), ("r2", 90000), 101)?, Rotated::Done));
            // A second rotation of the same token (a request racing the first) loses.
            assert!(matches!(rotate(c, "r1", "c1", ("a3", 4000, None), ("r3", 90000), 101)?, Rotated::NotFresh(ref t) if matches!(**t, TakenRefresh::JustReplaced)));
            assert!(find_access(c, "a3")?.is_none());
            // Within the grace window, while r2 is unused: refused, not revoked.
            assert!(matches!(find_refresh(c, "r1", "c1", 101 + REFRESH_GRACE_SECS)?, TakenRefresh::JustReplaced));
            // Later: reuse.
            assert!(matches!(find_refresh(c, "r1", "c1", 102 + REFRESH_GRACE_SECS)?, TakenRefresh::Reused(ref g) if g == "g1"));
            // Once r2 is used, r1 again is reuse even within the window.
            rotate(c, "r2", "c1", ("a4", 4000, None), ("r4", 90000), 105)?;
            assert!(matches!(find_refresh(c, "r1", "c1", 106)?, TakenRefresh::Reused(_)));
            assert!(matches!(find_refresh(c, "r2", "c1", 106)?, TakenRefresh::JustReplaced));
            assert!(revoke_grant(c, "g1")?);
            assert!(find_access(c, "a4")?.is_none(), "the tokens went with the connection");
            assert!(matches!(find_refresh(c, "r4", "c1", 107)?, TakenRefresh::Invalid));
            Ok(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn only_the_newest_used_refresh_tokens_are_kept() {
        let db = ServerDb::open_in_memory();
        with_server_db(&db, |c| {
            reg(c, "c1", 0, "192.0.2.1", 10)?;
            connect(c, "g1", "c1", "a0", "r0", 100, 10)?;
            for i in 1..=20 {
                let (prev, access, next) = (format!("r{}", i - 1), format!("a{i}"), format!("r{i}"));
                assert!(matches!(rotate(c, &prev, "c1", (&access, 100 + i + 3600, None), (&next, 100 + i + 86400), 100 + i)?, Rotated::Done));
            }
            let used: i64 = c
                .query_row("SELECT COUNT(*) FROM oauth_tokens WHERE kind = 'refresh' AND used_at IS NOT NULL", [], |r| r.get(0))
                .map_err(|e| e.to_string())?;
            assert_eq!(used, USED_REFRESH_KEEP);
            assert!(matches!(find_refresh(c, "r19", "c1", 500)?, TakenRefresh::Reused(_)), "a recent one is still recognised");
            assert!(matches!(find_refresh(c, "r20", "c1", 500)?, TakenRefresh::Fresh { .. }));
            Ok(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn reconnecting_replaces_the_connection_and_the_token_limit_holds() {
        let db = ServerDb::open_in_memory();
        with_server_db(&db, |c| {
            reg(c, "c1", 0, "192.0.2.1", 10)?;
            connect(c, "g1", "c1", "a1", "r1", 100, 2)?;
            let again = connect(c, "g2", "c1", "a2", "r2", 101, 2)?;
            assert!(matches!(again, Exchanged::Created { ref replaced, .. } if replaced == &["g1".to_string()]), "{again:?}");
            assert!(find_access(c, "a1")?.is_none());
            assert_eq!(grant_scope(c, "aa11", "c1")?.as_deref(), Some("mail.read"));
            assert_eq!(grant_scope(c, "aa11", "c2")?, None);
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
            assert!(matches!(connect(c, "g3", "c2", "a3", "r3", 102, 2)?, Exchanged::AtLimit));
            assert!(crate::db::app_tokens::find(c, "g3")?.is_none(), "nothing kept");
            assert!(crate::db::app_tokens::find(c, "g2")?.is_some(), "nothing lost");
            Ok(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn revocation_and_pruning() {
        let db = ServerDb::open_in_memory();
        with_server_db(&db, |c| {
            reg(c, "c1", 0, "192.0.2.1", 10)?;
            reg(c, "unused", 0, "192.0.2.1", 10)?;
            connect(c, "g1", "c1", "a1", "r1", 100, 10)?;
            assert_eq!(revoke_token(c, "a1", "other")?, Revoked::Nothing, "only the client's own");
            assert_eq!(revoke_token(c, "a1", "c1")?, Revoked::Access);
            assert!(crate::db::app_tokens::find(c, "g1")?.is_some());
            assert_eq!(revoke_token(c, "r1", "c1")?, Revoked::Grant("g1".into()));
            assert!(crate::db::app_tokens::find(c, "g1")?.is_none());
            connect(c, "g2", "c1", "a2", "r2", 100, 10)?;
            assert_eq!(prune_clients(c, UNUSED_CLIENT_SECS - 10)?, 0, "not yet");
            assert_eq!(prune_clients(c, UNUSED_CLIENT_SECS + 10)?, 1, "the unused one only");
            assert!(find_client(c, "c1")?.is_some() && find_client(c, "unused")?.is_none());
            Ok(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn registrations_are_capped_per_address_and_the_oldest_unused_make_room() {
        let db = ServerDb::open_in_memory();
        with_server_db(&db, |c| {
            // Per address: never-used registrations only.
            for i in 0..3 {
                assert_eq!(register_client(c, &client(&format!("a{i}"), 10 + i), "192.0.2.1", 100, 3)?, Registered::Stored);
            }
            assert_eq!(register_client(c, &client("a3", 20), "192.0.2.1", 100, 3)?, Registered::AddressFull);
            assert_eq!(register_client(c, &client("b0", 20), "2001:db8::", 100, 3)?, Registered::Stored, "another address");
            touch_client(c, "a0", 30)?;
            assert_eq!(register_client(c, &client("a3", 30), "192.0.2.1", 100, 3)?, Registered::Stored, "a0 was used");

            // At the cap: the oldest never-used one goes, never a used one.
            assert_eq!(register_client(c, &client("x", 40), "198.51.100.1", 5, 3)?, Registered::Stored);
            assert!(find_client(c, "a0")?.is_some(), "used: kept");
            assert!(find_client(c, "a1")?.is_none(), "the oldest unused");
            assert!(find_client(c, "x")?.is_some());
            for id in ["a2", "a3", "b0", "x"] {
                touch_client(c, id, 50)?;
            }
            assert_eq!(register_client(c, &client("y", 60), "198.51.100.1", 5, 3)?, Registered::Full, "nothing to evict");
            Ok(())
        })
        .await
        .unwrap();
    }
}
