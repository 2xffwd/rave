//! The server database, `DATA_DIR/server.sqlite`: what Rave keeps about the
//! install as a whole rather than one user (the users it has seen, the
//! administrators' log). Its own migrations, in `migrations_server/`.

use std::path::Path;

use r2d2::Pool;
use r2d2_sqlite::SqliteConnectionManager;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

mod embedded {
    use refinery::embed_migrations;
    // Read at compile time; this file is edited when one is added so the
    // build picks it up (latest: V016).
    embed_migrations!("migrations_server");
}

/// A user as Rave sees them (the mail server decides who can sign in).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ServerUser {
    pub login: String,
    pub user_hash: String,
    pub created_at: Option<i64>,
    pub created_by: Option<String>,
    pub must_change_password: bool,
    pub disabled_at: Option<i64>,
    pub last_login_at: Option<i64>,
    /// Deleted by an administrator at this time; the mail is purged after
    /// the grace period (`users::deletion`).
    pub deletion_pending_at: Option<i64>,
}

/// One entry of the administrators' log.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AdminLogEntry {
    pub id: i64,
    pub at: i64,
    pub admin: String,
    pub action: String,
    pub target: Option<String>,
    pub detail: Option<String>,
}

pub struct ServerDb {
    pool: Pool<SqliteConnectionManager>,
}

impl ServerDb {
    /// Open (or create) `data_dir/server.sqlite` and bring its schema up to date.
    pub fn open(data_dir: &str) -> Result<Self, String> {
        std::fs::create_dir_all(data_dir).map_err(|e| format!("Failed to create {data_dir}: {e}"))?;
        let path = Path::new(data_dir).join("server.sqlite");
        // Switch a new file to WAL once, alone: the pool opens its connections
        // in parallel, and each switching a fresh file logged "database is locked".
        rusqlite::Connection::open(&path)
            .and_then(|c| c.execute_batch("PRAGMA journal_mode=WAL;"))
            .map_err(|e| format!("Failed to open the server database: {e}"))?;
        Self::build(SqliteConnectionManager::file(path), 4)
    }

    /// An empty database in memory, for tests. One connection: each in-memory
    /// connection would be a database of its own.
    #[cfg(test)]
    pub fn open_in_memory() -> Self {
        Self::build(SqliteConnectionManager::memory(), 1).expect("in-memory server database")
    }

    fn build(manager: SqliteConnectionManager, max_size: u32) -> Result<Self, String> {
        let pool = Pool::builder()
            .max_size(max_size)
            .connection_customizer(Box::new(ServerCustomizer))
            .build(manager)
            .map_err(|e| format!("Failed to open the server database: {e}"))?;
        let mut conn = pool.get().map_err(|e| format!("Failed to open the server database: {e}"))?;
        embedded::migrations::runner()
            .run(&mut *conn)
            .map_err(|e| format!("Server database migrations failed: {e}"))?;
        drop(conn);
        Ok(Self { pool })
    }
}

/// The server schema on a bare connection (tests of the modules that keep
/// rows here).
#[cfg(test)]
pub fn run_migrations_for_tests(conn: &mut Connection) {
    embedded::migrations::runner().run(conn).expect("server migrations");
}

/// The user databases' pragmas, and `rave_lower(text)`: Unicode lower case as
/// Rust has it (SQLite's `lower()` only knows ASCII, so `Örjan@` and
/// `örjan@` would be two logins to it but one to the rest of Rave).
#[derive(Debug)]
struct ServerCustomizer;

impl r2d2::CustomizeConnection<Connection, rusqlite::Error> for ServerCustomizer {
    fn on_acquire(&self, conn: &mut Connection) -> Result<(), rusqlite::Error> {
        r2d2::CustomizeConnection::on_acquire(&super::pool::PragmaCustomizer, conn)?;
        conn.create_scalar_function(
            "rave_lower",
            1,
            rusqlite::functions::FunctionFlags::SQLITE_UTF8 | rusqlite::functions::FunctionFlags::SQLITE_DETERMINISTIC,
            |ctx| Ok(ctx.get::<Option<String>>(0)?.map(|s| s.to_lowercase())),
        )
    }
}

/// Runs `f` against a pooled connection to the server database, off the async
/// executor thread (as `with_user_db` does for a user's).
pub async fn with_server_db<F, T>(db: &ServerDb, f: F) -> Result<T, String>
where
    F: FnOnce(&Connection) -> Result<T, String> + Send + 'static,
    T: Send + 'static,
{
    let pool = db.pool.clone();
    tokio::task::spawn_blocking(move || {
        let conn = pool.get().map_err(|e| format!("Failed to get pooled connection: {e}"))?;
        f(&conn)
    })
    .await
    .map_err(|e| format!("Blocking task panicked: {e}"))?
}

fn sql(e: rusqlite::Error) -> String {
    e.to_string()
}

/// A successful sign-in: add the user on their first, note the time on every one.
/// A directory of that name left by an earlier, removed login was gone when
/// the sign-in looked (`users::login_case`): this one is new, and the login's.
/// One transaction: both or neither.
pub fn record_login(conn: &Connection, login: &str, user_hash: &str, now: i64) -> Result<(), String> {
    let tx = crate::db::write_tx(conn).map_err(sql)?;
    claim_dir(&tx, user_hash)?;
    tx.execute(
        "INSERT INTO users (login, user_hash, created_at, last_login_at) VALUES (?1, ?2, ?3, ?3)
         ON CONFLICT (login) DO UPDATE SET user_hash = excluded.user_hash, last_login_at = excluded.last_login_at",
        params![login, user_hash, now],
    )
    .map_err(sql)?;
    tx.commit().map_err(sql)
}

/// A sign-in is about to make the directory `user_hash` for a new login: one
/// of that name left by an earlier, removed login was gone when it looked
/// (`users::login_case::resolve`), so the new one is not left behind. Done
/// before the directory is made, so a sign-in whose record then fails does
/// not leave a new user's directory marked as left behind.
pub fn claim_dir(conn: &Connection, user_hash: &str) -> Result<(), String> {
    conn.execute("DELETE FROM orphaned_dirs WHERE user_hash = ?1", [user_hash]).map(|_| ()).map_err(sql)
}

const USER_COLUMNS: &str =
    "login, user_hash, created_at, created_by, must_change_password, disabled_at, last_login_at, deletion_pending_at";

fn user_row(r: &rusqlite::Row) -> rusqlite::Result<ServerUser> {
    Ok(ServerUser {
        login: r.get(0)?,
        user_hash: r.get(1)?,
        created_at: r.get(2)?,
        created_by: r.get(3)?,
        must_change_password: r.get::<_, i64>(4)? != 0,
        disabled_at: r.get(5)?,
        last_login_at: r.get(6)?,
        deletion_pending_at: r.get(7)?,
    })
}

#[cfg_attr(not(test), allow(dead_code))] // tests read single users
pub fn get_user(conn: &Connection, login: &str) -> Result<Option<ServerUser>, String> {
    conn.query_row(&format!("SELECT {USER_COLUMNS} FROM users WHERE login = ?1"), [login], user_row)
        .optional()
        .map_err(sql)
}

/// The logins Rave has seen with this data directory (normally one).
pub fn logins_for_hash(conn: &Connection, user_hash: &str) -> Result<Vec<String>, String> {
    let mut stmt = conn.prepare("SELECT login FROM users WHERE user_hash = ?1").map_err(sql)?;
    let rows = stmt.query_map([user_hash], |r| r.get(0)).map_err(sql)?;
    rows.collect::<Result<_, _>>().map_err(sql)
}

pub fn list_users(conn: &Connection) -> Result<Vec<ServerUser>, String> {
    let mut stmt = conn.prepare(&format!("SELECT {USER_COLUMNS} FROM users ORDER BY login")).map_err(sql)?;
    let rows = stmt.query_map([], user_row).map_err(sql)?;
    rows.collect::<Result<_, _>>().map_err(sql)
}

/// A row for `login`, if there is none yet (an administrator acts on a user
/// who never signed in to Rave).
fn ensure_row(conn: &Connection, login: &str, user_hash: &str) -> Result<(), String> {
    conn.execute(
        "INSERT INTO users (login, user_hash) VALUES (?1, ?2) ON CONFLICT (login) DO NOTHING",
        params![login, user_hash],
    )
    .map(|_| ())
    .map_err(sql)
}

/// An administrator added the user: who and when, and they must choose a
/// password of their own. A row left from an earlier user of the login is
/// taken over (not disabled any more).
pub fn add_user(conn: &Connection, login: &str, user_hash: &str, created_by: &str, now: i64) -> Result<(), String> {
    ensure_row(conn, login, user_hash)?;
    conn.execute(
        "UPDATE users SET user_hash = ?2, created_at = ?3, created_by = ?4, must_change_password = 1,
                          disabled_at = NULL WHERE login = ?1",
        params![login, user_hash, now, created_by],
    )
    .map(|_| ())
    .map_err(sql)
}

/// An administrator's Files quota for the user (MB); `None` goes back to
/// `FILES_QUOTA_MB`.
pub fn set_files_quota(conn: &Connection, login: &str, user_hash: &str, quota_mb: Option<u64>) -> Result<(), String> {
    ensure_row(conn, login, user_hash)?;
    let mb = quota_mb.map(|q| q.min(i64::MAX as u64) as i64);
    conn.execute("UPDATE users SET files_quota_mb = ?2 WHERE rave_lower(login) = rave_lower(?1)", params![login, mb])
        .map(|_| ())
        .map_err(sql)
}

/// The administrator's Files quota for a data directory (MB), if set (the
/// largest, should two logins share it).
pub fn files_quota_for_hash(conn: &Connection, user_hash: &str) -> Result<Option<u64>, String> {
    conn.query_row("SELECT MAX(files_quota_mb) FROM users WHERE user_hash = ?1", [user_hash], |r| r.get::<_, Option<i64>>(0))
        .map(|v| v.map(|v| v.max(0) as u64))
        .map_err(sql)
}

/// Every Files quota an administrator set, by lower-case login.
pub fn files_quotas(conn: &Connection) -> Result<std::collections::HashMap<String, u64>, String> {
    let mut stmt = conn.prepare("SELECT login, files_quota_mb FROM users WHERE files_quota_mb IS NOT NULL").map_err(sql)?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?.to_lowercase(), r.get::<_, i64>(1)?.max(0) as u64))).map_err(sql)?;
    rows.collect::<Result<_, _>>().map_err(sql)
}

/// Set or clear "must change password" for the user.
pub fn set_must_change(conn: &Connection, login: &str, user_hash: &str, on: bool) -> Result<(), String> {
    ensure_row(conn, login, user_hash)?;
    conn.execute("UPDATE users SET must_change_password = ?2 WHERE login = ?1", params![login, on as i64])
        .map(|_| ())
        .map_err(sql)
}

/// The user chose a new password: clear the flag on every row of the login,
/// whatever case it was signed in with.
pub fn clear_must_change(conn: &Connection, login: &str) -> Result<usize, String> {
    conn.execute("UPDATE users SET must_change_password = 0 WHERE rave_lower(login) = rave_lower(?1)", [login]).map_err(sql)
}

/// Mark the user disabled (`Some(time)`) or enabled (`None`).
pub fn set_disabled(conn: &Connection, login: &str, user_hash: &str, at: Option<i64>) -> Result<(), String> {
    ensure_row(conn, login, user_hash)?;
    conn.execute("UPDATE users SET disabled_at = ?2 WHERE rave_lower(login) = rave_lower(?1)", params![login, at])
        .map(|_| ())
        .map_err(sql)
}

/// The data directories of the login, in whatever case it was signed in with.
pub fn hashes_for_login(conn: &Connection, login: &str) -> Result<Vec<String>, String> {
    let mut stmt = conn.prepare("SELECT DISTINCT user_hash FROM users WHERE rave_lower(login) = rave_lower(?1)").map_err(sql)?;
    let rows = stmt.query_map([login], |r| r.get(0)).map_err(sql)?;
    rows.collect::<Result<_, _>>().map_err(sql)
}

/// The data directory `from` was moved to `to` (LOGIN_CASE=lower, see
/// `users::login_case`): its rows follow it. Returns how many.
pub fn move_user_hash(conn: &Connection, from: &str, to: &str) -> Result<usize, String> {
    // Files' links and shares follow their owner and recipient.
    crate::files::sharing::move_user(conn, from, to)?;
    conn.execute("UPDATE users SET user_hash = ?2 WHERE user_hash = ?1", params![from, to]).map_err(sql)
}

/// Drop the login's rows and app tokens (the user was deleted on the command
/// line). The log keeps its entries. Returns how many user rows went.
pub fn forget_user(conn: &Connection, login: &str) -> Result<usize, String> {
    // The browser language noted for the OCR's languages (`ocr::langs`).
    conn.execute(
        "DELETE FROM server_meta WHERE key IN (SELECT 'ui_language:' || user_hash FROM users WHERE rave_lower(login) = rave_lower(?1))",
        [login],
    )
    .map_err(sql)?;
    conn.execute("DELETE FROM app_tokens WHERE rave_lower(login) = rave_lower(?1)", [login]).map_err(sql)?;
    // Files' links and shares of its data directories: the same login made
    // again gets the same directory name and must not find them.
    for hash in hashes_for_login(conn, login)? {
        crate::files::sharing::forget_user(conn, &hash)?;
    }
    conn.execute("DELETE FROM users WHERE rave_lower(login) = rave_lower(?1)", [login]).map_err(sql)
}

/// The user was deleted by an administrator: sign-in off and the mail kept
/// until the purge (`at` starts the grace period).
pub fn mark_deletion(conn: &Connection, login: &str, user_hash: &str, at: i64) -> Result<(), String> {
    ensure_row(conn, login, user_hash)?;
    conn.execute(
        "UPDATE users SET deletion_pending_at = ?2, disabled_at = ?2 WHERE rave_lower(login) = rave_lower(?1)",
        params![login, at],
    )
    .map(|_| ())
    .map_err(sql)
}

/// Restored within the grace period: neither pending nor disabled. Returns
/// how many rows were pending (0: there was nothing to restore).
pub fn clear_deletion(conn: &Connection, login: &str) -> Result<usize, String> {
    conn.execute(
        "UPDATE users SET deletion_pending_at = NULL, disabled_at = NULL
         WHERE rave_lower(login) = rave_lower(?1) AND deletion_pending_at IS NOT NULL",
        [login],
    )
    .map_err(sql)
}

/// When the login (any spelling) was deleted, if it waits for the purge.
pub fn deletion_pending(conn: &Connection, login: &str) -> Result<Option<i64>, String> {
    conn.query_row("SELECT max(deletion_pending_at) FROM users WHERE rave_lower(login) = rave_lower(?1)", [login], |r| r.get(0))
        .map_err(sql)
}

/// Users waiting to be purged, oldest first; with `before`, only those
/// deleted before it (their grace period is over).
pub fn pending_deletions(conn: &Connection, before: Option<i64>) -> Result<Vec<ServerUser>, String> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {USER_COLUMNS} FROM users WHERE deletion_pending_at IS NOT NULL
             AND (?1 IS NULL OR deletion_pending_at <= ?1) ORDER BY deletion_pending_at, login"
        ))
        .map_err(sql)?;
    let rows = stmt.query_map([before], user_row).map_err(sql)?;
    rows.collect::<Result<_, _>>().map_err(sql)
}

/// An administrator exported the user's mailbox: show them a notice.
pub fn set_export_notice(conn: &Connection, login: &str, user_hash: &str, at: i64) -> Result<(), String> {
    ensure_row(conn, login, user_hash)?;
    conn.execute("UPDATE users SET export_notice_at = ?2 WHERE rave_lower(login) = rave_lower(?1)", params![login, at])
        .map(|_| ())
        .map_err(sql)
}

/// When the user's mailbox was last exported, while they have not dismissed it.
pub fn export_notice(conn: &Connection, login: &str) -> Result<Option<i64>, String> {
    conn.query_row("SELECT max(export_notice_at) FROM users WHERE rave_lower(login) = rave_lower(?1)", [login], |r| r.get(0))
        .map_err(sql)
}

pub fn dismiss_export_notice(conn: &Connection, login: &str) -> Result<(), String> {
    conn.execute("UPDATE users SET export_notice_at = NULL WHERE rave_lower(login) = rave_lower(?1)", [login])
        .map(|_| ())
        .map_err(sql)
}

/// Append to the administrators' log. Returns the entry's id.
pub fn log_admin_action(
    conn: &Connection,
    at: i64,
    admin: &str,
    action: &str,
    target: Option<&str>,
    detail: Option<&str>,
) -> Result<i64, String> {
    conn.execute(
        "INSERT INTO admin_log (at, admin, action, target, detail) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![at, admin, action, target, detail],
    )
    .map_err(sql)?;
    Ok(conn.last_insert_rowid())
}

/// A data directory that was found on disk without a row (made before the
/// server database recorded sign-ins) and whose login was proven by its hash
/// (`users::login_case::backfill_logins`). Nothing happens when the login has
/// a row already.
pub fn record_known_login(conn: &Connection, login: &str, user_hash: &str) -> Result<bool, String> {
    conn.execute(
        "INSERT INTO users (login, user_hash) VALUES (?1, ?2) ON CONFLICT (login) DO NOTHING",
        params![login, user_hash],
    )
    .map(|n| n > 0)
    .map_err(sql)
}

/// Every data directory hash the server database knows (users,
/// custom-server directories and those left by a removed login).
pub fn known_hashes(conn: &Connection) -> Result<std::collections::HashSet<String>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT user_hash FROM users UNION SELECT user_hash FROM custom_host_dirs
             UNION SELECT user_hash FROM orphaned_dirs",
        )
        .map_err(sql)?;
    let rows = stmt.query_map([], |r| r.get(0)).map_err(sql)?;
    rows.collect::<Result<_, _>>().map_err(sql)
}

/// The mail server a data directory is bound to (ALLOW_CUSTOM_MAIL_SERVERS),
/// lower case; `None` for a directory of the configured server.
pub fn custom_host_of(conn: &Connection, user_hash: &str) -> Result<Option<String>, String> {
    conn.query_row("SELECT imap_host FROM custom_host_dirs WHERE user_hash = ?1", [user_hash], |r| r.get(0))
        .optional()
        .map_err(sql)
}

/// The data directories bound to the login (any spelling) on that mail
/// server: host, port and TLS. Rows from before the port and TLS were
/// recorded (V012) bind to no server.
pub fn custom_host_dirs_for(conn: &Connection, login: &str, imap_host: &str, port: u16, tls: bool) -> Result<Vec<String>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT user_hash FROM custom_host_dirs
             WHERE rave_lower(login) = rave_lower(?1) AND imap_host = ?2 AND imap_port = ?3 AND imap_tls = ?4",
        )
        .map_err(sql)?;
    let rows = stmt
        .query_map(params![login.trim(), imap_host.trim().to_lowercase(), port, tls], |r| r.get(0))
        .map_err(sql)?;
    rows.collect::<Result<_, _>>().map_err(sql)
}

/// Bind the data directory to the login on that mail server (see
/// `custom_host_of`), at a sign-in there or by `server-db bind-host`.
pub fn bind_custom_host(
    conn: &Connection,
    user_hash: &str,
    login: &str,
    imap_host: &str,
    port: u16,
    tls: bool,
    now: i64,
) -> Result<(), String> {
    conn.execute(
        "INSERT INTO custom_host_dirs (user_hash, login, imap_host, imap_port, imap_tls, bound_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT (user_hash) DO UPDATE SET login = excluded.login, imap_host = excluded.imap_host,
             imap_port = excluded.imap_port, imap_tls = excluded.imap_tls",
        params![user_hash, login.trim().to_lowercase(), imap_host.trim().to_lowercase(), port, tls, now],
    )
    .map(|_| ())
    .map_err(sql)
}

/// Every data directory ever used with a mail server other than IMAP_HOST
/// (bound, now or before V012).
pub fn custom_host_hashes(conn: &Connection) -> Result<Vec<String>, String> {
    let mut stmt = conn.prepare("SELECT user_hash FROM custom_host_dirs ORDER BY user_hash").map_err(sql)?;
    let rows = stmt.query_map([], |r| r.get(0)).map_err(sql)?;
    rows.collect::<Result<_, _>>().map_err(sql)
}

/// The directory was left behind when `login` was removed (see V012).
pub fn orphan_dir(conn: &Connection, user_hash: &str, login: &str, now: i64) -> Result<(), String> {
    conn.execute(
        "INSERT INTO orphaned_dirs (user_hash, login, orphaned_at) VALUES (?1, ?2, ?3) ON CONFLICT (user_hash) DO NOTHING",
        params![user_hash, login, now],
    )
    .map(|_| ())
    .map_err(sql)
}

/// The directories left behind by a removed login of any spelling of `login`.
pub fn orphaned_for_login(conn: &Connection, login: &str) -> Result<Vec<String>, String> {
    let mut stmt =
        conn.prepare("SELECT user_hash FROM orphaned_dirs WHERE rave_lower(login) = rave_lower(?1)").map_err(sql)?;
    let rows = stmt.query_map([login.trim()], |r| r.get(0)).map_err(sql)?;
    rows.collect::<Result<_, _>>().map_err(sql)
}

/// Whether the directory was left behind by a removed login.
pub fn is_orphaned(conn: &Connection, user_hash: &str) -> Result<bool, String> {
    conn.query_row("SELECT EXISTS(SELECT 1 FROM orphaned_dirs WHERE user_hash = ?1)", [user_hash], |r| r.get(0))
        .map_err(sql)
}

/// A one-time step at start (`key`) has run: when, or `None`.
pub fn meta(conn: &Connection, key: &str) -> Result<Option<String>, String> {
    conn.query_row("SELECT value FROM server_meta WHERE key = ?1", [key], |r| r.get(0)).optional().map_err(sql)
}

pub fn set_meta(conn: &Connection, key: &str, value: &str) -> Result<(), String> {
    conn.execute(
        "INSERT INTO server_meta (key, value) VALUES (?1, ?2) ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )
    .map(|_| ())
    .map_err(sql)
}

/// The latest `limit` entries, newest first.
pub fn list_admin_log(conn: &Connection, limit: u32) -> Result<Vec<AdminLogEntry>, String> {
    let mut stmt = conn
        .prepare("SELECT id, at, admin, action, target, detail FROM admin_log ORDER BY id DESC LIMIT ?1")
        .map_err(sql)?;
    let rows = stmt
        .query_map([limit], |r| {
            Ok(AdminLogEntry {
                id: r.get(0)?,
                at: r.get(1)?,
                admin: r.get(2)?,
                action: r.get(3)?,
                target: r.get(4)?,
                detail: r.get(5)?,
            })
        })
        .map_err(sql)?;
    rows.collect::<Result<_, _>>().map_err(sql)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn file_database_with_pragmas_and_schema() {
        let tmp = tempfile::tempdir().unwrap();
        let db = ServerDb::open(tmp.path().to_str().unwrap()).unwrap();
        assert!(tmp.path().join("server.sqlite").exists());
        let (journal, sync, fk) = with_server_db(&db, |c| {
            let journal: String = c.query_row("PRAGMA journal_mode", [], |r| r.get(0)).map_err(sql)?;
            let sync: i64 = c.query_row("PRAGMA synchronous", [], |r| r.get(0)).map_err(sql)?;
            let fk: i64 = c.query_row("PRAGMA foreign_keys", [], |r| r.get(0)).map_err(sql)?;
            Ok((journal, sync, fk))
        })
        .await
        .unwrap();
        assert_eq!((journal.to_lowercase().as_str(), sync, fk), ("wal", 2, 1));
        // Opening again runs no migration twice.
        drop(db);
        ServerDb::open(tmp.path().to_str().unwrap()).unwrap();
    }

    #[tokio::test]
    async fn login_is_recorded_once_and_updated() {
        let db = ServerDb::open_in_memory();
        with_server_db(&db, |c| record_login(c, "anna@example.com", "aa11", 100)).await.unwrap();
        with_server_db(&db, |c| record_login(c, "anna@example.com", "aa11", 200)).await.unwrap();
        with_server_db(&db, |c| record_login(c, "bob@example.com", "bb22", 150)).await.unwrap();

        let anna = with_server_db(&db, |c| get_user(c, "anna@example.com")).await.unwrap().unwrap();
        assert_eq!(anna.created_at, Some(100), "kept from the first sign-in");
        assert_eq!(anna.last_login_at, Some(200));
        assert!(!anna.must_change_password && anna.disabled_at.is_none() && anna.created_by.is_none());

        let users = with_server_db(&db, list_users).await.unwrap();
        assert_eq!(users.iter().map(|u| u.login.as_str()).collect::<Vec<_>>(), ["anna@example.com", "bob@example.com"]);
        assert_eq!(with_server_db(&db, |c| logins_for_hash(c, "bb22")).await.unwrap(), ["bob@example.com"]);
        assert!(with_server_db(&db, |c| get_user(c, "carl@example.com")).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn files_quota_per_user() {
        let db = ServerDb::open_in_memory();
        assert_eq!(with_server_db(&db, |c| files_quota_for_hash(c, "aa11")).await.unwrap(), None);
        with_server_db(&db, |c| set_files_quota(c, "Anna@example.com", "aa11", Some(10_240))).await.unwrap();
        assert_eq!(with_server_db(&db, |c| files_quota_for_hash(c, "aa11")).await.unwrap(), Some(10_240));
        assert_eq!(with_server_db(&db, files_quotas).await.unwrap().get("anna@example.com"), Some(&10_240));
        with_server_db(&db, |c| set_files_quota(c, "anna@example.com", "aa11", None)).await.unwrap();
        assert_eq!(with_server_db(&db, |c| files_quota_for_hash(c, "aa11")).await.unwrap(), None);
    }

    #[tokio::test]
    async fn admin_changes_and_forget() {
        let db = ServerDb::open_in_memory();
        with_server_db(&db, |c| {
            add_user(c, "carol@example.com", "cc33", "anna@example.com", 10)?;
            let carol = get_user(c, "carol@example.com")?.unwrap();
            assert_eq!((carol.created_at, carol.created_by.as_deref()), (Some(10), Some("anna@example.com")));
            assert!(carol.must_change_password && carol.last_login_at.is_none());

            record_login(c, "Carol@example.com", "dd44", 20)?;
            assert_eq!(clear_must_change(c, "carol@example.com")?, 2);
            assert!(!get_user(c, "carol@example.com")?.unwrap().must_change_password);
            let mut hashes = hashes_for_login(c, "CAROL@example.com")?;
            hashes.sort();
            assert_eq!(hashes, ["cc33", "dd44"]);

            set_disabled(c, "carol@example.com", "cc33", Some(30))?;
            assert_eq!(get_user(c, "Carol@example.com")?.unwrap().disabled_at, Some(30));
            set_disabled(c, "carol@example.com", "cc33", None)?;
            assert!(get_user(c, "carol@example.com")?.unwrap().disabled_at.is_none());

            // A user never seen gets a row.
            set_must_change(c, "bob@example.com", "bb22", true)?;
            assert!(get_user(c, "bob@example.com")?.unwrap().must_change_password);

            set_meta(c, "ui_language:cc33", "sv")?;
            set_meta(c, "ui_language:bb22", "de")?;
            assert_eq!(forget_user(c, "carol@example.com")?, 2);
            assert!(get_user(c, "carol@example.com")?.is_none());
            assert_eq!((meta(c, "ui_language:cc33")?, meta(c, "ui_language:bb22")?.as_deref()), (None, Some("de")), "the browser language goes too");
            Ok(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn deletion_mark_restore_and_due() {
        let db = ServerDb::open_in_memory();
        with_server_db(&db, |c| {
            record_login(c, "carol@example.com", "cc33", 1)?;
            mark_deletion(c, "carol@example.com", "cc33", 100)?;
            mark_deletion(c, "dave@example.com", "dd44", 200)?;
            let carol = get_user(c, "carol@example.com")?.unwrap();
            assert_eq!((carol.deletion_pending_at, carol.disabled_at), (Some(100), Some(100)));
            let all: Vec<String> = pending_deletions(c, None)?.into_iter().map(|u| u.login).collect();
            assert_eq!(all, ["carol@example.com", "dave@example.com"]);
            let due: Vec<String> = pending_deletions(c, Some(150))?.into_iter().map(|u| u.login).collect();
            assert_eq!(due, ["carol@example.com"]);

            assert_eq!(deletion_pending(c, "CAROL@example.com")?, Some(100));
            assert_eq!(clear_deletion(c, "CAROL@example.com")?, 1);
            assert_eq!(deletion_pending(c, "carol@example.com")?, None);
            assert_eq!(clear_deletion(c, "carol@example.com")?, 0, "nothing left to restore");
            let carol = get_user(c, "carol@example.com")?.unwrap();
            assert!(carol.deletion_pending_at.is_none() && carol.disabled_at.is_none());
            Ok(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn export_notice_until_dismissed() {
        let db = ServerDb::open_in_memory();
        with_server_db(&db, |c| {
            assert_eq!(export_notice(c, "bob@example.com")?, None);
            set_export_notice(c, "bob@example.com", "bb22", 500)?;
            assert_eq!(export_notice(c, "Bob@example.com")?, Some(500));
            dismiss_export_notice(c, "bob@example.com")?;
            assert_eq!(export_notice(c, "bob@example.com")?, None);
            Ok(())
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn admin_log_newest_first() {
        let db = ServerDb::open_in_memory();
        for (at, action) in [(1, "add_user"), (2, "reset_password"), (3, "disable")] {
            with_server_db(&db, move |c| log_admin_action(c, at, "anna@example.com", action, Some("bob@example.com"), None))
                .await
                .unwrap();
        }
        let log = with_server_db(&db, |c| list_admin_log(c, 2)).await.unwrap();
        assert_eq!(log.iter().map(|e| e.action.as_str()).collect::<Vec<_>>(), ["disable", "reset_password"]);
        assert_eq!(log[0].target.as_deref(), Some("bob@example.com"));
        assert_eq!(log[0].admin, "anna@example.com");
    }
}
