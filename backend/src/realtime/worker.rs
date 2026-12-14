use std::sync::{Arc, RwLock};
use std::time::Duration;

use dashmap::DashMap;
use tokio::sync::Notify;
use tokio::task::JoinHandle;

use crate::config::AppConfig;
use crate::db;
use crate::imap::client::{ImapClient, ImapCredentials};
use crate::mail_transport::MailTransport;
use crate::realtime::events::EventBus;
use crate::realtime::idle;
use crate::realtime::sync::run_sync;
use crate::search::engine::SearchEngine;
use crate::smtp::client::SmtpClient;

/// How long a worker waits for a wake-up before shutting itself down.
/// Generous relative to the 30s keepalive cadence so a connected user's
/// worker never times out under normal use; only truly abandoned workers
/// (no WS connection, no IDLE, nobody polling) get reaped.
const WORKER_IDLE_TIMEOUT_SECS: u64 = 600;

/// Ceiling on a single sync cycle so one hung IMAP call can't wedge a
/// user's worker forever.
const SYNC_CYCLE_TIMEOUT_SECS: u64 = 120;

/// Owns exactly one background sync worker per user.
///
/// Anything that wants a user's cache refreshed — IDLE waking up, a stale
/// folder view, a periodic keepalive — calls `ensure_worker` and rings the
/// returned bell. The worker is spawned on first use, coalesces repeated
/// rings into a single sync cycle, and self-terminates after sitting idle;
/// a later `ensure_worker` call respawns it on demand. Nothing here is
/// tied to a specific caller's lifecycle (unlike `IdleManager`, which is
/// torn down explicitly on WebSocket disconnect) — that's deliberate, so
/// future callers (e.g. an outbox worker) can reuse a running worker or
/// spawn one without knowing who else depends on it.
/// App-wide services a sync cycle needs. All are long-lived singletons
/// (same `Arc` for the process lifetime) — captured once here instead of
/// being re-threaded through every caller of `ensure_worker`.
pub struct SyncWorkerManager {
    config: Arc<AppConfig>,
    imap_client: Arc<dyn ImapClient>,
    event_bus: Arc<EventBus>,
    search_engine: Arc<SearchEngine>,
    smtp_client: Arc<dyn SmtpClient>,
    transport: Arc<MailTransport>,
    db_pool_manager: Arc<db::pool::DbPoolManager>,
    bells: DashMap<String, Arc<Notify>>,
    tasks: DashMap<String, JoinHandle<()>>,
    /// Credentials of each running worker, read at the start of every cycle
    /// so `update_password` reaches a worker without restarting it.
    creds: DashMap<String, Arc<RwLock<ImapCredentials>>>,
}

impl SyncWorkerManager {
    pub fn new(
        config: Arc<AppConfig>,
        imap_client: Arc<dyn ImapClient>,
        event_bus: Arc<EventBus>,
        search_engine: Arc<SearchEngine>,
        smtp_client: Arc<dyn SmtpClient>,
        transport: Arc<MailTransport>,
        db_pool_manager: Arc<db::pool::DbPoolManager>,
    ) -> Self {
        Self {
            config,
            imap_client,
            event_bus,
            search_engine,
            smtp_client,
            transport,
            db_pool_manager,
            bells: DashMap::new(),
            tasks: DashMap::new(),
            creds: DashMap::new(),
        }
    }

    /// Ensure a sync worker is running for this user (spawning one if
    /// there's none, or if the previous one already exited — from its own
    /// idle timeout or a panic), and return its wake-up bell. Ringing the
    /// bell (`Notify::notify_one`) schedules a sync cycle.
    pub fn ensure_worker(&self, user_hash: String, creds: ImapCredentials) -> Arc<Notify> {
        // The shard lock is held from the check to the insert, so `stop`
        // cannot slip in between and leave a worker behind.
        let entry = self.tasks.entry(user_hash.clone());
        if let dashmap::mapref::entry::Entry::Occupied(task) = &entry
            && !task.get().is_finished()
            && let Some(bell) = self.bells.get(&user_hash)
        {
            return bell.clone();
        }
        // Shut down: a bell nobody listens to.
        if self.user_closed(&user_hash) {
            return Arc::new(Notify::new());
        }

        let bell = Arc::new(Notify::new());
        self.bells.insert(user_hash.clone(), bell.clone());
        let creds = Arc::new(RwLock::new(creds));
        self.creds.insert(user_hash.clone(), creds.clone());

        let worker_user_hash = user_hash.clone();
        let worker_bell = bell.clone();
        let deps = WorkerDeps {
            config: self.config.clone(),
            imap_client: self.imap_client.clone(),
            event_bus: self.event_bus.clone(),
            search_engine: self.search_engine.clone(),
            smtp_client: self.smtp_client.clone(),
            transport: self.transport.clone(),
            db_pool_manager: self.db_pool_manager.clone(),
        };
        let handle = tokio::spawn(async move {
            worker_loop(worker_user_hash, creds, deps, worker_bell).await;
        });
        entry.insert(handle);

        bell
    }

    /// Whether the user is shut down (see `crate::users::shutdown`): no
    /// worker, and no IDLE that would ring one.
    pub fn user_closed(&self, user_hash: &str) -> bool {
        self.db_pool_manager.gate().is_closed(user_hash)
    }

    /// Stop the user's worker (aborted at its next await) and forget its
    /// state. Returns the task, to wait for it.
    pub fn stop(&self, user_hash: &str) -> Option<JoinHandle<()>> {
        let handle = self.tasks.remove(user_hash).map(|(_, h)| h);
        if let Some(h) = &handle {
            h.abort();
        }
        self.bells.remove(user_hash);
        self.creds.remove(user_hash);
        SYNC_STATE.remove(user_hash);
        BELLS.remove(user_hash);
        URGENT.remove(user_hash);
        handle
    }

    /// Hand a running worker the user's new password (after a password
    /// change). A worker that isn't running picks up fresh credentials from
    /// whoever spawns it next.
    pub fn update_password(&self, user_hash: &str, password: &str) {
        if let Some(creds) = self.creds.get(user_hash) {
            creds.write().unwrap_or_else(|e| e.into_inner()).password = password.to_string();
        }
    }
}

/// Long-lived services a sync worker's cycle needs, bundled so `worker_loop`
/// takes one param instead of threading each `Arc` through separately.
#[derive(Clone)]
struct WorkerDeps {
    config: Arc<AppConfig>,
    imap_client: Arc<dyn ImapClient>,
    event_bus: Arc<EventBus>,
    search_engine: Arc<SearchEngine>,
    smtp_client: Arc<dyn SmtpClient>,
    transport: Arc<MailTransport>,
    db_pool_manager: Arc<db::pool::DbPoolManager>,
}

/// Outcome of a user's sync cycles, for Settings → Account → Status.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SyncState {
    /// Last cycle that finished without error (Unix seconds).
    pub last_ok: Option<i64>,
    /// The last cycle's error, when it failed: (Unix seconds, message).
    pub last_error: Option<(i64, String)>,
}

static SYNC_STATE: std::sync::LazyLock<DashMap<String, SyncState>> = std::sync::LazyLock::new(DashMap::new);

/// How the user's syncs went since the server started.
pub fn sync_state(user_hash: &str) -> SyncState {
    SYNC_STATE.get(user_hash).map(|s| s.clone()).unwrap_or_default()
}

fn record_sync(user_hash: &str, result: Result<(), String>) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let mut state = SYNC_STATE.entry(user_hash.to_string()).or_default();
    match result {
        Ok(()) => {
            state.last_ok = Some(now);
            state.last_error = None;
        }
        Err(e) => state.last_error = Some((now, e)),
    }
}

impl SyncWorkerManager {
    /// Whether a sync worker is running for the user.
    pub fn is_running(&self, user_hash: &str) -> bool {
        self.tasks.get(user_hash).is_some_and(|t| !t.is_finished())
    }
}

/// Each running worker's bell, so long work inside a sync cycle (the deep
/// indexer) can notice that new mail is waiting and hand over early.
static BELLS: std::sync::LazyLock<DashMap<String, Arc<Notify>>> = std::sync::LazyLock::new(DashMap::new);

/// Users with news from the server (IDLE/NOTIFY) since their cycle began.
/// Only these make the deep indexer hand over: the keepalive rings of every
/// open tab and the background watch (each 30 s) did too, so on a busy
/// account it yielded and restarted its folder sweep all the time.
static URGENT: std::sync::LazyLock<DashMap<String, ()>> = std::sync::LazyLock::new(DashMap::new);

/// The server reported changes for this user: ring the worker and let a
/// running deep index cycle hand over.
pub(crate) fn ring_urgent(user_hash: &str, bell: &Notify) {
    URGENT.insert(user_hash.to_string(), ());
    bell.notify_one();
}

/// A copy was just added to one of the user's folders (the Sent copy of a
/// message sent): ring the user's sync worker, if one runs, so it caches the
/// copy and announces the folder now instead of at the next keepalive. With
/// no worker running, the next list of that folder pokes one.
pub(crate) fn ring_after_append(user_hash: &str) {
    if let Some(bell) = BELLS.get(user_hash).map(|b| b.clone()) {
        ring_urgent(user_hash, &bell);
    }
}

/// A bell registered as a running worker's, for tests of what rings it.
#[cfg(test)]
pub(crate) fn test_bell(user_hash: &str) -> Arc<Notify> {
    let bell = Arc::new(Notify::new());
    BELLS.insert(user_hash.to_string(), bell.clone());
    bell
}

/// True if the server reported news since the cycle began (consumed). The
/// worker's bell is still rung, so it runs the next cycle at once.
pub(crate) fn wake_pending(user_hash: &str) -> bool {
    if URGENT.remove(user_hash).is_none() {
        return false;
    }
    if let Some(bell) = BELLS.get(user_hash).map(|b| b.clone()) {
        bell.notify_one();
    }
    true
}

async fn worker_loop(user_hash: String, shared_creds: Arc<RwLock<ImapCredentials>>, deps: WorkerDeps, bell: Arc<Notify>) {
    let WorkerDeps { config, imap_client, event_bus, search_engine, smtp_client, transport, db_pool_manager } = deps;
    BELLS.insert(user_hash.clone(), bell.clone());
    loop {
        tokio::select! {
            _ = bell.notified() => {}
            _ = tokio::time::sleep(Duration::from_secs(WORKER_IDLE_TIMEOUT_SECS)) => {
                tracing::debug!(user_hash = %user_hash, "Sync worker idle timeout, shutting down");
                return;
            }
        }

        // Stopping: no new cycle; one running holds the shutdown until done
        // (or the grace period is over).
        if crate::shutdown::is_requested() {
            return;
        }
        let _busy = crate::shutdown::busy();

        let creds = shared_creds.read().unwrap_or_else(|e| e.into_inner()).clone();
        // An index made by an older version (other fields) is recreated empty
        // when opened; fill it again (and finish a rebuild a restart cut short).
        crate::search::rebuild::start_if_requested(&search_engine, &db_pool_manager, &user_hash).await;
        // A tag job (archive a folder as tags, merge, restore) a restart cut short.
        crate::tag_jobs::resume_pending(crate::tag_jobs::JobCtx {
            imap: imap_client.clone(),
            creds: creds.clone(),
            db: db_pool_manager.clone(),
            user_hash: user_hash.clone(),
            events: Some(event_bus.clone()),
            search: Some(search_engine.clone()),
        })
        .await;
        let max_uid_before = inbox_max_uid(&db_pool_manager, &user_hash).await;

        match tokio::time::timeout(
            Duration::from_secs(SYNC_CYCLE_TIMEOUT_SECS),
            run_sync(crate::realtime::sync::SyncCtx {
                user_hash: &user_hash,
                creds: &creds,
                imap_client: imap_client.as_ref(),
                event_bus: &event_bus,
                search_engine: &search_engine,
                db_pool_manager: &db_pool_manager,
            }),
        ).await {
            Ok(Ok(())) => record_sync(&user_hash, Ok(())),
            Ok(Err(e)) => {
                tracing::warn!(user_hash = %user_hash, error = %e, "Sync worker cycle failed, will retry on next wake-up");
                record_sync(&user_hash, Err(e.to_string()));
            }
            Err(_) => {
                tracing::warn!(user_hash = %user_hash, "Sync worker cycle timed out, will retry on next wake-up");
                record_sync(&user_hash, Err("The sync took too long and was stopped".to_string()));
            }
        }

        // Snoozed mail whose time has come goes back now; the next cycle
        // (rung at once) picks it up where it lands.
        let woken = tokio::time::timeout(
            Duration::from_secs(SYNC_CYCLE_TIMEOUT_SECS),
            crate::snooze::wake_due(crate::snooze::Ctx {
                user_hash: &user_hash,
                creds: &creds,
                imap_client: imap_client.as_ref(),
                db_pool_manager: &db_pool_manager,
                event_bus: &event_bus,
                search_engine: &search_engine,
            }),
        )
        .await
        .unwrap_or(0);
        // Sent messages without a reply whose follow-up reminder is due come back.
        let followed = tokio::time::timeout(
            Duration::from_secs(SYNC_CYCLE_TIMEOUT_SECS),
            crate::follow_up::fire_due(crate::snooze::Ctx {
                user_hash: &user_hash,
                creds: &creds,
                imap_client: imap_client.as_ref(),
                db_pool_manager: &db_pool_manager,
                event_bus: &event_bus,
                search_engine: &search_engine,
            }),
        )
        .await
        .unwrap_or(0);
        if woken > 0 || followed > 0 {
            bell.notify_one();
        }
        // Old mail in the Trash and Junk folders, once a day when turned on.
        let _ = tokio::time::timeout(
            Duration::from_secs(SYNC_CYCLE_TIMEOUT_SECS),
            crate::auto_empty::run_due(crate::auto_empty::Ctx {
                user_hash: &user_hash,
                creds: &creds,
                imap_client: imap_client.as_ref(),
                db_pool_manager: &db_pool_manager,
                event_bus: Some(&event_bus),
            }),
        )
        .await;

        let max_uid_after = inbox_max_uid(&db_pool_manager, &user_hash).await;
        if max_uid_after > max_uid_before {
            let bg_user_hash = user_hash.clone();
            let bg_config = config.clone();
            let bg_creds = creds.clone();
            let bg_smtp = smtp_client.clone();
            let bg_imap = imap_client.clone();
            let bg_transport = transport.clone();
            let bg_event_bus = event_bus.clone();
            let bg_db_pool_manager = db_pool_manager.clone();
            tokio::spawn(async move {
                idle::process_new_messages(
                    idle::MessageProcessingCtx {
                        user_hash: &bg_user_hash,
                        config: &bg_config,
                        creds: &bg_creds,
                        smtp_client: &bg_smtp,
                        imap_client: &bg_imap,
                        transport: &bg_transport,
                        event_bus: &bg_event_bus,
                        db_pool_manager: &bg_db_pool_manager,
                    },
                    max_uid_before,
                ).await;
            });
        }
    }
}

async fn inbox_max_uid(db_pool_manager: &db::pool::DbPoolManager, user_hash: &str) -> u32 {
    db::pool::with_user_db(db_pool_manager, user_hash, |conn| {
        Ok(db::messages::max_uid(conn, "INBOX").unwrap_or(0))
    })
    .await
    .unwrap_or(0)
}
