//! Background watch: keeps IMAP IDLE and the sync worker running for users
//! who want mail push notifications or the vacation responder, also while no
//! Rav window is open (normally both only run while a WebSocket is connected).
//! It also keeps the outbox worker running for users with mail scheduled for
//! later ("Send later"), so it goes on time without a client and after a
//! server restart (the outbox worker itself only holds the login in memory).
//!
//! - A user is remembered when a WebSocket connects, with the IMAP login of
//!   that session. The login is kept AES-256-GCM encrypted with a server key
//!   in `data_dir/background.key`, in the user's database
//!   (`background_login`, with the last time a client was seen), so the watch
//!   survives restarts. Whoever has the whole data directory can decrypt it;
//!   that is the price of watching without a browser. Logins from before
//!   (`data_dir/<user_hash>/background.bin`) are moved into the database at
//!   startup; the file is deleted once the row is stored.
//! - Every minute each remembered user is checked: watched while they have a
//!   push subscription, the vacation responder on or snoozed mail, released
//!   otherwise; the outbox worker is (re)started while they have scheduled
//!   mail waiting, and when a snooze is due the user's sync worker is rung at
//!   once (it moves the mail back, see `crate::snooze`; so is the daily
//!   emptying of the Trash and Junk folders, `crate::auto_empty`). The first check runs
//!   right after startup.
//! - A user is forgotten when the last session of the mailbox signs out, when
//!   no Rav client has been connected for the session timeout (not while
//!   scheduled mail still waits, nor while they fetch mail from other
//!   accounts, see `crate::fetch`), and when the server rejects the stored
//!   password (changed elsewhere). Mail scheduled by a forgotten user waits
//!   for their next sign-in.
//! - A badge client (an app token on `/api/badge`, see `routes::badge`) counts
//!   as a connected client: it keeps the login from being dropped, and the
//!   mail is watched while it asked within `BADGE_HOLD_SECS`, so the unread
//!   count stays fresh without a browser. It never stores a login itself.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use tokio::task::JoinHandle;

use crate::db;
use crate::imap::client::ImapCredentials;
use crate::mail_transport::MailTransport;
use crate::realtime::idle::IdleManager;
use crate::realtime::outbox_worker::OutboxWorkerManager;
use crate::realtime::worker::SyncWorkerManager;

const LEGACY_FILE: &str = "background.bin";
const TICK: Duration = Duration::from_secs(60);
/// While a client stays connected, `last_seen` is written to the database this often.
const SAVE_SEEN_EVERY: u64 = 3600;
/// How long after a badge client's last request mail stays watched for it
/// (an open stream asks every 30 s, a polling client every minute or so).
const BADGE_HOLD_SECS: u64 = 600;

static GLOBAL: OnceLock<Arc<BackgroundWatch>> = OnceLock::new();

/// The running watch, once [`init`] has been called.
pub fn global() -> Option<&'static Arc<BackgroundWatch>> {
    GLOBAL.get()
}

/// The encrypted part of a stored login.
#[derive(Serialize, Deserialize)]
struct Stored {
    host: String,
    port: u16,
    tls: bool,
    email: String,
    password: String,
}

/// The old `background.bin` held `last_seen` inside the ciphertext.
#[derive(Deserialize)]
struct LegacyStored {
    #[serde(flatten)]
    login: Stored,
    /// Last time a Rav client connected (Unix seconds).
    last_seen: u64,
}

impl Stored {
    fn from_creds(c: &ImapCredentials) -> Self {
        Stored { host: c.host.clone(), port: c.port, tls: c.tls, email: c.email.clone(), password: c.password.clone() }
    }

    fn into_creds(self) -> ImapCredentials {
        ImapCredentials { host: self.host, port: self.port, tls: self.tls, email: self.email, password: self.password }
    }
}

/// Where logins are kept: encrypted in each user's database.
struct LoginStore {
    data_dir: String,
    cipher: Aes256Gcm,
    db: Arc<db::pool::DbPoolManager>,
}

impl LoginStore {
    fn encrypt(&self, plain: &[u8]) -> Vec<u8> {
        let mut nonce = [0u8; 12];
        rand::rng().fill_bytes(&mut nonce);
        let mut out = nonce.to_vec();
        out.extend(
            self.cipher
                .encrypt(Nonce::from_slice(&nonce), plain)
                .expect("AES-GCM encrypt"),
        );
        out
    }

    fn decrypt(&self, data: &[u8]) -> Option<Vec<u8>> {
        if data.len() < 12 {
            return None;
        }
        let (nonce, ct) = data.split_at(12);
        self.cipher.decrypt(Nonce::from_slice(nonce), ct).ok()
    }

    /// Every remembered login (moving old `background.bin` files into the
    /// databases first). Looks at each user's database once, at startup.
    async fn load_all(&self) -> Vec<(String, ImapCredentials, u64)> {
        let mut out = Vec::new();
        for user_hash in db::pool::users_with_db(&self.data_dir) {
            if let Err(e) = self.migrate_file(&user_hash).await {
                tracing::warn!(error = %e, "Background watch: could not move the login file into the database, kept");
            }
            let row = match db::pool::with_user_db(&self.db, &user_hash, db::push::get_background_login).await {
                Ok(Some(row)) => row,
                Ok(None) => continue,
                Err(e) => {
                    tracing::warn!(error = %e, "Background watch: could not read the stored login");
                    continue;
                }
            };
            let Some(stored) = self.decrypt(&row.0).and_then(|p| serde_json::from_slice::<Stored>(&p).ok()) else {
                tracing::warn!("Background watch: unreadable stored login, ignored");
                continue;
            };
            out.push((user_hash, stored.into_creds(), row.1));
        }
        out
    }

    /// Store the login of `data_dir/<user>/background.bin` and delete the file
    /// once the row is committed. A crash before the commit leaves the file
    /// for the next start; one after it stores the same login again.
    async fn migrate_file(&self, user_hash: &str) -> Result<(), String> {
        let path = std::path::Path::new(&self.data_dir).join(user_hash).join(LEGACY_FILE);
        let data = match std::fs::read(&path) {
            Ok(d) => d,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(format!("read {LEGACY_FILE}: {e}")),
        };
        let legacy = self
            .decrypt(&data)
            .and_then(|p| serde_json::from_slice::<LegacyStored>(&p).ok())
            .ok_or_else(|| format!("{LEGACY_FILE} cannot be decrypted"))?;
        let ciphertext = self.encrypt(&serde_json::to_vec(&legacy.login).map_err(|e| e.to_string())?);
        let last_seen = legacy.last_seen;
        db::pool::with_user_db(&self.db, user_hash, move |conn| {
            db::push::durable_transaction(conn, |c| db::push::set_background_login(c, &ciphertext, last_seen))
        })
        .await?;
        std::fs::remove_file(&path).map_err(|e| format!("delete {LEGACY_FILE}: {e}"))?;
        tracing::info!("Background watch: login file moved into the database");
        Ok(())
    }

    async fn save(&self, user_hash: &str, creds: &ImapCredentials, last_seen: u64) {
        let Ok(json) = serde_json::to_vec(&Stored::from_creds(creds)) else {
            return;
        };
        let ciphertext = self.encrypt(&json);
        let saved = db::pool::with_user_db(&self.db, user_hash, move |c| db::push::set_background_login(c, &ciphertext, last_seen)).await;
        if let Err(e) = saved {
            tracing::warn!(error = %e, "Background watch: could not save the login");
        }
    }

    async fn save_last_seen(&self, user_hash: &str, last_seen: u64) {
        let saved = db::pool::with_user_db(&self.db, user_hash, move |c| db::push::set_background_last_seen(c, last_seen)).await;
        if let Err(e) = saved {
            tracing::warn!(error = %e, "Background watch: could not save last_seen");
        }
    }

    async fn delete(&self, user_hash: &str) {
        if let Err(e) = db::pool::with_user_db(&self.db, user_hash, db::push::delete_background_login).await {
            tracing::warn!(error = %e, "Background watch: could not delete the stored login");
        }
    }
}

struct Watch {
    creds: ImapCredentials,
    last_seen: u64,
    /// When `last_seen` was last written to disk.
    saved_seen: u64,
    /// Set while the watch holds an IDLE subscription and rings the worker.
    keepalive: Option<JoinHandle<()>>,
    /// Last request of a badge client (Unix seconds, 0 for none).
    badge_seen: u64,
}

fn badge_recent(badge_seen: u64, now: u64) -> bool {
    badge_seen > 0 && now.saturating_sub(badge_seen) <= BADGE_HOLD_SECS
}

/// The background watch of one user, for Settings → Account → Status.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WatchStatus {
    /// Holding IDLE without a client (push, vacation responder, snoozes).
    pub watching: bool,
    pub last_seen: u64,
}

pub struct BackgroundWatch {
    store: LoginStore,
    timeout: Duration,
    idle_manager: Arc<IdleManager>,
    sync_worker_manager: Arc<SyncWorkerManager>,
    outbox_worker_manager: Arc<OutboxWorkerManager>,
    transport: Arc<MailTransport>,
    db_pool_manager: Arc<db::pool::DbPoolManager>,
    users: Mutex<HashMap<String, Watch>>,
    /// One check (hold/release) at a time: the minute tick and a connecting
    /// client could otherwise both take an IDLE subscription and leave a
    /// keepalive task running that nothing stops.
    check_lock: tokio::sync::Mutex<()>,
}

/// Load remembered users and start the minute loop.
pub async fn init(
    data_dir: &str,
    timeout: Duration,
    idle_manager: Arc<IdleManager>,
    sync_worker_manager: Arc<SyncWorkerManager>,
    outbox_worker_manager: Arc<OutboxWorkerManager>,
    transport: Arc<MailTransport>,
    db_pool_manager: Arc<db::pool::DbPoolManager>,
) -> Result<(), String> {
    let key = crate::link_proxy::load_or_create_key_file(data_dir, "background.key")?;
    let watch = Arc::new(BackgroundWatch {
        store: LoginStore {
            data_dir: data_dir.to_string(),
            cipher: Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&key)),
            db: Arc::clone(&db_pool_manager),
        },
        timeout,
        idle_manager,
        sync_worker_manager,
        outbox_worker_manager,
        transport,
        db_pool_manager,
        users: Mutex::new(HashMap::new()),
        check_lock: tokio::sync::Mutex::new(()),
    });
    watch.load_all().await;
    let _ = GLOBAL.set(Arc::clone(&watch));
    tokio::spawn(async move {
        // The first tick fires at once: scheduled mail that came due while
        // the server was down goes right after startup.
        let mut interval = tokio::time::interval(TICK);
        loop {
            interval.tick().await;
            watch.tick().await;
        }
    });
    Ok(())
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

use db::pool::valid_user_hash;

impl BackgroundWatch {
    async fn load_all(&self) {
        let logins = self.store.load_all().await;
        let mut users = self.users.lock().unwrap();
        for (user_hash, creds, last_seen) in logins {
            users.insert(user_hash, Watch { creds, last_seen, saved_seen: last_seen, keepalive: None, badge_seen: 0 });
        }
        tracing::info!(users = users.len(), "Background watch: logins loaded");
    }

    /// A Rav client connected for this user: keep (or refresh) their login so
    /// mail can be watched after the client goes away.
    pub async fn remember(self: &Arc<Self>, user_hash: &str, creds: ImapCredentials) {
        // A shut-down user (see `crate::users::shutdown`) is not watched again
        // by a client that was still connecting.
        if !valid_user_hash(user_hash) || self.db_pool_manager.gate().is_closed(user_hash) {
            return;
        }
        let seen = now();
        self.store.save(user_hash, &creds, seen).await;
        let restart = {
            let mut users = self.users.lock().unwrap();
            match users.get_mut(user_hash) {
                Some(w) => {
                    w.last_seen = seen;
                    w.saved_seen = seen;
                    let changed = w.creds.password != creds.password || w.creds.host != creds.host;
                    w.creds = creds;
                    changed && w.keepalive.is_some()
                }
                None => {
                    users.insert(
                        user_hash.to_string(),
                        Watch {
                            creds,
                            last_seen: seen,
                            saved_seen: seen,
                            keepalive: None,
                            badge_seen: 0,
                        },
                    );
                    false
                }
            }
        };
        if restart {
            self.release(user_hash).await;
        }
        self.check(user_hash).await;
    }

    /// A connected client is still there (called on its WebSocket pings), so the
    /// login is not dropped as unused while a tab stays open for days.
    pub async fn touch(&self, user_hash: &str) {
        let seen = now();
        let save = {
            let mut users = self.users.lock().unwrap();
            let Some(w) = users.get_mut(user_hash) else { return };
            w.last_seen = seen;
            let due = seen.saturating_sub(w.saved_seen) >= SAVE_SEEN_EVERY;
            if due {
                w.saved_seen = seen;
            }
            due
        };
        if save {
            self.store.save_last_seen(user_hash, seen).await;
        }
    }

    /// A badge client asked for the user's unread count: like a connected
    /// client, it keeps the login, and the mail is watched while it keeps
    /// asking (see `wanted`). Nothing happens for a user whose login is not
    /// kept (never had Rave open, or signed out of every session).
    pub async fn badge_client(self: &Arc<Self>, user_hash: &str) {
        let watching = {
            let mut users = self.users.lock().unwrap();
            let Some(w) = users.get_mut(user_hash) else { return };
            w.badge_seen = now();
            w.keepalive.is_some()
        };
        self.touch(user_hash).await;
        if !watching {
            self.check(user_hash).await;
        }
    }

    /// The mailbox password was changed in Rav: keep watching with the new one.
    pub async fn update_password(self: &Arc<Self>, user_hash: &str, password: &str) {
        let creds = {
            let mut users = self.users.lock().unwrap();
            let Some(w) = users.get_mut(user_hash) else { return };
            w.creds.password = password.to_string();
            w.creds.clone()
        };
        self.remember(user_hash, creds).await;
    }

    /// The server rejected this password. If it is the stored one, the login
    /// is useless (the password was changed elsewhere): forget it rather than
    /// keep retrying it. A client signing in again stores the new one.
    pub async fn login_rejected(&self, user_hash: &str, password: &str) {
        let stored = self
            .users
            .lock()
            .unwrap()
            .get(user_hash)
            .is_some_and(|w| w.creds.password == password);
        if stored {
            tracing::warn!("Background watch: stored login rejected by the server, forgotten");
            self.forget(user_hash).await;
            // AI agents worked with this login: they are refused until the
            // user signs in to Rave again (not merely told to, as after a
            // session timeout), since the password was changed elsewhere.
            crate::mcp::suspend_user(&self.db_pool_manager, user_hash).await;
        }
    }

    /// Whether the user's login is remembered and whether it is being
    /// watched now, with the last time a client was connected (Unix seconds).
    pub fn status(&self, user_hash: &str) -> Option<WatchStatus> {
        self.users.lock().unwrap().get(user_hash).map(|w| WatchStatus {
            watching: w.keepalive.is_some(),
            last_seen: w.last_seen,
        })
    }

    /// The stored login of a user (for fetching from other accounts).
    pub fn creds(&self, user_hash: &str) -> Option<ImapCredentials> {
        self.users.lock().unwrap().get(user_hash).map(|w| w.creds.clone())
    }

    /// Look at one user now, not at the next tick: a webhook for new mail
    /// was added or turned on, and mail arriving before the watch holds the
    /// login would be taken as already there.
    pub async fn recheck(self: &Arc<Self>, user_hash: &str) {
        if valid_user_hash(user_hash) {
            self.check(user_hash).await;
        }
    }

    /// Logged out: stop watching and delete the stored login.
    pub async fn forget(&self, user_hash: &str) {
        if !valid_user_hash(user_hash) {
            return;
        }
        self.release(user_hash).await;
        self.users.lock().unwrap().remove(user_hash);
        self.store.delete(user_hash).await;
    }

    async fn tick(self: &Arc<Self>) {
        let users: Vec<String> = self.users.lock().unwrap().keys().cloned().collect();
        for user_hash in users {
            self.check(&user_hash).await;
        }
    }

    /// Whether the user wants mail watched without a client (push, vacation
    /// responder, or snoozed mail or follow-up reminders to bring back).
    async fn wanted(&self, user_hash: &str) -> bool {
        let badge = self.users.lock().unwrap().get(user_hash).is_some_and(|w| badge_recent(w.badge_seen, now()));
        if badge {
            return true;
        }
        let push = crate::web_push::global().is_some_and(|p| p.has_subscriptions(user_hash));
        if push {
            return true;
        }
        // A webhook for new mail needs the mailbox watched.
        if let Some(hooks) = crate::webhooks::global()
            && hooks.wants_mail(user_hash).await
        {
            return true;
        }
        db::pool::with_user_db(&self.db_pool_manager, user_hash, |conn| {
            Ok(db::vacation::get_vacation(conn)
                .map(|v| v.enabled)
                .unwrap_or(false)
                || db::snooze::has_pending(conn)
                || db::follow_up::has_pending(conn))
        })
        .await
        .unwrap_or(false)
    }

    /// Whether the user has mail scheduled for later still waiting to go.
    async fn has_scheduled_mail(&self, user_hash: &str) -> bool {
        db::pool::with_user_db(&self.db_pool_manager, user_hash, db::outbox::has_scheduled)
            .await
            .unwrap_or(false)
    }

    /// Make sure an outbox worker with the stored login is running for the
    /// user and have it look at its queue (it sleeps until the next send
    /// time, so the ring only matters right after a restart or a reaped worker).
    fn kick_outbox(&self, user_hash: &str) {
        let Some(creds) = self.users.lock().unwrap().get(user_hash).map(|w| w.creds.clone()) else {
            return;
        };
        self.outbox_worker_manager
            .ensure_worker(crate::routes::send::SendCredentials::for_login(user_hash, &creds))
            .notify_one();
    }

    async fn check(self: &Arc<Self>, user_hash: &str) {
        let _one_at_a_time = self.check_lock.lock().await;
        let scheduled = self.has_scheduled_mail(user_hash).await;
        if scheduled {
            self.kick_outbox(user_hash);
        }
        let (expired, watching) = {
            let users = self.users.lock().unwrap();
            let Some(w) = users.get(user_hash) else {
                return;
            };
            (
                now().saturating_sub(w.last_seen) > self.timeout.as_secs(),
                w.keepalive.is_some(),
            )
        };
        // A webhook for new mail keeps the login, as connected accounts do.
        let hooked = match crate::webhooks::global() {
            Some(h) => h.wants_mail(user_hash).await,
            None => false,
        };
        if expired && !scheduled && !hooked && !crate::fetch::user_has_accounts(&self.db_pool_manager, user_hash).await {
            tracing::info!("Background watch: no client for the session timeout, login dropped");
            self.forget(user_hash).await;
            return;
        }
        let wanted = self.wanted(user_hash).await;
        if wanted && !watching {
            self.hold(user_hash).await;
        } else if !wanted && watching {
            self.release(user_hash).await;
        }
        self.ring_if_snooze_due(user_hash).await;
    }

    /// A snooze or follow-up reminder is due, or the daily emptying of the
    /// Trash and Junk folders (`crate::auto_empty`): let the sync worker run
    /// now (it does these after each cycle) rather than at its next keepalive.
    async fn ring_if_snooze_due(&self, user_hash: &str) {
        let due = db::pool::with_user_db(&self.db_pool_manager, user_hash, |conn| {
            let now = crate::snooze::now();
            Ok(db::snooze::has_due(conn, now) || db::follow_up::has_due(conn, now) || db::auto_empty::is_due(conn, now))
        })
        .await
        .unwrap_or(false);
        if !due {
            return;
        }
        let Some(creds) = self.users.lock().unwrap().get(user_hash).map(|w| w.creds.clone()) else {
            return;
        };
        self.sync_worker_manager.ensure_worker(user_hash.to_string(), creds).notify_one();
    }

    /// Take an IDLE subscription and ring the sync worker like an open client.
    async fn hold(&self, user_hash: &str) {
        let Some(creds) = self
            .users
            .lock()
            .unwrap()
            .get(user_hash)
            .map(|w| w.creds.clone())
        else {
            return;
        };
        self.idle_manager
            .start_idle(
                user_hash.to_string(),
                "INBOX".to_string(),
                creds.clone(),
                self.transport.clone(),
                self.sync_worker_manager.clone(),
            )
            .await;
        let sync = self.sync_worker_manager.clone();
        let user = user_hash.to_string();
        let handle = tokio::spawn(async move {
            let mut interval =
                tokio::time::interval(Duration::from_secs(super::sync::SYNC_INTERVAL_SECS));
            loop {
                interval.tick().await;
                // ensure_worker respawns the worker if it reaped itself.
                sync.ensure_worker(user.clone(), creds.clone()).notify_one();
            }
        });
        let mut users = self.users.lock().unwrap();
        match users.get_mut(user_hash) {
            Some(w) => w.keepalive = Some(handle),
            None => handle.abort(),
        }
        tracing::info!("Background watch: watching mail without a client");
    }

    async fn release(&self, user_hash: &str) {
        let handle = self
            .users
            .lock()
            .unwrap()
            .get_mut(user_hash)
            .and_then(|w| w.keepalive.take());
        if let Some(handle) = handle {
            handle.abort();
            self.idle_manager.stop_idle(user_hash, "INBOX").await;
            tracing::info!("Background watch: released");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn badge_clients_are_held_for_a_while() {
        assert!(!badge_recent(0, 1_000_000), "never asked");
        assert!(badge_recent(1_000_000, 1_000_000 + BADGE_HOLD_SECS));
        assert!(!badge_recent(1_000_000, 1_000_001 + BADGE_HOLD_SECS));
    }

    #[test]
    fn only_hex_user_hashes() {
        assert!(valid_user_hash("156b3451d54e8f66"));
        assert!(!valid_user_hash("../etc"));
        assert!(!valid_user_hash(""));
    }

    const USER: &str = "ab12";

    fn creds(password: &str) -> ImapCredentials {
        ImapCredentials { host: "imap.example".into(), port: 993, tls: true, email: "a@example".into(), password: password.into() }
    }

    fn setup() -> (tempfile::TempDir, LoginStore) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_str().unwrap().to_string();
        crate::auth::user_data::provision_user_data(&dir, USER).unwrap();
        let key = crate::link_proxy::load_or_create_key_file(&dir, "background.key").unwrap();
        let store = LoginStore {
            data_dir: dir.clone(),
            cipher: Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&key)),
            db: Arc::new(db::pool::DbPoolManager::new(dir, 2, Duration::from_secs(600), 50)),
        };
        (tmp, store)
    }

    /// A `background.bin` as the previous version wrote it.
    fn write_legacy(store: &LoginStore, user: &str, password: &str, last_seen: u64) -> std::path::PathBuf {
        let c = creds(password);
        let json = serde_json::json!({
            "host": c.host, "port": c.port, "tls": c.tls, "email": c.email, "password": c.password, "last_seen": last_seen,
        });
        let path = std::path::Path::new(&store.data_dir).join(user).join(LEGACY_FILE);
        std::fs::write(&path, store.encrypt(json.to_string().as_bytes())).unwrap();
        path
    }

    fn same(a: &ImapCredentials, b: &ImapCredentials) -> bool {
        (a.host.as_str(), a.port, a.tls, a.email.as_str(), a.password.as_str())
            == (b.host.as_str(), b.port, b.tls, b.email.as_str(), b.password.as_str())
    }

    async fn row(store: &LoginStore) -> Option<(Vec<u8>, u64)> {
        db::pool::with_user_db(&store.db, USER, db::push::get_background_login).await.unwrap()
    }

    #[tokio::test]
    async fn login_file_moves_into_the_database() {
        let (_tmp, store) = setup();
        let file = write_legacy(&store, USER, "secret", 1234);
        let loaded = store.load_all().await;
        assert!(!file.exists());
        assert_eq!(loaded.len(), 1);
        assert_eq!((loaded[0].0.as_str(), loaded[0].2), (USER, 1234));
        assert!(same(&loaded[0].1, &creds("secret")));
        // Still encrypted in the database.
        let (ciphertext, _) = row(&store).await.unwrap();
        assert!(!ciphertext.windows(6).any(|w| w == b"secret"));
        // The next start reads it from the database.
        assert_eq!(store.load_all().await.len(), 1);
    }

    /// The row was committed but the file not yet deleted: the next start
    /// stores the same login again and deletes the file.
    #[tokio::test]
    async fn half_done_migration_is_finished() {
        let (_tmp, store) = setup();
        let file = write_legacy(&store, USER, "secret", 99);
        store.save(USER, &creds("secret"), 99).await;
        let loaded = store.load_all().await;
        assert!(!file.exists());
        assert_eq!(loaded.len(), 1);
        assert!(same(&loaded[0].1, &creds("secret")));
        assert_eq!(loaded[0].2, 99);
    }

    #[tokio::test]
    async fn undecryptable_login_file_is_kept() {
        let (_tmp, store) = setup();
        let file = std::path::Path::new(&store.data_dir).join(USER).join(LEGACY_FILE);
        std::fs::write(&file, b"0123456789abcdefghij").unwrap();
        assert!(store.load_all().await.is_empty());
        assert!(file.exists());
    }

    #[tokio::test]
    async fn save_touch_and_forget() {
        let (_tmp, store) = setup();
        assert!(store.load_all().await.is_empty());
        store.save(USER, &creds("one"), 10).await;
        store.save(USER, &creds("two"), 20).await;
        store.save_last_seen(USER, 30).await;
        let loaded = store.load_all().await;
        assert!(same(&loaded[0].1, &creds("two")));
        assert_eq!(loaded[0].2, 30);
        store.delete(USER).await;
        assert!(store.load_all().await.is_empty());
        assert!(row(&store).await.is_none());
    }
}
