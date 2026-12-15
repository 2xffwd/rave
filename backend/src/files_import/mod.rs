//! Importing into Files (issue #79): a Google account's Drive through the
//! Drive API ([`drive`]), or a Google Takeout archive uploaded by the user
//! ([`takeout`]). Both recreate the folder tree under one folder at the top
//! of My files, *Google Drive (imported YYYY-MM-DD)*, so nothing mixes with
//! what is there until the user moves it.
//!
//! - **A background job** per import (`files_import_jobs`, V149), one running
//!   per user at a time, like "Import the whole account" for mail: Stop keeps
//!   what was imported, Resume goes on where it stood, also after a restart
//!   ([`spawn_resume`]). Waits (Google's rate limits, a failed connection)
//!   back off and are shown with the progress.
//! - **The ledger** (`files_import_items`) has every folder and file of the
//!   source once, with what became of it and the file in Files. Nothing is
//!   imported twice: an item settled before is not brought again unless it
//!   changed at the source, and then only as a new version of a file that
//!   is unchanged here since the import (else it is skipped with a note). A
//!   file and its ledger row are written in one transaction.
//! - **Files' own rules** throughout: every file is streamed into the blob
//!   store ([`crate::files::store::stage`]) against `FILES_MAX_UPLOAD_MB`
//!   (larger files are skipped and listed) and the quota (a full quota stops
//!   the job with an error; Resume when there is room), names go through
//!   Files' name rules, and one upload slot of the user's is held while the
//!   job runs.

pub mod db;
pub mod drive;
pub mod takeout;

#[cfg(test)]
mod drive_tests;
#[cfg(test)]
mod takeout_tests;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use axum::body::Bytes;
use futures::Stream;
use rusqlite::{Connection, params};
use tokio::sync::Notify;

use crate::config::AppConfig;
use crate::files::db::{self as fdb, FilesError, NewContent};
use crate::files::store::{self, StageError, Staged, Store};
use crate::realtime::events::{EventBus, MailEvent};
use db::state;

/// Error codes a job ends with (`last_error_code`), shown translated.
pub mod codes {
    /// Another import is running (one at a time per user).
    pub const BUSY: &str = "FILES_IMPORT_BUSY";
    /// The Google grant lacks `drive.readonly`: approve access at Google.
    pub const NEEDS_SCOPE: &str = "FILES_IMPORT_NEEDS_SCOPE";
    /// The Drive API is not enabled in the Cloud project of the server's OAuth client.
    pub const API_DISABLED: &str = "FILES_IMPORT_API_DISABLED";
    /// The Google account is gone or its sign-in no longer works.
    pub const SIGN_IN: &str = "FILES_IMPORT_SIGN_IN";
    /// Google calendars/accounts are not set up on this server.
    pub const NO_GOOGLE: &str = "FILES_IMPORT_NO_GOOGLE";
    pub const QUOTA: &str = "FILES_QUOTA_EXCEEDED";
    /// Not a zip archive, or one over the limits (entries, sizes).
    pub const BAD_ARCHIVE: &str = "FILES_IMPORT_BAD_ARCHIVE";
    /// The uploaded archive is gone (removed, or the server's disk was cleaned).
    pub const NO_ARCHIVE: &str = "FILES_IMPORT_NO_ARCHIVE";
    pub const RATE_LIMITED: &str = "FILES_IMPORT_RATE_LIMITED";
    pub const FAILED: &str = "FILES_IMPORT_FAILED";
}

/// The directory below the user's Files directory where uploaded archives
/// wait (and whose presence marks a user with imports, for [`spawn_resume`]).
pub const DIR: &str = "import";

pub fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// What a job needs from the server.
#[derive(Clone)]
pub struct Env {
    pub config: Arc<AppConfig>,
    pub pools: Arc<crate::db::pool::DbPoolManager>,
    pub server_db: Arc<crate::db::server::ServerDb>,
    pub events: Arc<EventBus>,
    pub google: Option<Arc<crate::calendar::google::GoogleCalendar>>,
    /// The Drive API's base (a local server in tests).
    pub drive_api: String,
    pub http: reqwest::Client,
}

impl Env {
    pub fn new(
        config: Arc<AppConfig>,
        pools: Arc<crate::db::pool::DbPoolManager>,
        server_db: Arc<crate::db::server::ServerDb>,
        events: Arc<EventBus>,
    ) -> Self {
        Env {
            config,
            pools,
            server_db,
            events,
            google: crate::calendar::google::global().cloned(),
            drive_api: drive::API.to_string(),
            http: http_client(),
        }
    }

    pub fn import_dir(&self, user: &str) -> Option<std::path::PathBuf> {
        Store::of(&self.config, user).map(|s| s.root().join(DIR))
    }
}

/// Downloads can be large: no overall timeout, only for connecting and
/// for a read that stalls.
fn http_client() -> reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(30))
                .read_timeout(Duration::from_secs(120))
                .build()
                .unwrap_or_default()
        })
        .clone()
}

pub(crate) async fn dbq<T: Send + 'static>(env: &Env, user: &str, f: impl FnOnce(&Connection) -> Result<T, String> + Send + 'static) -> Result<T, Fail> {
    crate::db::pool::with_user_db(&env.pools, user, f).await.map_err(Fail::transient)
}

// ---------------------------------------------------------------------------
// Outcomes, failures and waits
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Done,
    /// Stopped by the user (or the job is gone).
    Stopped,
    /// Cannot go on by itself; the job is in state `error`.
    Failed(String),
    /// Run again at `until` (Unix seconds).
    Wait { until: i64, reason: &'static str },
}

#[derive(Debug, Clone, PartialEq)]
pub enum FailKind {
    /// The job stops with an error the user must act on.
    Fatal,
    /// The source limits us for now (`retry_after`: what it said, seconds;
    /// `daily`: a daily limit, waited out in hours).
    RateLimited { retry_after: Option<i64>, daily: bool },
    /// A connection or server failure: back off and try again.
    Transient,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Fail {
    pub code: &'static str,
    pub message: String,
    pub kind: FailKind,
}

impl Fail {
    pub fn fatal(code: &'static str, message: impl Into<String>) -> Self {
        Fail { code, message: message.into(), kind: FailKind::Fatal }
    }

    pub fn transient(message: impl Into<String>) -> Self {
        Fail { code: codes::FAILED, message: message.into(), kind: FailKind::Transient }
    }
}

/// What a job's task keeps between runs.
#[derive(Debug, Default)]
pub struct RunState {
    pub failures: u32,
    pub throttles: u32,
}

/// Rate limits: 1 minute, doubling up to an hour.
pub const THROTTLE_FIRST: i64 = 60;
const THROTTLE_MAX: i64 = 3600;
/// A daily limit: an hour, doubling up to 12.
pub const DAILY_FIRST: i64 = 3600;
const DAILY_MAX: i64 = 12 * 3600;
/// Other failures: 1 minute, doubling up to 30.
pub const BACKOFF_FIRST: i64 = 60;
const BACKOFF_MAX: i64 = 30 * 60;

/// How long to wait after a failure (`None`: it is fatal).
pub fn wait_for(f: &Fail, rs: &mut RunState) -> Option<(i64, &'static str)> {
    match &f.kind {
        FailKind::Fatal => None,
        FailKind::RateLimited { retry_after, daily } => {
            rs.throttles += 1;
            let n = rs.throttles - 1;
            let wait = if *daily { (DAILY_FIRST << n.min(4)).min(DAILY_MAX) } else { (THROTTLE_FIRST << n.min(6)).min(THROTTLE_MAX) };
            Some((retry_after.map_or(wait, |r| r.clamp(1, DAILY_MAX)), "rate_limited"))
        }
        FailKind::Transient => {
            rs.failures += 1;
            Some(((BACKOFF_FIRST << (rs.failures - 1).min(5)).min(BACKOFF_MAX), "backoff"))
        }
    }
}

/// One run of a job: until it is done, stopped, fails or must wait.
pub async fn run_once(env: &Env, user: &str, id: i64, rs: &mut RunState, stop: &AtomicBool) -> Outcome {
    let job = match dbq(env, user, move |c| db::job(c, id)).await {
        Ok(Some(j)) if j.state == state::RUNNING => j,
        Ok(_) => return Outcome::Stopped,
        Err(f) => return after_error(env, user, id, rs, f).await,
    };
    if stop.load(Ordering::Relaxed) {
        return Outcome::Stopped;
    }
    let result = match job.kind.as_str() {
        db::kind::DRIVE => drive::run(env, user, &job, rs, stop).await,
        db::kind::TAKEOUT => takeout::run(env, user, &job, rs, stop).await,
        other => Err(Fail::fatal(codes::FAILED, format!("unknown import kind {other}"))),
    };
    match result {
        Ok(o) => o,
        Err(f) => after_error(env, user, id, rs, f).await,
    }
}

async fn after_error(env: &Env, user: &str, id: i64, rs: &mut RunState, f: Fail) -> Outcome {
    let now = now();
    let (code, message) = (f.code, f.message.clone());
    let _ = dbq(env, user, move |c| db::set_error(c, id, Some((code, &message)), now)).await;
    match wait_for(&f, rs) {
        None => {
            tracing::warn!(job = id, code = f.code, "Files import: stopped");
            let _ = dbq(env, user, move |c| db::set_state(c, id, state::ERROR, now)).await;
            Outcome::Failed(f.message)
        }
        Some((wait, reason)) => {
            tracing::warn!(job = id, code = f.code, wait_secs = wait, "Files import: waiting");
            Outcome::Wait { until: now + wait, reason }
        }
    }
}

// ---------------------------------------------------------------------------
// The tasks
// ---------------------------------------------------------------------------

struct Task {
    stop: Arc<AtomicBool>,
    wake: Arc<Notify>,
    handle: tokio::task::JoinHandle<()>,
}

fn tasks() -> std::sync::MutexGuard<'static, HashMap<(String, i64), Task>> {
    static TASKS: OnceLock<Mutex<HashMap<(String, i64), Task>>> = OnceLock::new();
    TASKS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// Run a job in the background unless it runs already. A task still
/// winding down from a Stop is replaced once it has ended: aborted, it could
/// leave a file written whose ledger row is not, and the new task would
/// bring that file again.
pub fn ensure(env: &Env, user: &str, id: i64) {
    let key = (user.to_string(), id);
    let mut tasks = tasks();
    tasks.retain(|_, t| !t.handle.is_finished());
    let mut before = None;
    if let Some(t) = tasks.get(&key) {
        if !t.stop.load(Ordering::Relaxed) {
            return;
        }
        before = tasks.remove(&key).map(|t| t.handle);
    }
    let (stop, wake) = (Arc::new(AtomicBool::new(false)), Arc::new(Notify::new()));
    let (env, user_s, s, w) = (env.clone(), user.to_string(), Arc::clone(&stop), Arc::clone(&wake));
    let handle = tokio::spawn(async move {
        if let Some(old) = before {
            let _ = old.await;
        }
        task(env, user_s, id, s, w).await
    });
    tasks.insert(key, Task { stop, wake, handle });
}

/// Tell a running job's task to stop (the job's state is set by the caller).
pub fn signal_stop(user: &str, id: i64) {
    if let Some(t) = tasks().get(&(user.to_string(), id)) {
        t.stop.store(true, Ordering::Relaxed);
        t.wake.notify_one();
    }
}

/// Whether a task runs for the job (tests).
#[cfg(test)]
pub fn is_running(user: &str, id: i64) -> bool {
    tasks().get(&(user.to_string(), id)).is_some_and(|t| !t.handle.is_finished())
}

async fn task(env: Env, user: String, id: i64, stop: Arc<AtomicBool>, wake: Arc<Notify>) {
    let mut rs = RunState::default();
    loop {
        if env.pools.gate().is_closed(&user) || stop.load(Ordering::Relaxed) {
            return;
        }
        match run_once(&env, &user, id, &mut rs, &stop).await {
            Outcome::Wait { until, reason } => {
                let now = now();
                let _ = dbq(&env, &user, move |c| db::set_wait(c, id, Some(until), Some(reason), now)).await;
                let secs = (until - now).clamp(1, 24 * 3600) as u64;
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(secs)) => {}
                    _ = wake.notified() => {}
                }
            }
            Outcome::Done => {
                publish(&env, &user, vec![0], Vec::new()).await;
                return;
            }
            _ => return,
        }
    }
}

/// At start: run again the jobs that were running when the server stopped
/// (users with an import directory). Then, at start and daily, remove the
/// archives no import needs any more ([`takeout::sweep`]).
pub fn spawn_resume(env: Env) {
    if !env.config.files_enabled {
        return;
    }
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(20)).await;
        let users_with_imports = |env: &Env| -> Vec<String> {
            crate::db::pool::users_with_db(&env.config.data_dir)
                .into_iter()
                .filter(|u| env.import_dir(u).is_some_and(|d| d.is_dir()) && !env.pools.gate().is_deleted(u))
                .collect()
        };
        for user in users_with_imports(&env) {
            if let Ok(Some(id)) = crate::db::pool::with_user_db(&env.pools, &user, db::running).await {
                tracing::info!(job = id, "Files import: resuming after the restart");
                ensure(&env, &user, id);
            }
        }
        loop {
            for user in users_with_imports(&env) {
                if let Err(f) = takeout::sweep(&env, &user, takeout::Keep::Recent, now()).await {
                    tracing::debug!(error = %f.message, "Files import: sweeping the archives failed");
                }
            }
            tokio::time::sleep(Duration::from_secs(24 * 3600)).await;
        }
    });
}

// ---------------------------------------------------------------------------
// Writing into Files
// ---------------------------------------------------------------------------

pub(crate) async fn publish(env: &Env, user: &str, mut folders: Vec<i64>, ids: Vec<i64>) {
    folders.sort_unstable();
    folders.dedup();
    env.events.publish(user, MailEvent::FilesChanged { folders, ids }).await;
    crate::files::text::changed(user);
}

/// Bytes of all blobs (what the quota counts).
fn used(conn: &Connection) -> rusqlite::Result<u64> {
    conn.query_row("SELECT COALESCE(SUM(size), 0) FROM file_blobs", [], |r| r.get::<_, i64>(0)).map(|n| n.max(0) as u64)
}

/// Where a job writes: the user's blob store, one upload slot, the quota.
pub(crate) struct Sink<'a> {
    env: &'a Env,
    user: &'a str,
    store: Store,
    slot: store::Slot,
    pub quota: Option<u64>,
    pub max: u64,
    /// Folders and items changed since the last realtime event.
    touched: (Vec<i64>, Vec<i64>),
    last_event: std::time::Instant,
}

/// What became of one write.
pub(crate) enum Wrote<T> {
    Ok(T),
    /// Over `FILES_MAX_UPLOAD_MB`.
    TooLarge,
    /// The rows were refused (the closure's error).
    Refused(FilesError),
}

impl<'a> Sink<'a> {
    pub async fn open(env: &'a Env, user: &'a str) -> Result<Sink<'a>, Fail> {
        let store = Store::of(&env.config, user).ok_or_else(|| Fail::fatal(codes::FAILED, "not a user"))?;
        // FILES_DIR set and the files not there: wait (the log says why).
        if crate::files::check_placement(&env.config, &env.pools, user).await.is_err() {
            return Err(Fail::transient("the user's files are not where FILES_DIR says"));
        }
        let Some(slot) = store::begin_upload(&store) else {
            // The user's uploads take every slot: wait for one.
            return Err(Fail { code: codes::FAILED, message: "the user's uploads are busy".into(), kind: FailKind::RateLimited { retry_after: Some(30), daily: false } });
        };
        let hash = user.to_string();
        let mb = crate::db::server::with_server_db(&env.server_db, move |c| crate::db::server::files_quota_for_hash(c, &hash))
            .await
            .map_err(Fail::transient)?;
        Ok(Sink {
            env,
            user,
            store,
            slot,
            quota: crate::files::quota_bytes(&env.config, mb),
            max: crate::files::max_upload_bytes(&env.config),
            touched: (Vec::new(), Vec::new()),
            last_event: std::time::Instant::now(),
        })
    }

    /// Stream `body` into the store's `tmp/`, within the size limit and
    /// what the quota leaves now.
    pub async fn stage<S, E>(&mut self, body: S) -> Result<Result<Staged, StageError>, Fail>
    where
        S: Stream<Item = Result<Bytes, E>> + Unpin,
        E: std::fmt::Display,
    {
        let used = dbq(self.env, self.user, |c| used(c).map_err(|e| e.to_string())).await?;
        let room = self.quota.map(|q| q.saturating_sub(used)).unwrap_or(u64::MAX);
        Ok(store::stage(&self.store, body, self.max, room, &mut self.slot).await)
    }

    /// Place a staged file and write its rows with `f` (given the content
    /// to record: what was staged, `mime`, `source`, created by `import`),
    /// in one transaction under the user's lock; a blob no row came to use
    /// goes again. The closure's refusal comes back as the inner error
    /// (a full quota and a database failure as a [`Fail`]).
    pub async fn commit<T: Send + 'static>(
        &mut self,
        staged: Staged,
        mime: String,
        source: String,
        f: impl FnOnce(&Connection, &NewContent) -> Result<T, FilesError> + Send + 'static,
    ) -> Result<Result<T, FilesError>, Fail> {
        let content = NewContent { sha256: staged.sha256.clone(), size: staged.size, mime, created_by: "import".into(), note: None, source };
        let lock = store::lock(self.user);
        let _held = lock.lock().await;
        let store = self.store.clone();
        let placed = tokio::task::spawn_blocking(move || staged.place(&store)).await;
        if !matches!(placed, Ok(Ok(()))) {
            self.slot.settle();
            return Err(Fail::transient("could not store a file"));
        }
        let c2 = content.clone();
        let written = crate::db::pool::with_user_db(&self.env.pools, self.user, move |c| Ok(fdb::tx(c, |c| f(c, &c2)))).await;
        self.slot.settle();
        let result = match written {
            Ok(Ok(t)) => return Ok(Ok(t)),
            Ok(Err(FilesError::OverQuota)) => Err(quota_full()),
            Ok(Err(FilesError::Db(e))) | Err(e) => Err(Fail::transient(e)),
            Ok(Err(e)) => Ok(Err(e)),
        };
        self.forget_unused_blob(&content.sha256).await;
        result
    }

    /// [`Self::stage`] and [`Self::commit`] with what both may refuse.
    pub async fn write<S, E, T: Send + 'static>(
        &mut self,
        body: S,
        mime: String,
        source: String,
        f: impl FnOnce(&Connection, &NewContent) -> Result<T, FilesError> + Send + 'static,
    ) -> Result<Wrote<T>, Fail>
    where
        S: Stream<Item = Result<Bytes, E>> + Unpin,
        E: std::fmt::Display,
    {
        let staged = match self.stage(body).await? {
            Ok(s) => s,
            Err(StageError::TooLarge) => return Ok(Wrote::TooLarge),
            Err(StageError::OverQuota) => return Err(quota_full()),
            Err(StageError::Body(e)) => return Err(Fail::transient(format!("the download broke off: {e}"))),
            Err(StageError::Io(e)) => return Err(Fail::transient(format!("could not store a file: {e}"))),
        };
        let size = staged.size;
        Ok(match self.commit(staged, mime, source, f).await? {
            Ok(t) => {
                self.env.pools.stats().messages(self.user, crate::internal_stats::Key::FilesImported, crate::internal_stats::Key::FilesImportedBytes, 1, size);
                Wrote::Ok(t)
            }
            Err(e) => Wrote::Refused(e),
        })
    }

    async fn forget_unused_blob(&self, sha: &str) {
        let s = sha.to_string();
        let used = crate::db::pool::with_user_db(&self.env.pools, self.user, move |c| {
            c.query_row("SELECT EXISTS (SELECT 1 FROM file_blobs WHERE sha256 = ?1)", [s], |r| r.get::<_, bool>(0)).map_err(|e| e.to_string())
        })
        .await
        .unwrap_or(true);
        if !used {
            store::remove_blobs(&self.store, &[sha.to_string()]);
        }
    }

    /// Note a change for the realtime event (sent at most every 2 seconds).
    pub async fn touched(&mut self, folder: Option<i64>, id: i64) {
        self.touched.0.push(folder.unwrap_or(0));
        self.touched.1.push(id);
        if self.last_event.elapsed() >= Duration::from_secs(2) || self.touched.1.len() >= 200 {
            self.flush().await;
        }
    }

    pub async fn flush(&mut self) {
        if self.touched.1.is_empty() && self.touched.0.is_empty() {
            return;
        }
        let (folders, ids) = std::mem::take(&mut self.touched);
        publish(self.env, self.user, folders, ids).await;
        self.last_event = std::time::Instant::now();
    }
}

pub(crate) fn quota_full() -> Fail {
    Fail::fatal(codes::QUOTA, "Your files are at their quota")
}

/// The job's top folder in Files: the one it made when that is still there
/// (not in the trash), else one of its name at the top (found or made).
/// With `shared`, the folder for Shared with me in it too. Saved on the job.
pub(crate) fn ensure_roots(c: &Connection, job: &db::Job, shared: bool, now: i64) -> Result<(i64, Option<i64>), FilesError> {
    let live = |id: Option<i64>| id.filter(|&id| fdb::live_folder(c, Some(id)).is_ok());
    let root = match live(job.root_id) {
        Some(id) => id,
        None => {
            let name = job.root_name.clone().unwrap_or_else(|| default_root_name(now));
            folder_at(c, None, &name, now)?
        }
    };
    let shared_root = match (shared, live(job.shared_root_id).filter(|_| job.root_id == Some(root))) {
        (false, _) => None,
        (true, Some(id)) => Some(id),
        (true, None) => Some(folder_at(c, Some(root), job.shared_name.as_deref().unwrap_or(SHARED_NAME), now)?),
    };
    c.execute("UPDATE files_import_jobs SET root_id = ?2, shared_root_id = COALESCE(?3, shared_root_id) WHERE id = ?1", params![job.id, root, shared_root])?;
    Ok((root, shared_root))
}

/// The folder `name` in `parent`, found (whatever the case) or made.
pub(crate) fn folder_at(c: &Connection, parent: Option<i64>, name: &str, now: i64) -> Result<i64, FilesError> {
    let name = crate::files::names::sanitize(name, "Imported");
    let (at, made) = fdb::ensure_folders(c, parent, std::slice::from_ref(&name), now)?;
    mark_imported(c, &made)?;
    at.ok_or(FilesError::NotFound)
}

/// Folders an import made are `import`, not `upload`.
pub(crate) fn mark_imported(c: &Connection, ids: &[i64]) -> Result<(), FilesError> {
    for id in ids {
        c.execute("UPDATE files SET source = 'import' WHERE id = ?1", [id])?;
    }
    Ok(())
}

/// A new folder `name` in `parent` beside any of the same name (Drive
/// allows two folders of one name side by side: they stay two).
pub(crate) fn new_folder(c: &Connection, parent: Option<i64>, name: &str, source: &str, now: i64) -> Result<i64, FilesError> {
    let name = crate::files::names::sanitize(name, "Folder");
    let name = fdb::free_name(c, parent, &name)?;
    let f = fdb::create_folder(c, parent, &name, now)?;
    c.execute("UPDATE files SET source = ?2 WHERE id = ?1", params![f.id, source])?;
    Ok(f.id)
}

/// Keep the source's modification time on a file (and its version) written now.
pub(crate) fn keep_modified(c: &Connection, file_id: i64, modified_at: Option<i64>) -> Result<(), FilesError> {
    if let Some(t) = modified_at.filter(|t| *t > 0) {
        c.execute("UPDATE files SET modified_at = ?2 WHERE id = ?1", params![file_id, t])?;
    }
    Ok(())
}

pub const SHARED_NAME: &str = "Shared with me";

/// "Google Drive (imported 2026-12-14)" (the browser sends it in the user's language).
pub fn default_root_name(now: i64) -> String {
    let day = chrono::DateTime::from_timestamp(now, 0).unwrap_or_default().format("%Y-%m-%d");
    format!("Google Drive (imported {day})")
}

// ---------------------------------------------------------------------------
// The jobs as the browser shows them
// ---------------------------------------------------------------------------

/// A skipped or failed file in the summary.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct ImportNotImported {
    pub name: String,
    /// skipped | failed
    pub state: String,
    /// The reason's code (skipped) or what went wrong (failed).
    pub reason: String,
}

/// One import with its progress and summary.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct FilesImportView {
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub id: i64,
    /// drive | takeout
    pub kind: String,
    /// running | stopped | done | error
    pub state: String,
    /// list | files
    pub phase: String,
    #[cfg_attr(feature = "ts-export", ts(type = "number | null"))]
    pub google_account_id: Option<i64>,
    pub account_email: Option<String>,
    pub archive_name: Option<String>,
    #[cfg_attr(feature = "ts-export", ts(type = "number | null"))]
    pub archive_size: Option<u64>,
    pub shared: bool,
    /// The top folder in Files (when it is still there).
    #[cfg_attr(feature = "ts-export", ts(type = "number | null"))]
    pub root_id: Option<i64>,
    pub root_name: Option<String>,
    #[cfg_attr(feature = "ts-export", ts(type = "number | null"))]
    pub started_at: Option<i64>,
    #[cfg_attr(feature = "ts-export", ts(type = "number | null"))]
    pub finished_at: Option<i64>,
    #[cfg_attr(feature = "ts-export", ts(type = "number | null"))]
    pub wait_until: Option<i64>,
    pub wait_reason: Option<String>,
    pub error_code: Option<String>,
    pub error: Option<String>,
    /// `FILES_IMPORT_API_DISABLED`: the Cloud console page that enables the Drive API.
    pub error_detail: Option<String>,
    pub counts: db::ImportCounts,
    /// Skipped files by reason code; failed ones under `failed`.
    #[cfg_attr(feature = "ts-export", ts(type = "Record<string, number>"))]
    pub reasons: std::collections::BTreeMap<String, i64>,
    /// Items outside My Drive left out (Shared with me not chosen).
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub shared_left_out: i64,
    /// The latest files not imported.
    pub not_imported: Vec<ImportNotImported>,
}

/// Files not imported listed in the summary.
const NOT_IMPORTED_LISTED: u32 = 50;

pub fn view(conn: &Connection, job: &db::Job) -> Result<FilesImportView, String> {
    let error_detail = match job.last_error_code.as_deref() {
        Some(codes::API_DISABLED) => job.last_error.as_deref().and_then(crate::calendar::google::api_error::disabled_url),
        _ => None,
    };
    let root_id = job.root_id.filter(|&id| fdb::live_folder(conn, Some(id)).is_ok());
    Ok(FilesImportView {
        id: job.id,
        kind: job.kind.clone(),
        state: job.state.clone(),
        phase: job.phase.clone(),
        google_account_id: job.google_account_id,
        account_email: job.account_email.clone(),
        archive_name: job.archive_name.clone(),
        archive_size: job.archive_size,
        shared: job.shared,
        root_id,
        root_name: root_id.and_then(|id| fdb::get(conn, id).ok()).map(|f| f.name),
        started_at: job.started_at,
        finished_at: job.finished_at,
        wait_until: job.wait_until,
        wait_reason: job.wait_reason.clone(),
        error_code: job.last_error_code.clone(),
        error: job.last_error.clone(),
        error_detail,
        counts: db::counts(conn, job.id)?,
        reasons: db::reasons(conn, job.id)?.into_iter().collect(),
        shared_left_out: job.shared_left_out,
        not_imported: db::not_imported(conn, job.id, NOT_IMPORTED_LISTED)?
            .into_iter()
            .map(|(name, state, reason)| ImportNotImported { name, state, reason })
            .collect(),
    })
}

pub fn views(conn: &Connection) -> Result<Vec<FilesImportView>, String> {
    db::jobs(conn)?.iter().map(|j| view(conn, j)).collect()
}

/// A reason short enough for the ledger and the summary.
pub(crate) fn short(text: &str) -> String {
    let t: String = text.chars().filter(|c| !c.is_control()).take(160).collect();
    t.trim().to_string()
}
