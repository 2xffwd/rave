//! Which data directory a login uses. Two-step verification, passkeys and
//! everything else Rave keeps about a person live in `DATA_DIR/<hash>`, so
//! sign-in must find the same directory for every spelling the mail server
//! accepts, or another spelling would reach the mailbox without its second
//! factor.
//!
//! On the configured mail server (IMAP_HOST) a login is looked up without
//! case:
//!
//! 1. the directory named by the login as LOGIN_CASE keys it (as typed with
//!    `exact`, in lower case with `lower`), else the one named by the login
//!    as typed (made before LOGIN_CASE=lower; moved at the next sign-in);
//! 2. otherwise the one directory that exists among the lower-case login's
//!    and those the server database recorded for any spelling of the login;
//!    several are an error an administrator must resolve (`Ambiguous`);
//! 3. otherwise a new one, named by the lower-case login.
//!
//! When the directory found in (1) has no second factor but another
//! spelling's directory has, sign-in is refused (`Ambiguous`) too: the
//! account must never be reachable without the factor its owner enrolled.
//!
//! With LOGIN_CASE=lower a directory found under another name is moved to the
//! lower-case login's at the next sign-in (`settle`), as before.
//!
//! A login on another mail server (ALLOW_CUSTOM_MAIL_SERVERS: any host, port
//! or TLS setting other than IMAP_HOST, IMAP_PORT and TLS_ENABLED together)
//! gets a directory bound to the login *and* the server ([`custom_host_hash`]):
//! anyone can run a mail server that accepts any password for any address,
//! so the address alone must not open its owner's data. A directory from
//! before that binding (named by the login alone) is used only when the
//! server database records it for that server (`server-db bind-host`).
//!
//! Directories made before the server database recorded sign-ins are found by
//! [`backfill_logins`] at start, from the addresses in their identities.

use std::collections::HashSet;
use std::path::Path;

use super::shutdown::{UserServices, close_pool, close_search_index, rename_user_dir, shutdown_user};
use crate::auth::user_data::hash_email;
use crate::config::AppConfig;
use crate::db::server::{self, ServerDb};

/// Which mail server a sign-in is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    /// IMAP_HOST, IMAP_PORT and TLS_ENABLED.
    Configured,
    /// Another server, ALLOW_CUSTOM_MAIL_SERVERS.
    Custom(CustomServer),
}

/// A mail server other than the configured one: the host (lower case), the
/// port and whether TLS is used. All three tell servers apart: another port
/// on the same host may be someone else's server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomServer {
    pub host: String,
    pub port: u16,
    pub tls: bool,
}

impl CustomServer {
    pub fn new(host: &str, port: u16, tls: bool) -> Self {
        CustomServer { host: host.trim().to_lowercase(), port, tls }
    }
}

impl std::fmt::Display for CustomServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{} ({})", self.host, self.port, if self.tls { "TLS" } else { "plain" })
    }
}

impl Scope {
    /// The scope of a sign-in to the IMAP server `host`:`port`, with TLS or not.
    pub fn for_server(config: &AppConfig, host: &str, port: u16, tls: bool) -> Self {
        if config.is_configured_server(host, port, tls) { Scope::Configured } else { Scope::Custom(CustomServer::new(host, port, tls)) }
    }
}

/// The data directory a sign-in reads before the password is checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolution {
    pub hash: String,
    /// Whether it exists now (a new login's is made after every check passed).
    pub exists: bool,
    pub scope: Scope,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ResolveError {
    /// More than one directory could be the login's, or the one found lacks
    /// the second factor another has. An administrator must remove (or
    /// merge) the extra directories; the hashes are logged.
    Ambiguous(Vec<String>),
    /// Reading the server database or a user database failed (fail closed).
    Failed(String),
}

impl std::fmt::Display for ResolveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Ambiguous(h) => write!(f, "several data directories could belong to this login: {}", h.join(", ")),
            Self::Failed(e) => write!(f, "{e}"),
        }
    }
}

/// The data directory of `login` on the mail server `server` (not the
/// configured one): bound to the host, the port and TLS.
pub fn custom_host_hash(login: &str, server: &CustomServer) -> String {
    hash_email(&format!(
        "rave-custom-server\n{}\n{}\n{}\n{}",
        server.host,
        server.port,
        if server.tls { "tls" } else { "plain" },
        login.trim().to_lowercase()
    ))
}

/// The name a directory on another mail server had before the binding
/// included the port and TLS (host and login only). Never used for sign-in;
/// `server-db bind-host` finds such a directory to bind it again.
pub fn legacy_custom_host_hash(login: &str, host: &str) -> String {
    hash_email(&format!("rave-custom-host\n{}\n{}", host.trim().to_lowercase(), login.trim().to_lowercase()))
}

/// Whether `login` is a full address: `local@domain`, one `@`, neither part
/// empty, no white space (LOGIN_REQUIRE_ADDRESS).
pub fn is_address(login: &str) -> bool {
    match login.split_once('@') {
        Some((local, domain)) => {
            !local.is_empty()
                && !domain.is_empty()
                && !domain.contains('@')
                && !login.chars().any(char::is_whitespace)
        }
        None => false,
    }
}

fn exists(data_dir: &str, hash: &str) -> bool {
    std::fs::symlink_metadata(Path::new(data_dir).join(hash)).is_ok()
}

fn push_unique(list: &mut Vec<String>, h: String) {
    if !list.contains(&h) {
        list.push(h);
    }
}

/// Whether the directory's database has any second factor (TOTP, a
/// second-factor or a passwordless passkey), read-only: nothing is created
/// or migrated. A directory without a database has none.
pub(crate) fn has_any_factor(data_dir: &str, hash: &str) -> Result<bool, String> {
    let db = Path::new(data_dir).join(hash).join("db.sqlite");
    if !db.exists() {
        return Ok(false);
    }
    let conn = rusqlite::Connection::open_with_flags(
        &db,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("Could not open {hash}: {e}"))?;
    let _ = conn.busy_timeout(std::time::Duration::from_secs(2));
    match crate::db::mfa::has_any_factor(&conn) {
        Ok(v) => Ok(v),
        // A database from before two-step verification existed has none.
        Err(e) if e.contains("no such table") => Ok(false),
        Err(e) => Err(e),
    }
}

/// The directory sign-in uses for `login` (see the module docs). Never
/// creates or moves anything.
pub async fn resolve(config: &AppConfig, server_db: &ServerDb, login: &str, scope: Scope) -> Result<Resolution, ResolveError> {
    let data_dir = config.data_dir.clone();
    let lower_h = hash_email(&login.trim().to_lowercase());
    let typed = hash_email(login);
    match scope {
        Scope::Custom(srv) => {
            let scoped = custom_host_hash(login, &srv);
            let scope = Scope::Custom(srv.clone());
            if exists(&data_dir, &scoped) {
                return Ok(Resolution { hash: scoped, exists: true, scope });
            }
            // A directory from before the binding, bound to this server.
            let (l, s) = (login.to_string(), srv.clone());
            let bound = server::with_server_db(server_db, move |c| server::custom_host_dirs_for(c, &l, &s.host, s.port, s.tls))
                .await
                .map_err(ResolveError::Failed)?;
            let owned: Vec<String> = bound.into_iter().filter(|h| *h != scoped && exists(&data_dir, h)).collect();
            match owned.as_slice() {
                [] => Ok(Resolution { hash: scoped, exists: false, scope }),
                [one] => Ok(Resolution { hash: one.clone(), exists: true, scope }),
                _ => Err(ResolveError::Ambiguous(owned)),
            }
        }
        Scope::Configured => {
            let key = config.user_hash(login);
            let (candidates, orphaned) = configured_candidates(config, server_db, login).await.map_err(ResolveError::Failed)?;
            tokio::task::spawn_blocking(move || {
                // A directory left by a removed login must not become this
                // one's (nor be made again under its name): an administrator
                // removes it first.
                let left: Vec<String> = orphaned.into_iter().filter(|h| exists(&data_dir, h)).collect();
                if !left.is_empty() {
                    return Err(ResolveError::Ambiguous(left));
                }
                let existing: Vec<String> = candidates.iter().filter(|h| exists(&data_dir, h)).cloned().collect();
                let chosen = if existing.contains(&key) {
                    key
                } else if existing.contains(&typed) {
                    typed
                } else {
                    match existing.as_slice() {
                        [] => return Ok(Resolution { hash: lower_h, exists: false, scope: Scope::Configured }),
                        [one] => one.clone(),
                        _ => return Err(ResolveError::Ambiguous(existing)),
                    }
                };
                let others: Vec<&String> = existing.iter().filter(|h| **h != chosen).collect();
                if !others.is_empty() && !has_any_factor(&data_dir, &chosen).map_err(ResolveError::Failed)? {
                    for other in &others {
                        if has_any_factor(&data_dir, other).map_err(ResolveError::Failed)? {
                            return Err(ResolveError::Ambiguous(existing));
                        }
                    }
                }
                Ok(Resolution { hash: chosen, exists: true, scope: Scope::Configured })
            })
            .await
            .map_err(|e| ResolveError::Failed(format!("Directory lookup panicked: {e}")))?
        }
    }
}

/// The directories that could be the login's on the configured server: the
/// names of its spellings and those the server database recorded for any
/// spelling, without directories bound to another mail server. The second
/// list: those among them left behind by a removed login.
async fn configured_candidates(config: &AppConfig, server_db: &ServerDb, login: &str) -> Result<(Vec<String>, Vec<String>), String> {
    let mut base = Vec::new();
    push_unique(&mut base, config.user_hash(login));
    push_unique(&mut base, hash_email(login));
    push_unique(&mut base, hash_email(&login.trim().to_lowercase()));
    let l = login.to_string();
    server::with_server_db(server_db, move |c| {
        let mut all = base;
        for h in server::hashes_for_login(c, &l)?.into_iter().chain(server::orphaned_for_login(c, &l)?) {
            push_unique(&mut all, h);
        }
        let (mut ours, mut orphaned) = (Vec::new(), Vec::new());
        for h in all {
            if server::is_orphaned(c, &h)? {
                orphaned.push(h);
            } else if server::custom_host_of(c, &h)?.is_none() {
                ours.push(h);
            }
        }
        Ok((ours, orphaned))
    })
    .await
}

/// Every data directory on disk that could be the login's on the configured
/// server (`rav-email-server user-dirs <login>`; removing a user removes
/// them all), including any left by an earlier user of the login.
pub async fn existing_dirs(config: &AppConfig, server_db: &ServerDb, login: &str) -> Result<Vec<String>, String> {
    let (mut all, orphaned) = configured_candidates(config, server_db, login).await?;
    all.extend(orphaned);
    Ok(all.into_iter().filter(|h| exists(&config.data_dir, h)).collect())
}

/// The login was removed (`server-db forget|purged`, a purge): its rows are
/// about to go. Directories of it still on disk are recorded as left behind
/// (never attributed to the login again, see V012) and returned, for the
/// caller to warn about. Run in the server database's closure, before the
/// rows go.
pub fn orphan_leftovers(conn: &rusqlite::Connection, data_dir: &str, login: &str, now: i64) -> Result<Vec<String>, String> {
    let mut all = Vec::new();
    push_unique(&mut all, hash_email(login));
    push_unique(&mut all, hash_email(&login.trim().to_lowercase()));
    for h in server::hashes_for_login(conn, login)? {
        push_unique(&mut all, h);
    }
    let mut left = Vec::new();
    for h in all {
        if exists(data_dir, &h) && server::custom_host_of(conn, &h)?.is_none() {
            server::orphan_dir(conn, &h, &login.trim().to_lowercase(), now)?;
            left.push(h);
        }
    }
    Ok(left)
}

/// `rav-email-server user-dir <login>`: the directory sign-in to the
/// configured server would use now.
pub async fn user_dir(config: &AppConfig, server_db: &ServerDb, login: &str) -> Result<std::path::PathBuf, ResolveError> {
    let r = resolve(config, server_db, login, Scope::Configured).await?;
    Ok(Path::new(&config.data_dir).join(r.hash))
}

/// Every check of a sign-in passed: the data directory it uses from now on.
/// With LOGIN_CASE=lower a directory found under another name (`resolved`)
/// is moved to the lower-case login's first (the old one shut down, so
/// nothing has it open). When both exist the lower-case one is used and the
/// other left as it is, with a warning.
pub async fn settle(ctx: &UserServices, config: &AppConfig, login: &str, resolved: &Resolution) -> Result<String, String> {
    if resolved.scope != Scope::Configured || !config.lower_logins() || !resolved.exists {
        return Ok(resolved.hash.clone());
    }
    let key = config.user_hash(login);
    let from = resolved.hash.clone();
    if from == key {
        return Ok(key);
    }
    let data_dir = Path::new(&ctx.data_dir);
    let present = |h: &str| std::fs::symlink_metadata(data_dir.join(h)).is_ok();
    if !present(&from) {
        return Ok(key);
    }
    if present(&key) {
        tracing::warn!(
            user = %key,
            other = %from,
            "LOGIN_CASE=lower: data directories exist for the lower-case login and another spelling; \
             using the lower-case one, the other is left as it is"
        );
        return Ok(key);
    }

    // Nothing may keep the old directory open, or open it again, while it moves.
    shutdown_user(ctx, &from).await;
    let gate = ctx.db_pool_manager.gate();
    if !gate.begin_delete(&from) {
        return Err("The data directory is being moved or deleted already".to_string());
    }
    close_search_index(ctx, &from).await;
    close_pool(&ctx.db_pool_manager, &from).await;
    let (dir, files, f, to) = (ctx.data_dir.clone(), ctx.files_dir.clone(), from.clone(), key.clone());
    let moved = tokio::task::spawn_blocking(move || rename_user_dir(Path::new(&dir), files.as_deref().map(Path::new), &f, &to))
        .await
        .map_err(|e| format!("Moving the data directory failed: {e}"))
        .and_then(|r| r);
    if present(&from) {
        // Not moved: the directory is still the user's, and sign-in must be
        // able to read it next time.
        gate.abort_delete(&from);
    } else {
        // The old name stays closed: nothing may create it again.
        gate.end_delete(&from);
    }
    moved?;

    let (f, to) = (from.clone(), key.clone());
    if let Err(e) = server::with_server_db(&ctx.server_db, move |c| server::move_user_hash(c, &f, &to)).await {
        tracing::warn!(error = %e, "Could not update the server database for a moved data directory");
    }
    tracing::info!(user = %key, from = %from, "LOGIN_CASE=lower: data directory moved to the lower-case login");
    Ok(key)
}

/// A sign-in passed every check and is about to make the directory
/// `user_hash` of the configured server (it did not exist): it is no longer
/// one left behind by a removed login (`server::claim_dir`). An error means
/// the directory must not be made now (the next sign-in would find it left
/// behind and refuse).
pub async fn claim_new_dir(server_db: &ServerDb, scope: &Scope, user_hash: &str) -> Result<(), String> {
    if *scope != Scope::Configured {
        return Ok(());
    }
    let hash = user_hash.to_string();
    server::with_server_db(server_db, move |c| server::claim_dir(c, &hash)).await
}

/// A sign-in passed every check and uses `user_hash`: note it in the server
/// database (the configured server's users, or the directory's binding to
/// another mail server). A failure costs only the record, so it is logged.
pub async fn record(server_db: &ServerDb, config: &AppConfig, login: &str, scope: &Scope, user_hash: &str) {
    match scope {
        Scope::Configured => super::record_login(server_db, &config.login_key(login), user_hash).await,
        Scope::Custom(srv) => {
            let (login, srv, hash) = (login.trim().to_lowercase(), srv.clone(), user_hash.to_string());
            let now = chrono::Utc::now().timestamp();
            if let Err(e) = server::with_server_db(server_db, move |c| {
                server::bind_custom_host(c, &hash, &login, &srv.host, srv.port, srv.tls, now)
            })
            .await
            {
                tracing::warn!(error = %e, "Could not record the custom mail server's data directory");
            }
        }
    }
}

/// The server database key of [`revoke_custom_server_tokens`].
const CUSTOM_TOKENS_REVOKED: &str = "custom_server_tokens_revoked";

/// Once, at start (the server database remembers): the app and AI agent
/// tokens of every data directory that was ever used with another mail
/// server than the configured one are revoked. Such a directory was bound
/// to the host alone, so a server on another port of that host (anyone's)
/// could reach it and make tokens there; tokens outlive the session that
/// made them. Their owners make new ones. Returns the directories and how
/// many tokens went, or `None` when it ran before.
///
/// Sign-ins on another server from before the server database recorded them
/// (Rave 0.8 and older, when such a sign-in used the directory named by the
/// address alone) left no record: CHANGELOG.md asks operators who had
/// ALLOW_CUSTOM_MAIL_SERVERS on to revoke tokens themselves.
pub async fn revoke_custom_server_tokens(server_db: &ServerDb) -> Result<Option<(Vec<String>, usize)>, String> {
    server::with_server_db(server_db, |c| {
        if server::meta(c, CUSTOM_TOKENS_REVOKED)?.is_some() {
            return Ok(None);
        }
        let hashes = server::custom_host_hashes(c)?;
        let mut revoked = 0;
        let mut touched = Vec::new();
        for h in &hashes {
            let n = crate::db::app_tokens::revoke_user(c, h)?;
            if n > 0 {
                revoked += n;
                touched.push(h.clone());
            }
        }
        let now = chrono::Utc::now().timestamp();
        if revoked > 0 {
            let detail = format!("tokens={revoked} directories={}", touched.join(","));
            server::log_admin_action(c, now, "(startup)", "revoke_custom_server_tokens", None, Some(&detail))?;
        }
        server::set_meta(c, CUSTOM_TOKENS_REVOKED, &now.to_string())?;
        Ok(Some((touched, revoked)))
    })
    .await
}

/// At start: data directories the server database does not know (made
/// before it recorded sign-ins) get a row when one of the addresses in
/// their identities hashes to the directory's name, which proves the login
/// it was made for. Those left are returned (and logged by the caller):
/// sign-in cannot tell whose they are, so another spelling of their login
/// would get a new directory. Returns (recorded, unattributed).
pub async fn backfill_logins(data_dir: &str, server_db: &ServerDb) -> Result<(usize, Vec<String>), String> {
    let known = server::with_server_db(server_db, server::known_hashes).await?;
    let dir = data_dir.to_string();
    let (found, unknown) = tokio::task::spawn_blocking(move || {
        let mut found = Vec::new();
        let mut unknown = Vec::new();
        let Ok(entries) = std::fs::read_dir(&dir) else { return (found, unknown) };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.len() != 64 || !name.bytes().all(|b| b.is_ascii_hexdigit()) || known.contains(&name) {
                continue;
            }
            if !entry.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            match login_of(&entry.path().join("db.sqlite"), &name) {
                Some(login) => found.push((login, name)),
                None => unknown.push(name),
            }
        }
        unknown.sort();
        (found, unknown)
    })
    .await
    .map_err(|e| format!("Scanning the data directory failed: {e}"))?;
    let recorded = server::with_server_db(server_db, move |c| {
        let mut n = 0;
        for (login, hash) in &found {
            if server::record_known_login(c, login, hash)? {
                n += 1;
            }
        }
        Ok(n)
    })
    .await?;
    Ok((recorded, unknown))
}

/// The login a directory was made for, from the addresses in its
/// identities: the one whose hash is the directory's name.
fn login_of(db: &Path, name: &str) -> Option<String> {
    if !db.exists() {
        return None;
    }
    let conn = rusqlite::Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    let mut stmt = conn.prepare("SELECT email FROM identities").ok()?;
    let emails: Vec<String> = stmt.query_map([], |r| r.get(0)).ok()?.flatten().collect();
    let mut seen = HashSet::new();
    emails
        .into_iter()
        .flat_map(|e| [e.clone(), e.trim().to_string(), e.trim().to_lowercase()])
        .filter(|c| seen.insert(c.clone()))
        .find(|c| hash_email(c) == name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::user_data::provision_user_data;
    use crate::db;
    use crate::users::shutdown::tests::env;

    fn config(data_dir: &str, mode: &str) -> AppConfig {
        figment::Figment::new()
            .merge(("data_dir", data_dir))
            .merge(("login_case", mode))
            .merge(("imap_host", "imap.example.com"))
            .extract()
            .unwrap()
    }

    /// A setting in the user's database, to tell directories apart.
    async fn mark(ctx: &UserServices, user_hash: &str, value: &'static str) {
        db::pool::with_user_db(&ctx.db_pool_manager, user_hash, move |c| {
            c.execute("INSERT OR REPLACE INTO user_meta (key, value) VALUES ('test_mark', ?1)", [value])
                .map(|_| ())
                .map_err(|e| e.to_string())
        })
        .await
        .unwrap();
    }

    async fn read_mark(ctx: &UserServices, user_hash: &str) -> Option<String> {
        db::pool::with_user_db(&ctx.db_pool_manager, user_hash, |c| {
            Ok(c.query_row("SELECT value FROM user_meta WHERE key = 'test_mark'", [], |r| r.get(0)).ok())
        })
        .await
        .unwrap()
    }

    async fn hash_of(config: &AppConfig, db: &ServerDb, login: &str) -> Result<String, ResolveError> {
        resolve(config, db, login, Scope::Configured).await.map(|r| r.hash)
    }

    fn enrol_totp(data_dir: &str, user_hash: &str) {
        let conn = rusqlite::Connection::open(Path::new(data_dir).join(user_hash).join("db.sqlite")).unwrap();
        db::mfa::upsert_totp_secret(&conn, &[1u8; 16], &[2u8; 12]).unwrap();
    }

    #[tokio::test]
    async fn exact_mode_finds_the_directory_of_any_spelling() {
        let e = env();
        let config = config(&e.ctx.data_dir, "exact");
        let typed = hash_email("Carol@example.com");
        provision_user_data(&e.ctx.data_dir, &typed).unwrap();
        // Not recorded in the server database (nor found at start): another
        // spelling cannot be told apart from a new login...
        assert_eq!(hash_of(&config, &e.ctx.server_db, "carol@example.com").await.unwrap(), hash_email("carol@example.com"));
        // ...until the sign-in that made it is recorded.
        crate::users::record_login(&e.ctx.server_db, "Carol@example.com", &typed).await;
        for login in ["Carol@example.com", "carol@example.com", "CAROL@EXAMPLE.COM"] {
            assert_eq!(hash_of(&config, &e.ctx.server_db, login).await.unwrap(), typed, "{login}");
            let r = resolve(&config, &e.ctx.server_db, login, Scope::Configured).await.unwrap();
            assert_eq!(settle(&e.ctx, &config, login, &r).await.unwrap(), typed, "exact mode moves nothing");
        }
        assert!(Path::new(&e.ctx.data_dir).join(&typed).is_dir());
        // A login never seen gets a directory named by its lower-case spelling.
        let r = resolve(&config, &e.ctx.server_db, "New@example.com", Scope::Configured).await.unwrap();
        assert_eq!((r.hash, r.exists), (hash_email("new@example.com"), false));
    }

    #[tokio::test]
    async fn a_spelling_without_two_step_beside_one_with_it_is_refused() {
        let e = env();
        let config = config(&e.ctx.data_dir, "exact");
        let (upper, lower) = (hash_email("Erik@example.com"), hash_email("erik@example.com"));
        provision_user_data(&e.ctx.data_dir, &upper).unwrap();
        provision_user_data(&e.ctx.data_dir, &lower).unwrap();
        crate::users::record_login(&e.ctx.server_db, "Erik@example.com", &upper).await;
        // Neither has a second factor: each spelling keeps its own.
        assert_eq!(hash_of(&config, &e.ctx.server_db, "Erik@example.com").await.unwrap(), upper);
        assert_eq!(hash_of(&config, &e.ctx.server_db, "erik@example.com").await.unwrap(), lower);
        enrol_totp(&e.ctx.data_dir, &upper);
        assert_eq!(hash_of(&config, &e.ctx.server_db, "Erik@example.com").await.unwrap(), upper);
        assert!(matches!(hash_of(&config, &e.ctx.server_db, "erik@example.com").await, Err(ResolveError::Ambiguous(_))));
        // Without the exact spelling's directory, two candidates are ambiguous.
        assert!(matches!(hash_of(&config, &e.ctx.server_db, "ERIK@example.com").await, Err(ResolveError::Ambiguous(_))));
    }

    #[tokio::test]
    async fn lower_mode_moves_the_directory_of_another_spelling() {
        let e = env();
        let ctx = &e.ctx;
        let config = config(&ctx.data_dir, "lower");
        let (typed, lower) = (hash_email("Carol@example.com"), hash_email("carol@example.com"));
        provision_user_data(&ctx.data_dir, &typed).unwrap();
        mark(ctx, &typed, "old").await;
        crate::users::record_login(&ctx.server_db, "Carol@example.com", &typed).await;

        // Before the password: the old directory is the one read, whatever the spelling.
        for login in ["Carol@example.com", "CAROL@example.com", "carol@example.com"] {
            assert_eq!(hash_of(&config, &ctx.server_db, login).await.unwrap(), typed, "{login}");
        }

        let r = resolve(&config, &ctx.server_db, "CAROL@example.com", Scope::Configured).await.unwrap();
        assert_eq!(settle(ctx, &config, "CAROL@example.com", &r).await.unwrap(), lower);
        let dir = Path::new(&ctx.data_dir);
        assert!(!dir.join(&typed).exists() && dir.join(&lower).is_dir());
        assert!(!ctx.db_pool_manager.has_pool(&typed), "the old database was closed");
        assert_eq!(read_mark(ctx, &lower).await.as_deref(), Some("old"), "the data came along");
        let rows = server::with_server_db(&ctx.server_db, server::list_users).await.unwrap();
        assert_eq!(rows[0].user_hash, lower, "the server database follows");

        for login in ["Carol@example.com", "CAROL@example.com", "carol@example.com"] {
            assert_eq!(hash_of(&config, &ctx.server_db, login).await.unwrap(), lower);
        }
    }

    #[tokio::test]
    async fn lower_mode_with_both_directories_keeps_the_lower_case_one() {
        let e = env();
        let ctx = &e.ctx;
        let config = config(&ctx.data_dir, "lower");
        let (typed, lower) = (hash_email("Carol@example.com"), hash_email("carol@example.com"));
        provision_user_data(&ctx.data_dir, &typed).unwrap();
        provision_user_data(&ctx.data_dir, &lower).unwrap();
        mark(ctx, &typed, "typed").await;
        mark(ctx, &lower, "lower").await;

        let r = resolve(&config, &ctx.server_db, "Carol@example.com", Scope::Configured).await.unwrap();
        assert_eq!(r.hash, lower);
        assert_eq!(settle(ctx, &config, "Carol@example.com", &r).await.unwrap(), lower);
        assert_eq!(read_mark(ctx, &lower).await.as_deref(), Some("lower"));
        assert_eq!(read_mark(ctx, &typed).await.as_deref(), Some("typed"), "the other is left untouched");
    }

    #[tokio::test]
    async fn user_dir_follows_the_lookup() {
        let e = env();
        let data = e.ctx.data_dir.clone();
        let (exact, lower) = (config(&data, "exact"), config(&data, "lower"));
        let path = |login: &str| Path::new(&data).join(hash_email(login));
        let db = &e.ctx.server_db;
        assert_eq!(user_dir(&exact, db, "Hilda@example.com").await.unwrap(), path("hilda@example.com"), "new: lower case");
        assert_eq!(user_dir(&lower, db, "Hilda@example.com").await.unwrap(), path("hilda@example.com"));
        // Not moved yet: the directory that exists.
        provision_user_data(&data, &hash_email("Hilda@example.com")).unwrap();
        assert_eq!(user_dir(&exact, db, "Hilda@example.com").await.unwrap(), path("Hilda@example.com"));
        assert_eq!(user_dir(&lower, db, "Hilda@example.com").await.unwrap(), path("Hilda@example.com"));
        provision_user_data(&data, &hash_email("hilda@example.com")).unwrap();
        assert_eq!(user_dir(&lower, db, "Hilda@example.com").await.unwrap(), path("hilda@example.com"));
    }

    #[tokio::test]
    async fn a_symlink_is_not_moved() {
        let e = env();
        let ctx = &e.ctx;
        let config = config(&ctx.data_dir, "lower");
        let elsewhere = tempfile::tempdir().unwrap();
        let typed = hash_email("Carol@example.com");
        std::os::unix::fs::symlink(elsewhere.path(), Path::new(&ctx.data_dir).join(&typed)).unwrap();
        let r = resolve(&config, &ctx.server_db, "Carol@example.com", Scope::Configured).await.unwrap();
        assert!(settle(ctx, &config, "Carol@example.com", &r).await.is_err());
        assert!(std::fs::symlink_metadata(Path::new(&ctx.data_dir).join(&typed)).unwrap().file_type().is_symlink());
    }

    #[tokio::test]
    async fn another_mail_server_gets_a_directory_bound_to_it() {
        let e = env();
        let config = config(&e.ctx.data_dir, "exact");
        let db = &e.ctx.server_db;
        let plain = hash_email("erik@example.com");
        provision_user_data(&e.ctx.data_dir, &plain).unwrap();
        let scope = Scope::for_server(&config, "IMAP.attacker.example", 993, true);
        let attacker = CustomServer::new("imap.attacker.example", 993, true);
        assert_eq!(scope, Scope::Custom(attacker.clone()));
        assert_eq!(Scope::for_server(&config, "imap.EXAMPLE.com", 993, true), Scope::Configured);
        // The configured host on another port, or without TLS, is another server.
        let other_port = Scope::for_server(&config, "imap.example.com", 1993, true);
        assert_eq!(other_port, Scope::Custom(CustomServer::new("imap.example.com", 1993, true)));
        assert_ne!(Scope::for_server(&config, "imap.example.com", 993, false), Scope::Configured);
        let r = resolve(&config, db, "erik@example.com", other_port).await.unwrap();
        assert_ne!(r.hash, plain, "never the configured server's directory");
        let r = resolve(&config, db, "erik@example.com", scope.clone()).await.unwrap();
        assert_eq!((r.hash.as_str(), r.exists), (custom_host_hash("erik@example.com", &attacker).as_str(), false));
        assert_ne!(r.hash, plain, "never the configured server's directory");

        // A directory from before the binding is used only when bound to that server.
        server::with_server_db(db, {
            let plain = plain.clone();
            move |c| server::bind_custom_host(c, &plain, "erik@example.com", "imap.own.example", 993, true, 1)
        })
        .await
        .unwrap();
        let own = Scope::Custom(CustomServer::new("imap.own.example", 993, true));
        assert_eq!(resolve(&config, db, "Erik@example.com", own).await.unwrap().hash, plain);
        let own_other_port = Scope::Custom(CustomServer::new("imap.own.example", 143, false));
        assert_ne!(resolve(&config, db, "Erik@example.com", own_other_port).await.unwrap().hash, plain, "not on another port");
        assert_ne!(resolve(&config, db, "erik@example.com", scope).await.unwrap().hash, plain);
        // ...and from then on it is no longer the configured server's.
        let r = resolve(&config, db, "erik@example.com", Scope::Configured).await.unwrap();
        assert_eq!((r.hash, r.exists), (plain, false));
    }

    /// Tokens made in a directory another mail server reached (bound to the
    /// host alone before V012) are revoked once at start; later ones stay.
    #[tokio::test]
    async fn tokens_of_directories_used_with_another_server_are_revoked_once() {
        let e = env();
        let db = &e.ctx.server_db;
        let token = |id: &'static str, hash: &'static str| {
            move |c: &rusqlite::Connection| {
                crate::db::app_tokens::create(
                    c,
                    &crate::db::app_tokens::NewToken {
                        id,
                        user_hash: hash,
                        login: "erik@example.com",
                        name: "Agent",
                        scope: "mail:read",
                        secret_sha256: "00",
                        created_at: 1,
                    },
                    10,
                )
                .map(|_| ())
            }
        };
        server::with_server_db(db, move |c| {
            c.execute(
                "INSERT INTO custom_host_dirs (user_hash, login, imap_host, bound_at) VALUES ('aa', 'erik@example.com', 'imap.other.example', 1)",
                [],
            )
            .map_err(|e| e.to_string())?;
            token("t1", "aa")(c)?;
            token("t2", "bb")(c)
        })
        .await
        .unwrap();
        let (dirs, n) = revoke_custom_server_tokens(db).await.unwrap().unwrap();
        assert_eq!((dirs, n), (vec!["aa".to_string()], 1));
        let left = |h: &'static str| async move {
            server::with_server_db(db, move |c| crate::db::app_tokens::list(c, h)).await.unwrap().len()
        };
        assert_eq!((left("aa").await, left("bb").await), (0, 1), "only the custom server's directory");
        server::with_server_db(db, token("t3", "aa")).await.unwrap();
        assert!(revoke_custom_server_tokens(db).await.unwrap().is_none(), "once");
        assert_eq!(left("aa").await, 1);
        let log = server::with_server_db(db, |c| server::list_admin_log(c, 10)).await.unwrap();
        assert_eq!(log[0].action, "revoke_custom_server_tokens");
    }

    #[tokio::test]
    async fn backfill_finds_the_login_of_an_unrecorded_directory() {
        let e = env();
        let data = e.ctx.data_dir.clone();
        let hash = hash_email("Gustav@example.com");
        provision_user_data(&data, &hash).unwrap();
        let conn = rusqlite::Connection::open(Path::new(&data).join(&hash).join("db.sqlite")).unwrap();
        db::identities::create_identity(
            &conn,
            &db::identities::CreateIdentity {
                email: "Gustav@example.com".into(),
                display_name: String::new(),
                signature_html: String::new(),
                is_default: true,
            },
        )
        .unwrap();
        let stray = hash_email("nobody@example.com");
        provision_user_data(&data, &stray).unwrap();
        let (recorded, unknown) = backfill_logins(&data, &e.ctx.server_db).await.unwrap();
        assert_eq!(recorded, 1);
        assert!(unknown.contains(&stray) && !unknown.contains(&hash), "{unknown:?}");
        let config = config(&data, "exact");
        assert_eq!(hash_of(&config, &e.ctx.server_db, "gustav@EXAMPLE.com").await.unwrap(), hash);
        assert_eq!(backfill_logins(&data, &e.ctx.server_db).await.unwrap().0, 0, "once");
    }
}
