//! Shut one user down without stopping the server: before their data is
//! deleted, and when an administrator disables them or resets their password.
//!
//! Rave keeps per-user state in many places; this is the one list of them.
//! `shutdown_user` closes the user's gate first (`super::gate`), so nothing
//! that starts work on its own (sync, outbox, IDLE, background watch,
//! fetching, a session restored from disk) revives them meanwhile, then:
//!
//! - signs out their sessions: in memory, and the persisted files of
//!   sessions not restored since a restart (found through the user's
//!   `sessions` table; one from before that table cannot be found, but the
//!   auth guard refuses it while the gate is closed);
//! - forgets the background watch's stored login and the push subscriptions
//!   (as signing out of the last session does), and revokes their app tokens
//!   (open badge streams end with the event bus channel below);
//! - stops the sync, outbox, IDLE and fetch tasks and waits for them;
//! - stops their chat clients (feature `matrix`), keeping their chat data;
//! - closes the event bus channel (open WebSockets end), the IMAP
//!   connections kept for their login, the search index;
//! - drops their database pool once its connections are back, closing the file.
//!
//! The gate stays closed until the user signs in again. In-memory caches of
//! a few bytes per user (folder flags, snooze and sieve locks, sync and push
//! timestamps) are left: they hold no files and are rebuilt when needed.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::Serialize;
use tokio::task::JoinHandle;

use crate::auth::session::SessionStore;
use crate::db;
use crate::db::pool::DbPoolManager;
use crate::db::server::ServerDb;
use crate::fetch::FetchService;
use crate::imap::client::ImapClient;
use crate::realtime::events::EventBus;
use crate::realtime::idle::IdleManager;
use crate::realtime::outbox_worker::OutboxWorkerManager;
use crate::realtime::worker::SyncWorkerManager;
use crate::search::engine::SearchEngine;

/// How long each step waits for work still running (a sync cycle's database
/// call, an index commit) before going on without it.
const WAIT: Duration = Duration::from_secs(10);

/// How long a deletion waits for chat to be logged out of the bridges and
/// homeservers before it goes on without.
#[cfg(feature = "matrix")]
const CHAT_REMOVE_WAIT: Duration = Duration::from_secs(60);

/// In a data directory moved to another name: the name it had, which its
/// chat secrets stay bound to (see `matrix::MatrixManager`).
pub const CHAT_OWNER_FILE: &str = "matrix-owner";

/// The services that hold per-user state. The background watch, Web Push and
/// the image proxy are process-wide singletons, reached through their `global()`.
#[derive(Clone)]
pub struct UserServices {
    pub data_dir: String,
    /// `FILES_DIR`, when set: the user's files are in `FILES_DIR/<user>`.
    pub files_dir: Option<String>,
    pub store: Arc<SessionStore>,
    pub db_pool_manager: Arc<DbPoolManager>,
    pub search_engine: Arc<SearchEngine>,
    pub sync_worker_manager: Arc<SyncWorkerManager>,
    pub outbox_worker_manager: Arc<OutboxWorkerManager>,
    pub idle_manager: Arc<IdleManager>,
    pub event_bus: Arc<EventBus>,
    pub imap_client: Arc<dyn ImapClient>,
    pub server_db: Arc<ServerDb>,
    pub fetch: Option<Arc<FetchService>>,
}

impl UserServices {
    pub fn from_app(svc: &crate::routes::AppServices) -> Self {
        Self {
            data_dir: svc.config.data_dir.clone(),
            files_dir: svc.config.files_dir().map(str::to_string),
            store: svc.store.clone(),
            db_pool_manager: svc.db_pool_manager.clone(),
            search_engine: svc.search_engine.clone(),
            sync_worker_manager: svc.sync_worker_manager.clone(),
            outbox_worker_manager: svc.outbox_worker_manager.clone(),
            idle_manager: svc.idle_manager.clone(),
            event_bus: svc.event_bus.clone(),
            imap_client: svc.imap_client.clone(),
            server_db: svc.server_db.clone(),
            fetch: svc.fetch.clone(),
        }
    }
}

/// What `shutdown_user` did.
#[derive(Debug, Default, Clone, PartialEq, Serialize)]
pub struct ShutdownReport {
    /// Sessions signed out in memory.
    pub sessions: usize,
    /// Sessions known from the user's `sessions` table (their persisted
    /// files deleted, whether or not they were in memory).
    pub session_records: usize,
    /// App tokens revoked.
    pub app_tokens: usize,
    /// Background tasks stopped (sync, outbox, IDLE, fetch).
    pub tasks: usize,
    /// Steps that did not finish within the wait; what they waited for ends
    /// on its own (and finds the user closed).
    pub timed_out: Vec<&'static str>,
}

/// Shut the user down (see the module docs). Safe to call for a user who is
/// not signed in, or twice.
pub async fn shutdown_user(ctx: &UserServices, user_hash: &str) -> ShutdownReport {
    let mut report = ShutdownReport::default();
    ctx.db_pool_manager.gate().close(user_hash);

    // Logins first: the IMAP connections are kept per login, and the
    // sessions that know it are about to go.
    let mut logins = ctx.store.user_logins(user_hash);
    if let Some(watch) = crate::realtime::background::global()
        && let Some(creds) = watch.creds(user_hash)
    {
        logins.push(creds.email);
    }
    let hash = user_hash.to_string();
    match db::server::with_server_db(&ctx.server_db, move |c| db::server::logins_for_hash(c, &hash)).await {
        Ok(known) => logins.extend(known),
        Err(e) => tracing::warn!(error = %e, "Shutdown: could not read the server database"),
    }
    logins.sort();
    logins.dedup();

    report.sessions = ctx.store.remove_user(user_hash);
    // Only a user with a database has session records; asking would create one.
    if Path::new(&ctx.data_dir).join(user_hash).join("db.sqlite").exists() {
        report.session_records = forget_persisted_sessions(ctx, user_hash).await;
    }

    // The steps that need the database come before its pool is closed.
    if let Some(watch) = crate::realtime::background::global() {
        watch.forget(user_hash).await;
    }
    if let Some(push) = crate::web_push::global() {
        push.unsubscribe_all(user_hash).await;
    }
    if let Some(hooks) = crate::webhooks::global() {
        hooks.pause_all(user_hash, crate::webhooks::reasons::ACCOUNT_RESET).await;
        hooks.forget(user_hash);
    }
    let hash = user_hash.to_string();
    match db::server::with_server_db(&ctx.server_db, move |c| db::app_tokens::revoke_user(c, &hash)).await {
        Ok(n) => report.app_tokens = n,
        Err(e) => tracing::warn!(error = %e, "Shutdown: could not revoke the app tokens"),
    }
    // Files' links and shares stay: a reset, a disable or a LOGIN_CASE move
    // is not the user gone (a disabled owner's links do not answer, see
    // `files::sharing::owner_active`). They go with the data, in
    // `delete_user_data`.

    let mut tasks: Vec<JoinHandle<()>> = Vec::new();
    tasks.extend(ctx.sync_worker_manager.stop(user_hash));
    tasks.extend(ctx.outbox_worker_manager.stop(user_hash));
    tasks.extend(ctx.idle_manager.stop_user(user_hash));
    if let Some(fetch) = &ctx.fetch {
        tasks.extend(fetch.stop_user(user_hash));
    }
    report.tasks = tasks.len();
    if tokio::time::timeout(WAIT, futures::future::join_all(tasks)).await.is_err() {
        report.timed_out.push("tasks");
    }
    #[cfg(feature = "matrix")]
    if let Some(m) = crate::matrix::global()
        && tokio::time::timeout(WAIT, m.stop_user(user_hash)).await.is_err()
    {
        report.timed_out.push("chat");
    }

    ctx.event_bus.drop_user(user_hash).await;
    for login in &logins {
        ctx.imap_client.forget_account(login);
    }
    if !close_search_index(ctx, user_hash).await {
        report.timed_out.push("search index");
    }
    if !close_pool(&ctx.db_pool_manager, user_hash).await {
        report.timed_out.push("database");
    }

    tracing::info!(
        sessions = report.sessions,
        tasks = report.tasks,
        timed_out = ?report.timed_out,
        "User shut down"
    );
    report
}

/// Delete the persisted files of every session the user's `sessions` table
/// knows (also those not restored since a restart) and the rows. Returns
/// how many rows there were.
async fn forget_persisted_sessions(ctx: &UserServices, user_hash: &str) -> usize {
    let rows = match db::pool::with_user_db(&ctx.db_pool_manager, user_hash, db::sessions::list).await {
        Ok(rows) => rows,
        Err(e) => {
            tracing::warn!(error = %e, "Shutdown: could not read the sessions");
            return 0;
        }
    };
    for file in rows.iter().filter_map(|r| r.file.as_deref()) {
        ctx.store.delete_persisted(file);
    }
    let ids: Vec<String> = rows.iter().map(|r| r.id.clone()).collect();
    let count = ids.len();
    if let Err(e) = db::pool::with_user_db(&ctx.db_pool_manager, user_hash, move |c| db::sessions::delete(c, &ids)).await {
        tracing::warn!(error = %e, "Shutdown: could not delete the session records");
    }
    count
}

/// Drop the search engine's handles once a write in progress is done.
pub(super) async fn close_search_index(ctx: &UserServices, user_hash: &str) -> bool {
    let (engine, user) = (ctx.search_engine.clone(), user_hash.to_string());
    tokio::time::timeout(WAIT, tokio::task::spawn_blocking(move || engine.close_user(&user))).await.is_ok()
}

/// Take the user's pool out of the manager and drop it once no connection is
/// checked out (dropping it closes the database file). False if one still
/// was after the wait; it is dropped anyway and closes when returned.
pub(super) async fn close_pool(db_pool_manager: &DbPoolManager, user_hash: &str) -> bool {
    let Some(pool) = db_pool_manager.take_pool(user_hash) else {
        return true;
    };
    let deadline = Instant::now() + WAIT;
    loop {
        let state = pool.state();
        if state.idle_connections == state.connections {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Shut the user down and delete `DATA_DIR/<user_hash>`: their database,
/// search index, cached images and attachments, and their files in
/// `FILES_DIR/<user_hash>` when that is set ([`remove_user_dirs`]: whole
/// or not at all). Their mail on the mail
/// server and their row in the server database are not touched. The user's
/// files stay off limits until they sign in again (a new, empty Rave).
#[allow(dead_code)] // for the administration routes
pub async fn delete_user_data(ctx: &UserServices, user_hash: &str) -> Result<ShutdownReport, String> {
    if !db::pool::valid_user_hash(user_hash) {
        return Err("Not a user".to_string());
    }
    // Chat first, while its stored sessions are there: logged out of the
    // bridges and homeservers (bounded; a failure does not stop the delete).
    #[cfg(feature = "matrix")]
    if let Some(m) = crate::matrix::global() {
        ctx.db_pool_manager.gate().close(user_hash);
        if tokio::time::timeout(CHAT_REMOVE_WAIT, m.remove_user(user_hash)).await.is_err() {
            tracing::warn!("Removing a deleted user's chat timed out; deleting their data anyway");
        }
    }
    // The shutdown still needs the database (stored logins, session records).
    let report = shutdown_user(ctx, user_hash).await;

    let gate = ctx.db_pool_manager.gate();
    if !gate.begin_delete(user_hash) {
        return Err("This user's data is already being deleted".to_string());
    }
    ctx.db_pool_manager.stats().forget(user_hash);
    // Opened again between the shutdown and the gate (a timer, a request
    // that was under way): close it once more, now for good.
    close_search_index(ctx, user_hash).await;
    close_pool(&ctx.db_pool_manager, user_hash).await;

    let (data_dir, files_dir, user) = (ctx.data_dir.clone(), ctx.files_dir.clone(), user_hash.to_string());
    let removed = tokio::task::spawn_blocking(move || remove_user_dirs(Path::new(&data_dir), files_dir.as_deref().map(Path::new), &user))
    .await
    .map_err(|e| format!("Removing the data failed: {e}"))
    .and_then(|r| r);
    if removed.is_err() && std::fs::symlink_metadata(Path::new(&ctx.data_dir).join(user_hash)).is_ok() {
        // Still there under the user's name: back to closed, so signing in
        // works (a deleted mark over it would refuse that).
        gate.abort_delete(user_hash);
    } else {
        gate.end_delete(user_hash);
    }
    removed?;
    // The data is gone for good: the user's public links, the shares they
    // made and those made with them go with it.
    let hash = user_hash.to_string();
    if let Err(e) = db::server::with_server_db(&ctx.server_db, move |c| crate::files::sharing::forget_user(c, &hash)).await {
        tracing::warn!(error = %e, "Could not remove a deleted user's file links and shares");
    }
    crate::routes::relay_senders::forget(user_hash);
    tracing::info!("User data deleted");
    Ok(report)
}

/// The prefix of a user's directory renamed aside to be deleted
/// (`.`-prefixed: not a user directory to anything that scans the parent).
const DELETING: &str = ".deleting-";

/// Remove `DATA_DIR/<user_hash>` and, with `FILES_DIR`, `FILES_DIR/<user_hash>`:
/// both are renamed out of the way first (the files first, moved back if
/// the second rename fails), so the user is either whole or gone under
/// their name, never left with rows and no files; then both are deleted.
/// What a failed deletion leaves (`.deleting-*`) goes at the next start
/// ([`sweep_leftovers`]). A `FILES_DIR` that is not there while this
/// `DATA_DIR` keeps files in one (the share not mounted) stops the delete:
/// the user's files there would otherwise stay with no record of them.
fn remove_user_dirs(data_dir: &Path, files_dir: Option<&Path>, user_hash: &str) -> Result<(), String> {
    let files = match files_dir {
        Some(f) => {
            let aside = move_aside(f, user_hash).map_err(|e| format!("{e} (in FILES_DIR)"))?;
            if aside.is_none()
                && crate::files::marker::data_dir_marked(data_dir)
                && let Err(p) = crate::files::marker::status(data_dir, Some(f))
            {
                // Nothing under the user's name: fine when FILES_DIR is
                // there and this DATA_DIR's, not when the share is away.
                return Err(format!("The user's files in FILES_DIR cannot be reached, so nothing was deleted: {}", p.log_message()));
            }
            aside
        }
        None => None,
    };
    let data = match move_aside(data_dir, user_hash) {
        Ok(d) => d,
        Err(e) => {
            if let (Some(aside), Some(f)) = (&files, files_dir)
                && let Err(back) = std::fs::rename(aside, f.join(user_hash))
            {
                tracing::error!(error = %back, "Could not move the user's files in FILES_DIR back after a failed delete");
            }
            return Err(e);
        }
    };
    // remove_dir_all removes symlinks inside without following them.
    let mut result = Ok(());
    for (doomed, what) in [(files, " (in FILES_DIR)"), (data, "")] {
        if let Some(d) = doomed
            && let Err(e) = std::fs::remove_dir_all(&d)
        {
            tracing::warn!(error = %e, dir = %d.display(), "A deleted user's data could not be removed entirely; it goes at the next start");
            result = Err(format!("Cannot delete the user's data{what}: {e}"));
        }
    }
    result
}

/// Rename `dir/<user_hash>` aside (`.deleting-<user>-<nonce>`); `None` when
/// it is not there. A symlink is refused, never followed.
fn move_aside(dir: &Path, user_hash: &str) -> Result<Option<std::path::PathBuf>, String> {
    if !db::pool::valid_user_hash(user_hash) {
        return Err("Not a user".to_string());
    }
    let src = dir.join(user_hash);
    let meta = match std::fs::symlink_metadata(&src) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("Cannot read the user's directory: {e}")),
    };
    if !meta.file_type().is_dir() {
        return Err("The user's data is not a plain directory; left as it is".to_string());
    }
    let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let doomed = dir.join(format!("{DELETING}{user_hash}-{nonce}"));
    std::fs::rename(&src, &doomed).map_err(|e| format!("Cannot move the user's directory aside: {e}"))?;
    Ok(Some(doomed))
}

/// At start: remove what deletions that failed half-way left
/// (`.deleting-*` in `DATA_DIR` and `FILES_DIR`) and what a `files-move`
/// that stopped left in `FILES_DIR` (`.moving-*`; the old copy is whole).
/// Only while this process holds `DATA_DIR/rave.lock` (no `files-move`
/// beside it), and in `FILES_DIR` only when it is this `DATA_DIR`'s.
/// Returns how many.
pub fn sweep_leftovers(data_dir: &Path, files_dir: Option<&Path>) -> usize {
    let sweep = |dir: &Path, prefixes: &[&str]| {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .filter(|e| e.file_name().to_str().is_some_and(|n| prefixes.iter().any(|p| n.starts_with(p))))
            .filter(|e| match std::fs::remove_dir_all(e.path()) {
                Ok(()) => true,
                Err(err) => {
                    tracing::warn!(error = %err, dir = %e.path().display(), "Could not remove a leftover");
                    false
                }
            })
            .count()
    };
    let mut n = sweep(data_dir, &[DELETING]);
    if let Some(f) = files_dir
        && matches!(crate::files::marker::status(data_dir, Some(f)), Ok(crate::files::marker::State::Matched))
    {
        n += sweep(f, &[DELETING, ".moving-"]);
    }
    n
}

/// Move `data_dir/<from>` to `data_dir/<to>` (LOGIN_CASE=lower: an older
/// directory named by the login as typed becomes the lower-case one), and
/// `files_dir/<from>` with it when `FILES_DIR` is set (first, and moved back
/// if the data directory cannot follow). Both must be user hashes; `from` a
/// plain directory (a symlink is refused, never followed) and `to` absent.
/// One rename each, so nothing is half moved.
pub(crate) fn rename_user_dir(data_dir: &Path, files_dir: Option<&Path>, from: &str, to: &str) -> Result<(), String> {
    if !db::pool::valid_user_hash(from) || !db::pool::valid_user_hash(to) || from == to {
        return Err("Not a user".to_string());
    }
    let (src, dst) = (data_dir.join(from), data_dir.join(to));
    match std::fs::symlink_metadata(&src) {
        Ok(m) if m.file_type().is_dir() => {}
        Ok(_) => return Err("The user's data is not a plain directory; left as it is".to_string()),
        Err(e) => return Err(format!("Cannot read the user's directory: {e}")),
    }
    // rename(2) would replace an empty directory in the way: refuse anything there.
    if std::fs::symlink_metadata(&dst).is_ok() {
        return Err("The new directory exists already".to_string());
    }
    // The files in FILES_DIR (none yet: nothing to move).
    let files = files_dir.map(|f| (f.join(from), f.join(to))).filter(|(s, _)| std::fs::symlink_metadata(s).is_ok());
    if let Some((fsrc, fdst)) = &files {
        if !std::fs::symlink_metadata(fsrc).is_ok_and(|m| m.file_type().is_dir()) {
            return Err("The user's files in FILES_DIR are not a plain directory; left as they are".to_string());
        }
        if std::fs::symlink_metadata(fdst).is_ok() {
            return Err("The new directory exists already in FILES_DIR".to_string());
        }
        std::fs::rename(fsrc, fdst).map_err(|e| format!("Cannot move the user's files in FILES_DIR: {e}"))?;
    }
    if let Err(e) = std::fs::rename(&src, &dst) {
        if let Some((fsrc, fdst)) = &files
            && let Err(back) = std::fs::rename(fdst, fsrc)
        {
            tracing::error!(error = %back, "Could not move the user's files in FILES_DIR back after a failed move");
        }
        return Err(format!("Cannot move the user's directory: {e}"));
    }
    note_chat_owner(&dst, from);
    Ok(())
}

/// After a move: chat data in `dir` keeps working under the old name its
/// secrets are bound to ([`CHAT_OWNER_FILE`]; kept if moved before).
fn note_chat_owner(dir: &Path, from: &str) {
    let has_chat = ["matrix", "matrix-ext", "matrix-account.bin"].iter().any(|f| dir.join(f).exists());
    let owner = dir.join(CHAT_OWNER_FILE);
    if !has_chat || owner.exists() {
        return;
    }
    if let Err(e) = std::fs::write(&owner, from) {
        tracing::warn!(error = %e, "Could not note the moved directory's chat owner; chat must be connected again");
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::auth::session::ServerEndpoint;
    use crate::auth::session_persist::SessionPersist;
    use crate::auth::user_data::{hash_email, provision_user_data};
    use crate::imap::client::ImapCredentials;
    use crate::imap::client::mock::MockImapClient;

    const ANNA: &str = "anna@example.com";
    const BOB: &str = "bob@example.com";

    pub(crate) struct Env {
        pub(crate) _tmp: tempfile::TempDir,
        pub(crate) ctx: UserServices,
        pub(crate) anna: String,
        pub(crate) bob: String,
    }

    pub(crate) fn env() -> Env {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = tmp.path().to_str().unwrap().to_string();
        let config: crate::config::AppConfig =
            figment::Figment::new().merge(("data_dir", data_dir.clone())).extract().unwrap();
        let config = Arc::new(config);
        let (anna, bob) = (hash_email(ANNA), hash_email(BOB));
        provision_user_data(&data_dir, &anna).unwrap();
        provision_user_data(&data_dir, &bob).unwrap();

        let db_pool_manager = Arc::new(DbPoolManager::new(data_dir.clone(), 4, Duration::from_secs(600), 50));
        let search_engine = Arc::new(
            SearchEngine::new(tmp.path().to_path_buf()).with_gate(db_pool_manager.gate().clone()),
        );
        let imap_client: Arc<dyn ImapClient> = Arc::new(MockImapClient::new());
        let smtp_client: Arc<dyn crate::smtp::client::SmtpClient> = Arc::new(crate::smtp::client::mock::MockSmtpClient::new());
        let transport = Arc::new(crate::mail_transport::MailTransport::from_config(&config));
        let event_bus = Arc::new(EventBus::new());
        let store = SessionStore::new(Duration::from_secs(3600))
            .with_persistence(SessionPersist::new(tmp.path().join("sessions")).unwrap());
        let fetch = crate::fetch::fake::service(db_pool_manager.clone(), Default::default(), None);
        let ctx = UserServices {
            data_dir,
            files_dir: None,
            store: Arc::new(store),
            search_engine: search_engine.clone(),
            sync_worker_manager: Arc::new(SyncWorkerManager::new(
                config.clone(),
                imap_client.clone(),
                event_bus.clone(),
                search_engine,
                smtp_client.clone(),
                transport.clone(),
                db_pool_manager.clone(),
            )),
            outbox_worker_manager: Arc::new(OutboxWorkerManager::new(
                config,
                imap_client.clone(),
                smtp_client,
                transport,
                event_bus.clone(),
                db_pool_manager.clone(),
            )),
            idle_manager: Arc::new(IdleManager::new()),
            event_bus,
            imap_client,
            server_db: Arc::new(ServerDb::open_in_memory()),
            fetch: Some(Arc::new(fetch)),
            db_pool_manager,
        };
        Env { _tmp: tmp, ctx, anna, bob }
    }

    fn creds(login: &str) -> ImapCredentials {
        ImapCredentials {
            host: "imap.example.com".into(),
            port: 993,
            tls: true,
            email: login.into(),
            password: crate::test_support::FAKE_PASSWORD.into(),
        }
    }

    /// Sign in as `login` in a new browser and record the session row, as login does.
    async fn sign_in(ctx: &UserServices, store: &SessionStore, login: &str) -> String {
        let user_hash = hash_email(login);
        let browser = store.create_browser();
        let endpoint = || ServerEndpoint { host: "imap.example.com".into(), port: 993, tls: true };
        let (token, _) = store.add_account_to_browser(
            &browser,
            login.into(),
            crate::test_support::FAKE_PASSWORD.into(),
            user_hash.clone(),
            endpoint(),
            endpoint(),
        );
        let client = crate::routes::sessions::ClientInfo { user_agent: "test".into(), ip: "192.0.2.1".into() };
        crate::routes::sessions::record_sign_in(store, &ctx.db_pool_manager, &user_hash, &token, &client).await;
        super::super::record_login(&ctx.server_db, login, &user_hash).await;
        token
    }

    /// Everything that runs for a signed-in user: sync, outbox, IDLE, a
    /// fetch account, an open search index and database.
    async fn start_everything(ctx: &UserServices, login: &str) {
        let user_hash = hash_email(login);
        ctx.sync_worker_manager.ensure_worker(user_hash.clone(), creds(login));
        ctx.outbox_worker_manager.ensure_worker(crate::routes::send::SendCredentials::for_login(&user_hash, &creds(login)));
        ctx.idle_manager.subscribe((user_hash.clone(), "INBOX".into()), || false, || {
            tokio::spawn(std::future::pending())
        });
        let fetch = ctx.fetch.as_ref().unwrap();
        let seal = fetch.sealer(&user_hash);
        let fields = crate::db::fetch_accounts::AccountFields {
            name: "Other".into(),
            host: "imap.example.org".into(),
            port: 993,
            security: "tls".into(),
            username: login.into(),
            auth: "password".into(),
            fetch_spam: false,
            enabled: true,
            apply_filters: false,
            cleanup_days: None,
            backfill_days: None,
            local_login: login.into(),
            deliver_folder: None,
            mirror_deletes: None,
        };
        db::pool::with_user_db(&ctx.db_pool_manager, &user_hash, move |c| {
            crate::db::fetch_accounts::insert_account_sealed(c, &fields, |id| seal(id, b"secret"), 0)
        })
        .await
        .unwrap();
        fetch.accounts_changed(&user_hash).await;
        ctx.search_engine.open_user_index(&user_hash).unwrap();
        db::pool::with_user_db(&ctx.db_pool_manager, &user_hash, |_| Ok(())).await.unwrap();
    }

    fn running(ctx: &UserServices, user_hash: &str) -> [bool; 6] {
        [
            ctx.sync_worker_manager.is_running(user_hash),
            ctx.outbox_worker_manager.is_running(user_hash),
            ctx.idle_manager.has_user(user_hash),
            ctx.fetch.as_ref().unwrap().has_tasks(user_hash),
            ctx.search_engine.is_open(user_hash),
            ctx.db_pool_manager.has_pool(user_hash),
        ]
    }

    #[tokio::test]
    async fn shutdown_stops_one_user_and_leaves_the_other() {
        let Env { _tmp, ctx, anna, bob } = env();
        let store = ctx.store.clone();
        sign_in(&ctx, &store, ANNA).await;
        sign_in(&ctx, &store, ANNA).await;
        sign_in(&ctx, &store, BOB).await;
        // A session persisted before a restart and not restored since: only
        // its file and its row are left.
        let before_restart = SessionStore::new(Duration::from_secs(3600))
            .with_persistence(SessionPersist::new(Path::new(&ctx.data_dir).join("sessions")).unwrap());
        let old_token = sign_in(&ctx, &before_restart, ANNA).await;
        let old_file = store.persisted_file(&old_token).unwrap();
        assert!(store.persisted_last_active(&old_file).is_some());

        start_everything(&ctx, ANNA).await;
        start_everything(&ctx, BOB).await;
        assert_eq!(running(&ctx, &anna), [true; 6]);
        assert_eq!(running(&ctx, &bob), [true; 6]);

        let report = shutdown_user(&ctx, &anna).await;
        assert_eq!(report.sessions, 2);
        assert_eq!(report.session_records, 3);
        assert_eq!(report.tasks, 4, "sync, outbox, IDLE and one fetch task");
        assert!(report.timed_out.is_empty(), "{:?}", report.timed_out);

        assert!(!store.has_user_sessions(&anna));
        assert!(store.persisted_last_active(&old_file).is_none(), "the persisted session is gone too");
        assert_eq!(running(&ctx, &anna), [false; 6]);

        // Nothing starts again for her until she signs in.
        ctx.sync_worker_manager.ensure_worker(anna.clone(), creds(ANNA));
        ctx.outbox_worker_manager.ensure_worker(crate::routes::send::SendCredentials::for_login(&anna, &creds(ANNA)));
        ctx.fetch.as_ref().unwrap().accounts_changed(&anna).await;
        assert!(!ctx.sync_worker_manager.is_running(&anna));
        assert!(!ctx.outbox_worker_manager.is_running(&anna));
        assert!(!ctx.fetch.as_ref().unwrap().has_tasks(&anna));
        assert!(!ctx.db_pool_manager.has_pool(&anna));

        // No file is held: the database can go, and is made anew on use.
        let db_file = Path::new(&ctx.data_dir).join(&anna).join("db.sqlite");
        std::fs::remove_file(&db_file).unwrap();
        db::pool::with_user_db(&ctx.db_pool_manager, &anna, |c| {
            c.execute_batch("CREATE TABLE t (x INTEGER)").map_err(|e| e.to_string())
        })
        .await
        .unwrap();
        assert!(db_file.exists());

        // Bob is untouched.
        assert!(store.has_user_sessions(&bob));
        assert_eq!(running(&ctx, &bob), [true; 6]);
        let bob_sessions = db::pool::with_user_db(&ctx.db_pool_manager, &bob, db::sessions::list).await.unwrap();
        assert_eq!(bob_sessions.len(), 1);

        // Signing in opens her again.
        assert!(ctx.db_pool_manager.gate().reopen(&anna));
        ctx.sync_worker_manager.ensure_worker(anna.clone(), creds(ANNA));
        assert!(ctx.sync_worker_manager.is_running(&anna));
    }

    #[tokio::test]
    async fn delete_removes_the_directory_only() {
        let Env { _tmp, ctx, anna, bob } = env();
        let store = ctx.store.clone();
        sign_in(&ctx, &store, ANNA).await;
        sign_in(&ctx, &store, BOB).await;
        start_everything(&ctx, ANNA).await;
        // Her Files (blobs) go with the directory.
        let blob = Path::new(&ctx.data_dir).join(&anna).join(crate::files::store::DIR).join("blobs/ab").join("ab".repeat(32));
        std::fs::create_dir_all(blob.parent().unwrap()).unwrap();
        std::fs::write(&blob, b"x").unwrap();

        let report = delete_user_data(&ctx, &anna).await.unwrap();
        assert_eq!(report.sessions, 1);
        let dir = Path::new(&ctx.data_dir).join(&anna);
        assert!(!dir.exists());
        assert!(Path::new(&ctx.data_dir).join(&bob).join("db.sqlite").exists());
        assert!(std::fs::read_dir(&ctx.data_dir).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().starts_with(".deleting")));

        // Nothing makes the directory again before she signs in.
        assert!(db::pool::with_user_db(&ctx.db_pool_manager, &anna, |_| Ok(())).await.is_err());
        assert!(ctx.search_engine.open_user_index(&anna).is_err());
        assert!(!dir.exists());
        // The server database keeps her row (the administrator's view).
        let a = anna.clone();
        let logins = db::server::with_server_db(&ctx.server_db, move |c| db::server::logins_for_hash(c, &a)).await.unwrap();
        assert_eq!(logins, [ANNA]);

        // Signing in again starts afresh.
        assert!(ctx.db_pool_manager.gate().reopen(&anna));
        provision_user_data(&ctx.data_dir, &anna).unwrap();
        db::pool::with_user_db(&ctx.db_pool_manager, &anna, |_| Ok(())).await.unwrap();
    }

    #[tokio::test]
    async fn delete_removes_the_users_files_in_files_dir_too() {
        let Env { _tmp, mut ctx, anna, bob } = env();
        let share = tempfile::tempdir().unwrap();
        ctx.files_dir = Some(share.path().to_string_lossy().into_owned());
        for u in [&anna, &bob] {
            let blob = share.path().join(u).join("blobs/ab").join("ab".repeat(32));
            std::fs::create_dir_all(blob.parent().unwrap()).unwrap();
            std::fs::write(&blob, b"x").unwrap();
        }
        delete_user_data(&ctx, &anna).await.unwrap();
        assert!(!share.path().join(&anna).exists());
        assert!(!Path::new(&ctx.data_dir).join(&anna).exists());
        assert!(share.path().join(&bob).join("blobs").is_dir(), "Bob's stay");
        assert!(std::fs::read_dir(share.path()).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().starts_with(".deleting")));
        // FILES_DIR in the way (a symlink in the user's place): nothing is
        // deleted, the user stays whole.
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), share.path().join(&anna)).unwrap();
        provision_user_data(&ctx.data_dir, &anna).unwrap();
        assert!(ctx.db_pool_manager.gate().reopen(&anna));
        assert!(delete_user_data(&ctx, &anna).await.unwrap_err().contains("FILES_DIR"));
        assert!(Path::new(&ctx.data_dir).join(&anna).join("db.sqlite").exists());
    }

    /// Both directories go aside before either is deleted: a failure on the
    /// second puts the first back (never rows without files). A share that
    /// is away stops the delete rather than leave the files on it.
    #[test]
    fn a_delete_is_whole_or_not_at_all() {
        let (data, share) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let u = hash_email("anna@example.com");
        crate::files::marker::adopt(data.path(), share.path()).unwrap();
        std::fs::create_dir_all(share.path().join(&u).join("blobs")).unwrap();
        // DATA_DIR/<user> cannot be moved (not a plain directory).
        let elsewhere = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(elsewhere.path(), data.path().join(&u)).unwrap();
        assert!(remove_user_dirs(data.path(), Some(share.path()), &u).is_err());
        assert!(share.path().join(&u).join("blobs").is_dir(), "the files are back under the user's name");
        std::fs::remove_file(data.path().join(&u)).unwrap();
        std::fs::create_dir(data.path().join(&u)).unwrap();

        // The share not mounted (an empty mount point): refused, nothing deleted.
        let empty = tempfile::tempdir().unwrap();
        let err = remove_user_dirs(data.path(), Some(empty.path()), &u).unwrap_err();
        assert!(err.contains("cannot be reached"), "{err}");
        assert!(data.path().join(&u).is_dir());
        // FILES_DIR never used by this DATA_DIR (no record): nothing to look for.
        let other = tempfile::tempdir().unwrap();
        let v = hash_email("bob@example.com");
        std::fs::create_dir(other.path().join(&v)).unwrap();
        remove_user_dirs(other.path(), Some(empty.path()), &v).unwrap();
        assert!(!other.path().join(&v).exists());

        remove_user_dirs(data.path(), Some(share.path()), &u).unwrap();
        assert!(!data.path().join(&u).exists() && !share.path().join(&u).exists());
    }

    #[test]
    fn leftovers_of_half_done_deletes_and_moves_go_at_start() {
        let (data, share) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        for d in [data.path().join(".deleting-ab-1/x"), share.path().join(".deleting-ab-2/blobs"), share.path().join(".moving-cd/blobs"), share.path().join("ef/blobs")] {
            std::fs::create_dir_all(d).unwrap();
        }
        // Not this DATA_DIR's FILES_DIR (yet): only DATA_DIR's own.
        assert_eq!(sweep_leftovers(data.path(), Some(share.path())), 1);
        assert!(share.path().join(".moving-cd").exists());
        crate::files::marker::adopt(data.path(), share.path()).unwrap();
        assert_eq!(sweep_leftovers(data.path(), Some(share.path())), 2);
        let left: Vec<_> = std::fs::read_dir(share.path()).unwrap().flatten().map(|e| e.file_name().into_string().unwrap()).collect();
        assert!(left.contains(&"ef".to_string()) && left.len() == 2, "{left:?}");
    }

    #[test]
    fn a_move_takes_the_files_in_files_dir_along() {
        let (data, share) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (a, b, c) = (hash_email("Erik@example.com"), hash_email("erik@example.com"), hash_email("erik3@example.com"));
        std::fs::create_dir_all(data.path().join(&a)).unwrap();
        std::fs::create_dir_all(share.path().join(&a).join("blobs")).unwrap();
        rename_user_dir(data.path(), Some(share.path()), &a, &b).unwrap();
        assert!(data.path().join(&b).is_dir() && share.path().join(&b).join("blobs").is_dir());
        assert!(!share.path().join(&a).exists());
        // No files yet: only the data directory moves.
        std::fs::remove_dir_all(share.path().join(&b)).unwrap();
        rename_user_dir(data.path(), Some(share.path()), &b, &c).unwrap();
        assert!(data.path().join(&c).is_dir() && !share.path().join(&c).exists());
        // The data directory cannot follow: the files go back.
        let (d, e) = (hash_email("Dora@example.com"), hash_email("dora@example.com"));
        std::fs::create_dir_all(data.path().join(&d)).unwrap();
        std::fs::create_dir_all(share.path().join(&d)).unwrap();
        std::fs::write(data.path().join(&e), b"in the way").unwrap();
        assert!(rename_user_dir(data.path(), Some(share.path()), &d, &e).is_err());
        assert!(share.path().join(&d).is_dir() && !share.path().join(&e).exists());
    }

    #[tokio::test]
    async fn delete_refuses_what_is_not_a_user_directory() {
        let Env { _tmp, ctx, .. } = env();
        for bad in ["", "..", "../etc", "sessions", "ab/cd"] {
            assert!(delete_user_data(&ctx, bad).await.is_err(), "{bad}");
        }
        assert!(Path::new(&ctx.data_dir).join("sessions").is_dir());

        // A symlink in the user's place is not followed.
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("keep"), b"x").unwrap();
        let link = hash_email("carl@example.com");
        std::os::unix::fs::symlink(outside.path(), Path::new(&ctx.data_dir).join(&link)).unwrap();
        assert!(delete_user_data(&ctx, &link).await.is_err());
        assert!(outside.path().join("keep").exists());
        // A user who never signed in has nothing to delete.
        assert!(delete_user_data(&ctx, &hash_email("dora@example.com")).await.is_ok());
    }

    #[test]
    fn a_moved_directory_keeps_its_chat_owner() {
        let tmp = tempfile::tempdir().unwrap();
        let (a, b, c) = (hash_email("Erik@example.com"), hash_email("erik@example.com"), hash_email("erik2@example.com"));
        std::fs::create_dir_all(tmp.path().join(&a).join("matrix")).unwrap();
        rename_user_dir(tmp.path(), None, &a, &b).unwrap();
        assert_eq!(std::fs::read_to_string(tmp.path().join(&b).join(CHAT_OWNER_FILE)).unwrap(), a);
        // Moved again: still the first name.
        rename_user_dir(tmp.path(), None, &b, &c).unwrap();
        assert_eq!(std::fs::read_to_string(tmp.path().join(&c).join(CHAT_OWNER_FILE)).unwrap(), a);
        // Without chat data no file is written.
        let (d, e) = (hash_email("Dora@example.com"), hash_email("dora@example.com"));
        std::fs::create_dir_all(tmp.path().join(&d)).unwrap();
        rename_user_dir(tmp.path(), None, &d, &e).unwrap();
        assert!(!tmp.path().join(&e).join(CHAT_OWNER_FILE).exists());
    }
}
