//! The text inside files, for the Files search: keeps each user's Files
//! index (`crate::search::files`) in step with their files and reads the
//! text of new contents with the attachment readers
//! (`crate::search::extract`: Rave's own readers, the built-in OCR, Tika),
//! with their type rules and size limits.
//!
//! - Every change to My files ([`changed`], from the routes' and the
//!   imports' realtime event) reconciles the user's index with the database:
//!   new files and versions are queued, renames rewrite the name, the trash
//!   and deletions take files out. That costs a read of the file rows and of
//!   the index's fast fields, no file is opened.
//! - At start, every user with files is reconciled once: files from before
//!   this feature (or before a schema change) are queued then, behind what
//!   users change ([`PRIO_BACKFILL`]). The queue is in the index, so a
//!   restart goes on where it was.
//! - One reader for the whole server reads the queued contents one at a
//!   time, a pause between files, users taking turns: it never takes more
//!   than one OCR worker. A content is read once, whatever number of files
//!   have it, and its text is kept while its blob is (trash, old versions).
//!   Failures are tried again after 15 min, 1 h, 4 h, then given up, as
//!   mail attachments; Tika down or the OCR busy pause the reader.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::Duration;

use tokio::sync::Notify;

use crate::config::AppConfig;
use crate::db::pool::DbPoolManager;
use crate::search::engine::SearchEngine;
use crate::search::extract::{ExtractError, Extractor};
use crate::search::files::{MAX_TEXT, Outcome, PRIO_BACKFILL, PRIO_CHANGE, Progress, Reconciled};

/// Files read per user before the next user's turn.
const PER_TURN: usize = 3;
/// Pause between two files: the backfill stays in the background.
#[cfg(not(test))]
const PAUSE: Duration = Duration::from_millis(250);
#[cfg(test)]
const PAUSE: Duration = Duration::ZERO;
/// Look again for retries that came due.
const SWEEP: Duration = Duration::from_secs(300);
/// After Tika was down or the OCR busy.
const BACK_OFF: Duration = Duration::from_secs(60);
/// Wait after start before the backfill: the server comes up first.
const START_DELAY: Duration = Duration::from_secs(30);

/// The readers' key, kept per user beside the index: when the readers
/// change (OCR turned on, other limits), files that gave no text are read
/// again.
const KEY_FILE: &str = "tantivy-files.readers";

pub struct Indexer {
    engine: Arc<SearchEngine>,
    pools: Arc<DbPoolManager>,
    data_dir: String,
    /// `FILES_DIR`, when set.
    files_dir: Option<String>,
}

static GLOBAL: OnceLock<Arc<Indexer>> = OnceLock::new();
static WAKE: LazyLock<Notify> = LazyLock::new(Notify::new);
/// Users with files waiting to be read.
static WAITING: LazyLock<Mutex<BTreeSet<String>>> = LazyLock::new(Mutex::default);
/// One reconcile at a time per user: it reads the database, then writes.
static SYNC_LOCKS: LazyLock<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> = LazyLock::new(Mutex::default);

fn sync_lock(user: &str) -> Arc<tokio::sync::Mutex<()>> {
    SYNC_LOCKS.lock().unwrap_or_else(|e| e.into_inner()).entry(user.to_string()).or_default().clone()
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// Users with an update on its way that has not read the database yet: a
/// change then needs no update of its own (an upload of many files is one
/// or two updates, not one per file).
static QUEUED: LazyLock<Mutex<std::collections::HashSet<String>>> = LazyLock::new(Mutex::default);

/// The user's files changed: bring their index up to date, in the
/// background. Nothing without `FILES_ENABLED` (no indexer then).
pub fn changed(user: &str) {
    let Some(ix) = GLOBAL.get().cloned() else { return };
    if !QUEUED.lock().unwrap_or_else(|e| e.into_inner()).insert(user.to_string()) {
        return;
    }
    let user = user.to_string();
    tokio::spawn(async move {
        let lock = sync_lock(&user);
        let _held = lock.lock().await;
        QUEUED.lock().unwrap_or_else(|e| e.into_inner()).remove(&user);
        if let Err(e) = ix.sync_locked(&user, PRIO_CHANGE).await {
            tracing::debug!(error = %e, "Files search: could not update the index");
        }
    });
}

/// The users' Files indexes, with the backfill and the reader. Only with
/// `FILES_ENABLED`.
pub fn spawn(config: Arc<AppConfig>, engine: Arc<SearchEngine>, pools: Arc<DbPoolManager>) {
    if !config.files_enabled {
        return;
    }
    let ix = Arc::new(Indexer::new(engine, pools, config.data_dir.clone(), config.files_dir().map(str::to_string)));
    if GLOBAL.set(ix.clone()).is_err() {
        return;
    }
    tokio::spawn(async move {
        tokio::time::sleep(START_DELAY).await;
        ix.backfill().await;
        ix.read_loop().await;
    });
}

/// How far reading the user's files has come (Settings, Status); `None`
/// without an index (Files off, nothing uploaded yet).
pub async fn progress(engine: &Arc<SearchEngine>, user: &str) -> Option<Progress> {
    if !engine.has_files_index(user) {
        return None;
    }
    let (engine, user) = (engine.clone(), user.to_string());
    tokio::task::spawn_blocking(move || engine.open_files_index(&user)?.progress()).await.ok()?.ok()
}

/// What one turn of reading did.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Turn {
    /// Nothing due.
    Idle,
    /// Contents read (or recorded as unreadable, or failed).
    Read(usize),
    /// The readers cannot go on now (Tika down, OCR busy): wait.
    Paused,
}

impl Indexer {
    pub fn new(engine: Arc<SearchEngine>, pools: Arc<DbPoolManager>, data_dir: String, files_dir: Option<String>) -> Self {
        Self { engine, pools, data_dir, files_dir }
    }

    /// Reconcile the user's index with their files; new contents are queued
    /// with `prio` (and the reader woken).
    pub async fn sync(&self, user: &str, prio: u64) -> Result<Reconciled, String> {
        let lock = sync_lock(user);
        let _held = lock.lock().await;
        self.sync_locked(user, prio).await
    }

    /// `sync`, under the user's sync lock.
    async fn sync_locked(&self, user: &str, prio: u64) -> Result<Reconciled, String> {
        if self.pools.gate().is_deleted(user) {
            return Ok(Reconciled::default());
        }
        let (live, blobs) = crate::db::pool::with_user_db(&self.pools, user, |c| {
            let live = super::db::live_contents(c).map_err(|e| format!("{e:?}"))?;
            let blobs = super::db::blob_shas(c).map_err(|e| format!("{e:?}"))?;
            Ok((live, blobs))
        })
        .await?;
        let (engine, u) = (self.engine.clone(), user.to_string());
        let done = tokio::task::spawn_blocking(move || engine.open_files_index(&u)?.reconcile(&live, &blobs, prio))
            .await
            .map_err(|e| e.to_string())??;
        if done.queued > 0 {
            WAITING.lock().unwrap_or_else(|e| e.into_inner()).insert(user.to_string());
            WAKE.notify_one();
        }
        Ok(done)
    }

    /// Requeue what gave no text when the readers changed since the user's
    /// files were last read.
    async fn check_readers(&self, user: &str, x: &Extractor) {
        let key = x.extractor_key();
        let path = std::path::Path::new(&self.data_dir).join(user).join(KEY_FILE);
        let known = tokio::fs::read_to_string(&path).await.ok();
        if known.as_deref() == Some(key.as_str()) {
            return;
        }
        if known.is_some() {
            let (engine, u) = (self.engine.clone(), user.to_string());
            match tokio::task::spawn_blocking(move || engine.open_files_index(&u)?.requeue_unread()).await {
                Ok(Ok(n)) if n > 0 => {
                    tracing::info!(files = n, "Files search: the text readers changed; files that gave no text are read again");
                    WAITING.lock().unwrap_or_else(|e| e.into_inner()).insert(user.to_string());
                }
                Ok(Ok(_)) => {}
                _ => return,
            }
        }
        let _ = tokio::fs::write(&path, key).await;
    }

    /// Once at start: every user with files reconciled, what is not read yet
    /// queued behind the users' changes.
    async fn backfill(&self) {
        let x = crate::search::extract::global().cloned();
        let mut queued = 0usize;
        for user in super::users_with_files(&self.data_dir, self.files_dir.as_deref()) {
            if self.pools.gate().is_deleted(&user) {
                continue;
            }
            if let Some(x) = &x {
                self.check_readers(&user, x).await;
            }
            match self.sync(&user, PRIO_BACKFILL).await {
                Ok(r) => queued += r.queued,
                Err(e) => tracing::warn!(error = %e, "Files search: could not bring a user's index up to date"),
            }
            if progress(&self.engine, &user).await.is_some_and(|p| p.pending > 0) {
                WAITING.lock().unwrap_or_else(|e| e.into_inner()).insert(user);
            }
        }
        if queued > 0 {
            tracing::info!(files = queued, "Files search: files queued to have their text read, in the background");
        }
    }

    /// The reader: users with files waiting take turns.
    async fn read_loop(&self) {
        loop {
            let Some(x) = crate::search::extract::global().cloned() else {
                tokio::time::sleep(SWEEP).await;
                continue;
            };
            let users: Vec<String> = WAITING.lock().unwrap_or_else(|e| e.into_inner()).iter().cloned().collect();
            let (mut worked, mut paused) = (false, false);
            for user in users {
                match self.read_turn(&user, &x, PER_TURN).await {
                    Ok(Turn::Read(_)) => worked = true,
                    Ok(Turn::Paused) => {
                        paused = true;
                        break;
                    }
                    Ok(Turn::Idle) => {
                        // Done, unless retries are still to come.
                        if !progress(&self.engine, &user).await.is_some_and(|p| p.pending > 0) {
                            WAITING.lock().unwrap_or_else(|e| e.into_inner()).remove(&user);
                        }
                    }
                    Err(e) => {
                        tracing::warn!(error = %e, "Files search: reading files' text failed");
                        WAITING.lock().unwrap_or_else(|e| e.into_inner()).remove(&user);
                    }
                }
            }
            if worked && !paused {
                continue;
            }
            tokio::select! {
                _ = WAKE.notified() => {}
                _ = tokio::time::sleep(if paused { BACK_OFF } else { SWEEP }) => {}
            }
        }
    }

    /// Read up to `max` of the user's queued contents.
    pub async fn read_turn(&self, user: &str, x: &Extractor, max: usize) -> Result<Turn, String> {
        if self.pools.gate().is_deleted(user) {
            return Ok(Turn::Idle);
        }
        if x.paused() {
            return Ok(Turn::Paused);
        }
        let (engine, u) = (self.engine.clone(), user.to_string());
        let ix = tokio::task::spawn_blocking(move || engine.open_files_index(&u)).await.map_err(|e| e.to_string())??;
        let ix2 = ix.clone();
        let due = tokio::task::spawn_blocking(move || ix2.due(now(), max * 4)).await.map_err(|e| e.to_string())??;
        let Some(store) = super::store::Store::for_user(&self.data_dir, self.files_dir.as_deref(), user) else { return Ok(Turn::Idle) };
        // Files not where the rows expect them (FILES_DIR): not read, or every
        // one would be recorded as giving no text.
        if super::check_placement_in(&self.data_dir, self.files_dir.as_deref(), &self.pools, user).await.is_err() {
            return Ok(Turn::Idle);
        }
        let mut read = 0usize;
        let mut seen = std::collections::HashSet::new();
        for d in due {
            if read >= max {
                break;
            }
            if !seen.insert(d.sha.clone()) {
                continue;
            }
            let ct = crate::search::tika::effective_type(&d.mime, Some(&d.name));
            let outcome = if !x.allows(&ct, d.size.max(0) as u64) {
                Outcome::Nothing
            } else {
                match tokio::fs::read(store.blob_path(&d.sha)).await {
                    // Gone with its file (emptied trash) since it was queued.
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Outcome::Nothing,
                    Err(e) => {
                        tracing::info!(error = %e, "Files search: could not open a file");
                        Outcome::Failed { now: now(), max_attempts: crate::db::attachment_index::MAX_ATTEMPTS as u64 }
                    }
                    Ok(data) if !x.allows(&ct, data.len() as u64) => Outcome::Nothing,
                    Ok(data) => {
                        let deadline = std::time::Instant::now() + x.timeout();
                        match x.extract_by(&data, &ct, MAX_TEXT, Some(deadline)).await {
                            Ok(text) => Outcome::Text(text),
                            Err(ExtractError::Unreadable(_)) => Outcome::Nothing,
                            // Not the file's fault: nothing recorded, later.
                            Err(ExtractError::Down(_) | ExtractError::Busy) => return Ok(if read > 0 { Turn::Read(read) } else { Turn::Paused }),
                            Err(e) => {
                                tracing::info!(error = %e, "Files search: reading a file's text failed; will retry");
                                Outcome::Failed { now: now(), max_attempts: crate::db::attachment_index::MAX_ATTEMPTS as u64 }
                            }
                        }
                    }
                }
            };
            let (ix3, sha) = (ix.clone(), d.sha.clone());
            tokio::task::spawn_blocking(move || ix3.set_result(&sha, &outcome)).await.map_err(|e| e.to_string())??;
            read += 1;
            tokio::time::sleep(PAUSE).await;
        }
        Ok(if read > 0 { Turn::Read(read) } else { Turn::Idle })
    }

    /// Tests: reconcile, then read everything due.
    #[cfg(test)]
    pub async fn settle(&self, user: &str, x: &Extractor) {
        self.sync(user, PRIO_CHANGE).await.unwrap();
        while let Turn::Read(_) = self.read_turn(user, x, 100).await.unwrap() {}
    }
}
