//! Background fetching: one task per (user, account, remote folder).
//!
//! Each task logs in, fetches what is new, then IDLEs in the folder for up
//! to 5 minutes (the poll that catches what IDLE missed, and the only check
//! on servers without IDLE) and fetches again. A dropped connection is
//! reconnected with backoff (5 s doubling to 10 min; a rejected login waits
//! 30 minutes so the other server does not lock the account).
//!
//! A supervisor checks every minute that the tasks of every user with
//! accounts are running with the current settings, and starts the daily
//! cleanup of accounts that have one. After each run of the inbox, deletions
//! here are mirrored to the source when the account has that on (`mirror`). Users with accounts are found once at
//! startup (one look at each database) and added when they save an account.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::Notify;
use tokio::task::JoinHandle;

use super::cycle;
use super::deliver::Role;
use super::import;
use super::{codes, FetchError, FetchService};
use crate::db;

/// How long a task IDLEs before checking anyway.
pub const POLL: Duration = Duration::from_secs(5 * 60);
const TICK: Duration = Duration::from_secs(60);
const MAX_BACKOFF: Duration = Duration::from_secs(600);
const AUTH_RETRY: Duration = Duration::from_secs(30 * 60);
/// Daily, the first a day after the setting was saved (time to preview).
const CLEANUP_EVERY: i64 = 24 * 3600;
/// After a run that stopped at `cleanup::MAX_PER_RUN`: the rest an hour later,
/// so a large archive is worked off in hours, not weeks.
const CLEANUP_CAPPED_AGAIN: i64 = 3600;

/// Whether the cleanup at the source is due: a day after the last run (or
/// after the setting was saved), an hour when the last run was capped.
fn cleanup_due(now: i64, last_at: Option<i64>, last_moved: Option<u32>, updated_at: i64) -> bool {
    let since = last_at.unwrap_or(0).max(updated_at);
    let capped = last_at.is_some_and(|at| at >= updated_at)
        && last_moved.is_some_and(|m| m as usize >= super::cleanup::MAX_PER_RUN);
    now - since >= if capped { CLEANUP_CAPPED_AGAIN } else { CLEANUP_EVERY }
}

struct AccountTasks {
    /// The account's `updated_at` the tasks were started with.
    version: i64,
    handles: Vec<JoinHandle<()>>,
}

#[derive(Default)]
pub struct Workers {
    pub(super) users: Mutex<HashSet<String>>,
    tasks: Mutex<HashMap<(String, i64), AccountTasks>>,
    cleaning: Mutex<HashSet<(String, i64)>>,
    backfilling: Mutex<HashSet<(String, i64)>>,
    imports: Mutex<HashMap<(String, i64), ImportTask>>,
    /// Mirroring deletions failed: (try again at, the wait that was used).
    pub(super) mirror_retry: Mutex<HashMap<(String, i64), (i64, i64)>>,
    /// Batches removing imported mail at the source (`source_cleanup`).
    pub(super) source_cleanups: Mutex<HashMap<(String, i64), super::source_cleanup::Task>>,
}

/// A running import (see `import`): stopped through `stop` + `wake`.
struct ImportTask {
    stop: Arc<AtomicBool>,
    wake: Arc<Notify>,
    handle: JoinHandle<()>,
}

/// Find the users with accounts and start the supervisor.
pub async fn start(svc: Arc<FetchService>, data_dir: &str) {
    for user in db::pool::users_with_db(data_dir) {
        if db::pool::with_user_db(&svc.db, &user, |c| Ok(db::fetch_accounts::has_enabled(c))).await.unwrap_or(false) {
            svc.workers.users.lock().unwrap().insert(user);
        }
    }
    tracing::info!(users = svc.workers.users.lock().unwrap().len(), "Other accounts: fetching started");
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(TICK);
        loop {
            interval.tick().await;
            svc.supervise().await;
        }
    });
}

impl FetchService {
    /// The user's accounts changed: bring their tasks in line now.
    pub async fn accounts_changed(self: &Arc<Self>, user_hash: &str) {
        self.workers.users.lock().unwrap().insert(user_hash.to_string());
        self.supervise_user(user_hash).await;
    }

    async fn supervise(self: &Arc<Self>) {
        let users: Vec<String> = self.workers.users.lock().unwrap().iter().cloned().collect();
        for user in users {
            self.supervise_user(&user).await;
            self.report_spam_changes(&user).await;
        }
    }

    /// Stop fetching for a user (see `crate::users::shutdown`): their tasks
    /// are aborted and returned, to wait for them. The supervisor leaves the
    /// user alone until they save an account again.
    pub fn stop_user(&self, user_hash: &str) -> Vec<JoinHandle<()>> {
        self.workers.users.lock().unwrap().remove(user_hash);
        let mut handles = Vec::new();
        self.workers.tasks.lock().unwrap().retain(|(u, _), t| {
            if u != user_hash {
                return true;
            }
            t.handles.iter().for_each(JoinHandle::abort);
            handles.append(&mut t.handles);
            false
        });
        self.workers.imports.lock().unwrap().retain(|(u, _), t| {
            if u != user_hash {
                return true;
            }
            t.handle.abort();
            false
        });
        self.workers.source_cleanups.lock().unwrap().retain(|(u, _), t| {
            if u != user_hash {
                return true;
            }
            t.abort();
            false
        });
        self.forget_session(user_hash);
        self.account_locks.lock().unwrap().retain(|(u, _), _| u != user_hash);
        self.tokens.forget_user(user_hash);
        handles
    }

    /// Whether a fetch task runs for the user.
    #[cfg(test)]
    pub fn has_tasks(&self, user_hash: &str) -> bool {
        self.workers.tasks.lock().unwrap().keys().any(|(u, _)| u == user_hash)
    }

    async fn supervise_user(self: &Arc<Self>, user_hash: &str) {
        if self.db.gate().is_closed(user_hash) {
            self.stop_user(user_hash);
            return;
        }
        let accounts = match db::pool::with_user_db(&self.db, user_hash, db::fetch_accounts::list_accounts).await {
            Ok(a) => a,
            Err(e) => {
                tracing::warn!(error = %e, "Other accounts: could not read the accounts");
                return;
            }
        };
        // Imports run whether or not the account fetches new mail.
        let jobs = db::pool::with_user_db(&self.db, user_hash, db::fetch_import::list_jobs).await.unwrap_or_default();
        for job in jobs.iter().filter(|j| j.state == db::fetch_import::state::RUNNING) {
            if accounts.iter().any(|a| a.id == job.account_id) {
                self.ensure_import(user_hash, job.account_id);
            }
        }
        // So do batches removing imported mail at the source.
        let cleaning = db::pool::with_user_db(&self.db, user_hash, db::import_cleanup::running).await.unwrap_or_default();
        for id in &cleaning {
            if accounts.iter().any(|a| a.id == *id) {
                self.ensure_source_cleanup(user_hash, *id);
            }
        }
        let importing = jobs.iter().any(|j| j.state == db::fetch_import::state::RUNNING) || !cleaning.is_empty();
        let enabled: Vec<_> = accounts.into_iter().filter(|a| a.enabled && !self.is_own_mailbox(&a.local_login, &a.username)).collect();
        let wanted: HashMap<i64, i64> = enabled.iter().map(|a| (a.id, a.updated_at)).collect();
        {
            let mut tasks = self.workers.tasks.lock().unwrap();
            tasks.retain(|(u, id), t| {
                let keep = u != user_hash || wanted.get(id) == Some(&t.version) && t.handles.iter().all(|h| !h.is_finished());
                if !keep {
                    t.handles.iter().for_each(JoinHandle::abort);
                }
                keep
            });
        }
        if enabled.is_empty() {
            if !importing {
                self.workers.users.lock().unwrap().remove(user_hash);
            }
            return;
        }
        for account in &enabled {
            let key = (user_hash.to_string(), account.id);
            if !self.workers.tasks.lock().unwrap().contains_key(&key) {
                let wake = Arc::new(Notify::new());
                let mut roles = vec![Role::Inbox];
                if account.fetch_spam {
                    roles.push(Role::Spam);
                }
                let handles = roles
                    .into_iter()
                    .map(|role| {
                        let svc = Arc::clone(self);
                        let (user, id, wake) = (user_hash.to_string(), account.id, Arc::clone(&wake));
                        tokio::spawn(async move { svc.folder_task(user, id, role, wake).await })
                    })
                    .collect();
                self.workers.tasks.lock().unwrap().insert(key, AccountTasks { version: account.updated_at, handles });
            }
            if account.backfill_days.is_some() {
                self.spawn_backfill(user_hash, account.id);
            }
            if let Some(days) = account.cleanup_days
                && cleanup_due(super::now(), account.last_cleanup_at, account.last_cleanup_moved, account.updated_at)
            {
                self.spawn_cleanup(user_hash, account.id, days);
            }
        }
    }

    /// Existing mail was asked for: fetch the whole account once (which then
    /// clears the request). Retried by the supervisor until it succeeds.
    fn spawn_backfill(self: &Arc<Self>, user_hash: &str, id: i64) {
        let key = (user_hash.to_string(), id);
        if !self.workers.backfilling.lock().unwrap().insert(key.clone()) {
            return;
        }
        let svc = Arc::clone(self);
        tokio::spawn(async move {
            if let Err(e) = svc.fetch_now(&key.0, id).await {
                tracing::warn!(account = id, error = %e, "Other accounts: fetching existing mail failed");
            }
            svc.workers.backfilling.lock().unwrap().remove(&key);
        });
    }

    fn spawn_cleanup(self: &Arc<Self>, user_hash: &str, id: i64, days: u32) {
        let key = (user_hash.to_string(), id);
        if !self.workers.cleaning.lock().unwrap().insert(key.clone()) {
            return;
        }
        let svc = Arc::clone(self);
        tokio::spawn(async move {
            if let Err(e) = svc.cleanup_now(&key.0, id, Some(days), true).await {
                tracing::warn!(account = id, error = %e, "Other accounts: daily cleanup failed");
                // Try again in a day, not every minute.
                let at = super::now();
                let _ = db::pool::with_user_db(&svc.db, &key.0, move |c| db::fetch_accounts::set_cleanup_result(c, id, at, 0)).await;
            }
            svc.workers.cleaning.lock().unwrap().remove(&key);
        });
    }

    /// Start an account's import (or resume it): a stopped or finished one
    /// runs from where it stood. One per user.
    pub async fn import_start(self: &Arc<Self>, user_hash: &str, id: i64) -> Result<(), FetchError> {
        self.import_start_with(user_hash, id, None).await
    }

    /// `import_start`; with `folders` (the source folders and whether each is
    /// chosen, and the prefix here) the job becomes a folders import (#97).
    pub async fn import_start_with(
        self: &Arc<Self>,
        user_hash: &str,
        id: i64,
        folders: Option<db::fetch_import::FolderChoices>,
    ) -> Result<(), FetchError> {
        self.load_fetchable(user_hash, id).await?;
        let now = super::now();
        // Looked at and started under the write lock: two starts at once
        // do not both find no other import running.
        let started = db::pool::with_user_db(&self.db, user_hash, move |c| {
            db::write_atomic(c, |c| {
                if db::fetch_import::running(c)?.is_some_and(|other| other != id) {
                    return Ok(false);
                }
                if let Some(choices) = &folders {
                    db::fetch_import::set_kind(c, id, Some(choices), now)?;
                }
                db::fetch_import::start(c, id, now)?;
                Ok(true)
            })
        })
        .await
        .map_err(|e| FetchError::new(codes::PROTOCOL, &e))?;
        if !started {
            return Err(FetchError::new(codes::IMPORT_BUSY, "Another account is being imported; one at a time"));
        }
        self.workers.users.lock().unwrap().insert(user_hash.to_string());
        // A task still winding down from a Stop is replaced.
        if let Some(old) = self.workers.imports.lock().unwrap().remove(&(user_hash.to_string(), id)) {
            old.handle.abort();
        }
        self.ensure_import(user_hash, id);
        Ok(())
    }

    /// Stop an account's import; what was imported stays.
    pub async fn import_stop(&self, user_hash: &str, id: i64) -> Result<(), FetchError> {
        let now = super::now();
        db::pool::with_user_db(&self.db, user_hash, move |c| match db::fetch_import::get_job(c, id)? {
            Some(j) if j.state == db::fetch_import::state::RUNNING => db::fetch_import::set_state(c, id, db::fetch_import::state::STOPPED, now),
            _ => Ok(()),
        })
        .await
        .map_err(|e| FetchError::new(codes::PROTOCOL, &e))?;
        if let Some(t) = self.workers.imports.lock().unwrap().get(&(user_hash.to_string(), id)) {
            t.stop.store(true, Ordering::Relaxed);
            t.wake.notify_one();
        }
        Ok(())
    }

    /// Whether an import task runs for the account.
    #[cfg(test)]
    pub fn importing(&self, user_hash: &str, id: i64) -> bool {
        self.workers.imports.lock().unwrap().get(&(user_hash.to_string(), id)).is_some_and(|t| !t.handle.is_finished())
    }

    fn ensure_import(self: &Arc<Self>, user_hash: &str, id: i64) {
        let key = (user_hash.to_string(), id);
        let mut imports = self.workers.imports.lock().unwrap();
        if imports.get(&key).is_some_and(|t| !t.handle.is_finished()) {
            return;
        }
        let (stop, wake) = (Arc::new(AtomicBool::new(false)), Arc::new(Notify::new()));
        let svc = Arc::clone(self);
        let (user, s, w) = (user_hash.to_string(), Arc::clone(&stop), Arc::clone(&wake));
        let handle = tokio::spawn(async move { svc.import_task(user, id, s, w).await });
        imports.insert(key, ImportTask { stop, wake, handle });
    }

    /// Run an import until it is done, stopped or fails, waiting where it says.
    async fn import_task(self: Arc<Self>, user: String, id: i64, stop: Arc<AtomicBool>, wake: Arc<Notify>) {
        let mut rs = import::RunState::default();
        loop {
            if self.db.gate().is_closed(&user) || stop.load(Ordering::Relaxed) {
                return;
            }
            match import::run_once(&self, &user, id, &import::SystemClock, &mut rs, &stop).await {
                import::Outcome::Wait { until, reason } => {
                    let now = super::now();
                    let _ = db::pool::with_user_db(&self.db, &user, move |c| db::fetch_import::set_wait(c, id, Some(until), Some(reason), now)).await;
                    let secs = (until - now).clamp(1, 24 * 3600) as u64;
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(secs)) => {}
                        _ = wake.notified() => {}
                    }
                }
                _ => return,
            }
        }
    }

    /// Keep one remote folder of an account fetched.
    async fn folder_task(self: Arc<Self>, user: String, id: i64, role: Role, wake: Arc<Notify>) {
        let mut backoff = Duration::from_secs(5);
        loop {
            // Started just as the user was shut down: let it go.
            if self.db.gate().is_closed(&user) {
                return;
            }
            let wait = match self.watch_folder(&user, id, role, &wake).await {
                Ok(()) => return,
                Err(e) if e.is_auth() => AUTH_RETRY,
                Err(e) if e.code == codes::NEEDS_LOGIN => POLL,
                Err(_) => backoff,
            };
            backoff = (backoff * 2).min(MAX_BACKOFF);
            tokio::select! {
                _ = tokio::time::sleep(wait) => {}
                _ = wake.notified() => {}
            }
        }
    }

    /// Connect and fetch until something fails. `Ok` when the account is
    /// gone or no longer has this folder.
    async fn watch_folder(&self, user: &str, id: i64, role: Role, wake: &Notify) -> Result<(), FetchError> {
        let account = match self.load(user, id).await {
            Ok(a) if a.enabled && !self.is_own_mailbox(&a.local_login, &a.username) => a,
            _ => return Ok(()),
        };
        let fail = |e: FetchError| async move {
            tracing::warn!(account = id, role = role.as_str(), error = %e, "Other accounts: fetch failed");
            self.record(user, id, Err(e.clone())).await;
            e
        };
        let login = match self.login_for(user, &account).await {
            Ok(l) => l,
            Err(e) => return Err(fail(e).await),
        };
        let mut session = match self.connector.connect(&login).await {
            Ok(s) => s,
            Err(e) => return Err(fail(e).await),
        };
        let folders = match session.list_folders().await {
            Ok(f) => f,
            Err(e) => return Err(fail(e).await),
        };
        let Some(name) = cycle::folder_for(&folders, role) else {
            session.logout().await;
            return Ok(());
        };
        loop {
            if self.db.gate().is_closed(user) {
                session.logout().await;
                return Ok(());
            }
            let result = {
                let lock = self.account_lock(user, id);
                let _one = lock.lock().await;
                let mut account = self.load(user, id).await?;
                // Existing mail (backfill) is fetched by a run of the whole
                // account (`accounts_changed`), which then clears the request.
                account.backfill_days = None;
                let fetched = cycle::fetch_folder(self, user, &account, session.as_mut(), role, &name).await;
                // Deletions here go to the source on the inbox's runs; the
                // folder is selected again for IDLE.
                if fetched.is_ok() && role == Role::Inbox && account.mirror_deletes != db::fetch_accounts::mirror::OFF {
                    self.mirror_after_fetch(user, &account, session.as_mut()).await;
                    session.select(&name).await.and(fetched)
                } else {
                    fetched
                }
            };
            match result {
                Ok(report) => {
                    if report.fetched > 0 {
                        tracing::info!(account = id, role = role.as_str(), fetched = report.fetched, "Other accounts: fetched");
                    }
                    self.record(user, id, Ok(())).await;
                }
                Err(e) => {
                    session.logout().await;
                    return Err(fail(e).await);
                }
            }
            if let Err(e) = session.idle(POLL, wake).await {
                return Err(fail(e).await);
            }
        }
    }
}

#[cfg(test)]
mod cleanup_due_tests {
    use super::{cleanup_due, CLEANUP_CAPPED_AGAIN, CLEANUP_EVERY};
    use crate::fetch::cleanup::MAX_PER_RUN;

    const SAVED: i64 = 1_000_000;

    #[test]
    fn the_first_run_waits_a_day_after_saving() {
        assert!(!cleanup_due(SAVED + CLEANUP_EVERY - 1, None, None, SAVED));
        assert!(cleanup_due(SAVED + CLEANUP_EVERY, None, None, SAVED));
    }

    #[test]
    fn a_capped_run_continues_an_hour_later() {
        let last = SAVED + CLEANUP_EVERY;
        let max = Some(MAX_PER_RUN as u32);
        assert!(!cleanup_due(last + CLEANUP_CAPPED_AGAIN - 1, Some(last), max, SAVED));
        assert!(cleanup_due(last + CLEANUP_CAPPED_AGAIN, Some(last), max, SAVED));
    }

    #[test]
    fn a_run_below_the_cap_waits_a_day() {
        let last = SAVED + CLEANUP_EVERY;
        assert!(!cleanup_due(last + CLEANUP_CAPPED_AGAIN, Some(last), Some(271), SAVED));
        assert!(cleanup_due(last + CLEANUP_EVERY, Some(last), Some(271), SAVED));
    }

    #[test]
    fn saving_the_setting_again_restarts_the_day() {
        // Capped run, then the setting is changed: preview time again.
        let last = SAVED + CLEANUP_EVERY;
        let resaved = last + 10;
        let max = Some(MAX_PER_RUN as u32);
        assert!(!cleanup_due(resaved + CLEANUP_CAPPED_AGAIN, Some(last), max, resaved));
        assert!(cleanup_due(resaved + CLEANUP_EVERY, Some(last), max, resaved));
    }
}

