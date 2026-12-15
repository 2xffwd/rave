//! Matrix chat (spike, feature `matrix`; docs/design/matrix-chat.md): one
//! `matrix_sdk::Client` per Rave user who connects a Matrix account, running
//! as that user's Matrix device on this server.
//!
//! - The SDK's SQLite stores live in `DATA_DIR/<user>/matrix/`, encrypted with
//!   a 32-byte key derived (HKDF) from the server key `matrix_store.key` and
//!   the user, so no passphrase KDF runs on every open. As with the other
//!   server keys, whoever has the whole data directory has the key.
//! - The Matrix session (user id, device id, tokens) is sealed with
//!   [`SecretBox`] (purpose `matrix-session`, bound to the user) in
//!   `matrix/session.bin`, and sealed again whenever the SDK refreshes tokens.
//! - Sync is simplified sliding sync (MSC4186) through matrix-sdk-ui's
//!   `SyncService`; new messages go to the user's WebSocket as
//!   [`MailEvent::ChatMessage`], and those the user's own push rules say to
//!   notify about go to Web Push (`kind: "chat"`).
//! - At most `MATRIX_MAX_CLIENTS` clients run at once (default 20).
//! - `MATRIX_MODE=internal` ([`internal`]): Rave runs against its own
//!   non-federated homeserver, registers each user's account there itself
//!   (the password sealed in `matrix-account.bin` next to `matrix/`, so turning
//!   chat off and on again keeps the account and its bridged chats), joins
//!   the portal rooms its bridges invite the user to, and drives bridge logins
//!   ([`bridges`]). No recovery or cross-signing in this mode: the portals are
//!   unencrypted.
//! - External accounts ([`external`]): besides that main account a user may
//!   connect their own account on another homeserver (matrix.org, ...),
//!   [`Account::External`], with its own store in `matrix-ext/`, its own
//!   client, end-to-end encryption with recovery and verification
//!   ([`verify`]). Its rooms join the same chat list.
//! - Per user ([`MatrixManager::stop_user`], [`MatrixManager::resume`],
//!   [`MatrixManager::remove_user`]): a user shut down (disabled, password
//!   reset, directory moved) has their clients stopped and none started while
//!   their gate is closed, also at boot; signing in starts them again. A
//!   deleted user's bridge logins are logged out, the internal account
//!   deactivated and the devices logged out.
//! - Shared task boards are rooms of their own type ([`boards`]): looked
//!   after by a worker per client, and left out of the chat list, its
//!   badge, push and search.

pub mod board_activity;
pub mod board_comments;
pub mod board_digest;
pub mod boards;
pub mod bridges;
pub mod external;
pub mod gone;
pub mod history;
pub mod index;
pub mod internal;
pub mod media;
pub mod mute;
pub mod names;
pub mod pages;
pub mod rooms;
pub mod special;
pub mod supervise;
pub mod timing;
pub mod verify;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use hkdf::Hkdf;
use matrix_sdk::config::RequestConfig;
use matrix_sdk::encryption::{BackupDownloadStrategy, EncryptionSettings};
use matrix_sdk::ruma::api::client::account::register;
use matrix_sdk::ruma::api::client::uiaa::{AuthData, RegistrationToken};
use matrix_sdk::ruma::api::error::ErrorKind;
use matrix_sdk::ruma::events::room::member::{MembershipState, StrippedRoomMemberEvent};
use matrix_sdk::ruma::events::room::message::OriginalSyncRoomMessageEvent;
use matrix_sdk::ruma::events::reaction::OriginalSyncReactionEvent;
use matrix_sdk::ruma::events::room::redaction::OriginalSyncRoomRedactionEvent;
use matrix_sdk::ruma::events::receipt::{ReceiptType, SyncReceiptEvent};
use matrix_sdk::ruma::events::typing::SyncTypingEvent;
use matrix_sdk::event_handler::RawEvent;
use matrix_sdk::ruma::events::{AnySyncMessageLikeEvent, AnySyncTimelineEvent};
use matrix_sdk::ruma::{MilliSecondsSinceUnixEpoch, OwnedRoomId, RoomId};
use matrix_sdk::sync::Notification;
use matrix_sdk::{AuthSession, Client, Room, RoomState, SessionChange};
use matrix_sdk::authentication::matrix::MatrixSession;
use matrix_sdk::authentication::oauth::OAuthSession;
use matrix_sdk::encryption::verification::VerificationRequest;
use matrix_sdk::ruma::events::key::verification::request::ToDeviceKeyVerificationRequestEvent;
use matrix_sdk::SqliteStoreConfig;
use matrix_sdk::cross_process_lock::CrossProcessLockConfig;
use matrix_sdk_ui::sync_service::SyncService;
use matrix_sdk_ui::timeline::{RoomExt, Timeline};
use serde::Serialize;
use sha2_10::Sha256;
use tokio::sync::{Mutex, Notify};

use self::bridges::BridgeLogins;
use self::external::External;
use self::internal::InternalConfig;
use self::rooms::{RoomMeta, Throttle};
use crate::realtime::events::{EventBus, MailEvent};
use crate::secret_box::SecretBox;

const KEY_FILE: &str = "matrix_store.key";
const SESSION_FILE: &str = "session.bin";
/// Internal mode: the account Rave registered, outside `matrix/` (which a
/// disconnect removes).
const ACCOUNT_FILE: &str = "matrix-account.bin";
/// Why a main (internal) account does not start while the server's chat is off.
pub const CHAT_OFF: &str = "chat is off on this server";
/// How often invites are looked over for bridge portals to join, besides
/// when one arrives.
const INVITE_SWEEP: Duration = Duration::from_secs(10);
/// How often rooms still shown as invites are checked against the rooms the
/// homeserver says the user has joined.
const STALE_INVITE_SWEEP: Duration = Duration::from_secs(60);
/// The first such check after the client starts (an invite accepted in
/// another client while Rave was not running).
const STALE_INVITE_FIRST: Duration = Duration::from_secs(10);
/// While a board invite from someone the user shares a room with is new,
/// the check runs this often (a board accepted in another client shows
/// within seconds), for [`FAST_PHASE`] (see [`InvitePace`]).
const BOARD_INVITE_SWEEP: Duration = Duration::from_secs(5);
/// How long the check runs often after a new board invite.
const FAST_PHASE: Duration = Duration::from_secs(5 * 60);
/// A new fast phase starts at most this long after the last one started
/// (so a stream of invites does not keep the check fast).
const FAST_GAP: Duration = Duration::from_secs(10 * 60);
/// A room that could not be settled is tried again after this, doubling
/// with each failure, at most [`SETTLE_BACKOFF_MAX`].
const SETTLE_BACKOFF: Duration = Duration::from_secs(60);
const SETTLE_BACKOFF_MAX: Duration = Duration::from_secs(3600);
/// Joined rooms looked through for an inviter (whether the user knows them).
const MAX_INVITER_ROOMS: usize = 500;
/// Joining a portal is tried this often before it is left as an invite.
const MAX_JOIN_ATTEMPTS: u8 = 3;
/// Starting a stored client at boot is retried this often.
const START_RETRIES: u32 = 12;
/// Longest wait between retries (start at boot, sync after an error).
const MAX_BACKOFF: Duration = Duration::from_secs(300);
const DEFAULT_MAX_CLIENTS: usize = 20;
/// Rebuilds of a client this long apart start the backoff over.
const REBUILD_QUIET: Duration = Duration::from_secs(3600);

/// Wait before the `n`th rebuild in a row: 10 s, doubling, at most
/// [`MAX_BACKOFF`].
fn rebuild_delay(n: u32) -> Duration {
    (Duration::from_secs(10) * 2u32.saturating_pow(n.saturating_sub(1).min(10))).min(MAX_BACKOFF)
}
/// Connections per SDK store: the default is four per physical core, far
/// more than one user's sync needs.
const STORE_POOL: usize = 4;
/// At most one `ChatRoomUpdate` per room this often.
const ROOM_UPDATE_GAP: Duration = Duration::from_secs(1);
/// A room the web app says it shows counts as open this long after it last
/// said so (it repeats while the room is in front).
const VIEWING_TTL: Duration = Duration::from_secs(90);
/// How often the user's own bridge ghosts are looked up again, besides after
/// a bridge login.
const OWN_GHOSTS_REFRESH: Duration = Duration::from_secs(600);

static GLOBAL: OnceLock<Arc<MatrixManager>> = OnceLock::new();

/// Which of a user's Matrix accounts: the main one (internal mode's, on
/// Rave's own homeserver) or their own account on another homeserver.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Account {
    #[default]
    Main,
    External,
}

impl Account {
    pub fn as_str(self) -> &'static str {
        match self {
            Account::Main => "main",
            Account::External => "external",
        }
    }

    /// The store directory in the user's data directory.
    fn dir_name(self) -> &'static str {
        match self {
            Account::Main => "matrix",
            Account::External => "matrix-ext",
        }
    }
}

pub fn global() -> Option<&'static Arc<MatrixManager>> {
    GLOBAL.get()
}

/// Set up the manager and start the clients of users who connected before.
pub async fn init(data_dir: &str, event_bus: Arc<EventBus>, db: Arc<crate::db::pool::DbPoolManager>, demo: bool) -> Result<(), String> {
    let file_key = crate::link_proxy::load_or_create_key_file(data_dir, KEY_FILE)?;
    let max_clients = std::env::var("MATRIX_MAX_CLIENTS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(DEFAULT_MAX_CLIENTS);
    let (internal, updates) = match InternalConfig::from_env()? {
        Some((cfg, updates)) => (Some(cfg), Some(updates)),
        None => (None, None),
    };
    // Bridge login steps to the user's WebSocket.
    if let Some(mut updates) = updates {
        let bus = event_bus.clone();
        tokio::spawn(async move {
            while let Some(u) = updates.recv().await {
                // A new network login: its ghost is the user from now on.
                if u.step["type"] == "complete"
                    && let Some(c) = match global() {
                        Some(m) => m.get(&u.user).await,
                        None => None,
                    }
                {
                    c.refresh_own.notify_one();
                }
                bus.publish(&u.user, MailEvent::ChatBridgeLogin { bridge: u.bridge, login_id: u.login_id, step: u.step }).await;
            }
        });
    }
    let manager = Arc::new(MatrixManager {
        data_dir: PathBuf::from(data_dir),
        session_box: SecretBox::derive(&file_key, "matrix-session", false),
        file_key,
        max_clients,
        clients: Mutex::new(HashMap::new()),
        external: Mutex::new(HashMap::new()),
        event_bus,
        internal,
        db,
        rebuilds: std::sync::Mutex::new(HashMap::new()),
        ext: External::from_env()?,
        demo,
    });
    GLOBAL.set(manager.clone()).map_err(|_| "Matrix already set up".to_string())?;
    // Users with a stored session opted in: start them in the background.
    tokio::spawn(async move {
        let users = manager.users_to_start();
        // Chat turned off on the server (MATRIX_MODE no longer internal):
        // the users' internal accounts are kept, not started. Said once.
        let kept = manager.stored_users().iter().filter(|(_, a)| *a == Account::Main).count();
        if manager.internal.is_none() && kept > 0 {
            tracing::warn!(users = kept, "Matrix: this server's chat is off (MATRIX_MODE is not internal); the users' chat accounts are kept and not started until it is on again");
        }
        tracing::info!(users = users.len(), max_clients, "Matrix: starting connected users");
        for (user, account) in users {
            if let Err(e) = manager.start_account(&user, account).await {
                tracing::warn!(user = %short(&user), error = %e, "Matrix: could not start client; retrying");
                // The homeserver may still be starting (internal mode): retry
                // with backoff rather than give up.
                let manager = manager.clone();
                tokio::spawn(async move {
                    let mut delay = Duration::from_secs(5);
                    for _ in 0..START_RETRIES {
                        tokio::time::sleep(delay).await;
                        if manager.db.gate().is_closed(&user) {
                            return;
                        }
                        match manager.start_account(&user, account).await {
                            Ok(()) => return,
                            Err(e) => tracing::warn!(user = %short(&user), error = %e, "Matrix: could not start client"),
                        }
                        delay = (delay * 2).min(MAX_BACKOFF);
                    }
                });
            }
        }
    });
    Ok(())
}

pub struct MatrixManager {
    data_dir: PathBuf,
    file_key: Vec<u8>,
    session_box: SecretBox,
    max_clients: usize,
    clients: Mutex<HashMap<String, Arc<UserClient>>>,
    /// External accounts (`Account::External`), by user.
    external: Mutex<HashMap<String, Arc<UserClient>>>,
    event_bus: Arc<EventBus>,
    internal: Option<InternalConfig>,
    /// The users' databases (contact names for numbers).
    db: Arc<crate::db::pool::DbPoolManager>,
    /// Clients built again because their sync kept failing: how often in a
    /// row, and when last (for the backoff).
    rebuilds: std::sync::Mutex<HashMap<String, (u32, Instant)>>,
    pub ext: External,
    /// DEMO_MODE: the demo homeserver's seeded rooms stand in for bridges
    /// (no bridge is configured), so their markers count.
    demo: bool,
}

/// One user's running Matrix device.
pub struct UserClient {
    pub client: Client,
    sync: Arc<SyncService>,
    timelines: Mutex<HashMap<OwnedRoomId, Arc<Timeline>>>,
    /// The newest page of the rooms the user opened (#101).
    pub pages: Arc<pages::Pages>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
    started: Instant,
    /// Bridge state, own senders and summaries of the rooms.
    pub meta: Arc<RoomMeta>,
    /// Look the user's own bridge ghosts up again now.
    refresh_own: Arc<Notify>,
    /// The rooms open in front in one of the user's Rave windows.
    pub viewing: Arc<Viewing>,
    pub account: Account,
    /// Interactive verification of this device (external accounts).
    pub verify: Arc<verify::Verifier>,
    /// The homeserver rejected the token for good: reconnect.
    pub token_rejected: Arc<std::sync::atomic::AtomicBool>,
}

/// The rooms a Rave window shows in front: no push for their messages.
#[derive(Default)]
pub struct Viewing(std::sync::Mutex<HashMap<OwnedRoomId, Instant>>);

impl Viewing {
    /// A window shows the room in front (`open`), or no longer does.
    pub fn set(&self, room: &RoomId, open: bool, now: Instant) {
        let mut v = self.0.lock().unwrap();
        v.retain(|_, until| *until > now);
        if open {
            v.insert(room.to_owned(), now + VIEWING_TTL);
        } else {
            v.remove(room);
        }
    }

    pub fn is_open(&self, room: &RoomId, now: Instant) -> bool {
        self.0.lock().unwrap().get(room).is_some_and(|until| *until > now)
    }
}

/// What the spike measures about a client's first sync.
#[derive(Default, Clone, Serialize)]
pub struct SyncStats {
    pub started_ms: u64,
    /// From start until the sync service first ran.
    pub first_running_ms: Option<u64>,
    /// From start until the room list had every room.
    pub all_rooms_ms: Option<u64>,
    pub rooms: usize,
    pub messages_seen: u64,
    pub notifications: u64,
}

fn short(user: &str) -> &str {
    &user[..user.len().min(8)]
}

pub(crate) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl MatrixManager {
    /// The name the user's chat secrets are bound to: the directory's name,
    /// or the one it had before it was moved (`users::shutdown::CHAT_OWNER_FILE`).
    fn key_name(&self, user: &str) -> String {
        std::fs::read_to_string(self.data_dir.join(user).join(crate::users::shutdown::CHAT_OWNER_FILE))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| crate::db::pool::valid_user_hash(s))
            .unwrap_or_else(|| user.to_string())
    }

    fn matrix_dir(&self, user: &str) -> PathBuf {
        self.account_dir(user, Account::Main)
    }

    fn account_dir(&self, user: &str, account: Account) -> PathBuf {
        self.data_dir.join(user).join(account.dir_name())
    }

    /// The store key of one user's account: HKDF of the server key, bound to
    /// the user (and the account).
    fn store_key(&self, user: &str, account: Account) -> [u8; 32] {
        let mut key = [0u8; 32];
        let user = self.key_name(user);
        let info = match account {
            Account::Main => user,
            Account::External => format!("{user}|external"),
        };
        Hkdf::<Sha256>::new(Some(b"rave matrix store v1"), &self.file_key)
            .expand(info.as_bytes(), &mut key)
            .expect("32 bytes is a valid HKDF length");
        key
    }

    fn aad(user: &str, account: Account) -> String {
        match account {
            Account::Main => format!("matrix-session|{user}"),
            Account::External => format!("matrix-session|{user}|external"),
        }
    }

    fn save_session(&self, user: &str, account: Account, session: &AuthSession, homeserver: &str) -> Result<(), String> {
        let (matrix, oauth) = match session {
            AuthSession::Matrix(s) => (Some(s.clone()), None),
            AuthSession::OAuth(s) => (None, Some((**s).clone())),
            #[allow(unreachable_patterns)]
            _ => return Err("unknown kind of session".into()),
        };
        let plain = serde_json::to_vec(&StoredSession { session: matrix, oauth, homeserver: homeserver.to_string() })
            .map_err(|e| e.to_string())?;
        self.write_sealed(&self.account_dir(user, account).join(SESSION_FILE), &Self::aad(&self.key_name(user), account), &plain)
    }

    fn write_sealed(&self, path: &Path, aad: &str, plain: &[u8]) -> Result<(), String> {
        let sealed = self.session_box.seal(aad, plain);
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, sealed).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, path).map_err(|e| e.to_string())
    }

    fn account_aad(user: &str) -> String {
        format!("matrix-account|{user}")
    }

    fn account_path(&self, user: &str) -> PathBuf {
        self.data_dir.join(user).join(ACCOUNT_FILE)
    }

    fn load_account(&self, user: &str) -> Option<InternalAccount> {
        let sealed = std::fs::read(self.account_path(user)).ok()?;
        let (plain, _) = self.session_box.open(&Self::account_aad(&self.key_name(user)), &sealed)?;
        serde_json::from_slice(&plain).ok()
    }

    /// The users' realtime events.
    pub fn bus(&self) -> &Arc<EventBus> {
        &self.event_bus
    }

    /// Internal mode, if this server runs it.
    pub fn internal(&self) -> Option<&InternalConfig> {
        self.internal.as_ref()
    }

    /// The bridges of internal mode, if any.
    pub fn bridges(&self) -> Option<&Arc<BridgeLogins>> {
        self.internal.as_ref().map(|i| &i.bridges)
    }

    fn load_session(&self, user: &str, account: Account) -> Result<Option<StoredSession>, String> {
        let path = self.account_dir(user, account).join(SESSION_FILE);
        let Ok(sealed) = std::fs::read(&path) else { return Ok(None) };
        let (plain, _) = self.session_box.open(&Self::aad(&self.key_name(user), account), &sealed).ok_or("session does not open")?;
        serde_json::from_slice(&plain).map(Some).map_err(|e| e.to_string())
    }

    /// Users' accounts with a stored Matrix session.
    fn stored_users(&self) -> Vec<(String, Account)> {
        let Ok(dir) = std::fs::read_dir(&self.data_dir) else { return Vec::new() };
        let mut out = Vec::new();
        for e in dir.filter_map(|e| e.ok()) {
            let Ok(name) = e.file_name().into_string() else { continue };
            for account in [Account::Main, Account::External] {
                if e.path().join(account.dir_name()).join(SESSION_FILE).is_file() {
                    out.push((name.clone(), account));
                }
            }
        }
        out
    }

    /// The accounts to start at boot: those with a stored session, except
    /// users shut down (disabled users' gates are closed at start).
    fn users_to_start(&self) -> Vec<(String, Account)> {
        self.stored_users()
            .into_iter()
            .filter(|(user, account)| self.may_run(*account) && !self.db.gate().is_closed(user))
            .collect()
    }

    /// Whether an account of this kind may run: the main account is the
    /// internal homeserver's, so not while this server's chat is off.
    fn may_run(&self, account: Account) -> bool {
        account != Account::Main || self.internal.is_some()
    }

    /// This server's chat is off (no `MATRIX_MODE=internal`) and the user
    /// had it on: their account and chats are kept for when it is on again.
    pub fn internal_off_for(&self, user: &str) -> bool {
        self.internal.is_none() && (self.account_path(user).is_file() || self.matrix_dir(user).join(SESSION_FILE).is_file())
    }

    async fn builder(&self, user: &str, account: Account, homeserver: &str) -> Result<Client, String> {
        let dir = self.account_dir(user, account);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let key = self.store_key(user, account);
        let store = SqliteStoreConfig::new(&dir).key(Some(&key)).pool_max_size(STORE_POOL);
        let mut b = Client::builder()
            .homeserver_url(homeserver)
            .sqlite_store_with_config_and_cache_path(store, None::<&Path>)
            // One process owns each store. The default (multi-process) renews
            // a lease in SQLite every 50 ms while a lock is held: constant
            // writes and I/O wait for nothing.
            .cross_process_store_config(CrossProcessLockConfig::SingleProcess)
            .handle_refresh_tokens()
            .request_config(RequestConfig::new().timeout(Duration::from_secs(60)));
        // An external homeserver is named by the user: through the guard.
        if account == Account::External {
            b = b.http_client(self.ext.net.http()?);
        }
        b.with_encryption_settings(EncryptionSettings {
                auto_enable_cross_signing: false,
                // Recovery or verification brings the backup key: then fetch
                // all room keys once.
                backup_download_strategy: BackupDownloadStrategy::OneShot,
                // Internal mode has no recovery, so no key backup either. An
                // external account turns backups on only when recovery or
                // verification brings the key (never a new backup of its own).
                auto_enable_backups: account == Account::Main && self.internal.is_none(),
            })
            .build()
            .await
            .map_err(|e| format!("client: {e}"))
    }

    fn map(&self, account: Account) -> &Mutex<HashMap<String, Arc<UserClient>>> {
        match account {
            Account::Main => &self.clients,
            Account::External => &self.external,
        }
    }

    /// The user's main account's client.
    pub async fn get(&self, user: &str) -> Option<Arc<UserClient>> {
        self.clients.lock().await.get(user).cloned()
    }

    pub async fn get_account(&self, user: &str, account: Account) -> Option<Arc<UserClient>> {
        self.map(account).lock().await.get(user).cloned()
    }

    /// Every running client of the user (main first).
    pub async fn all(&self, user: &str) -> Vec<Arc<UserClient>> {
        let mut out = Vec::new();
        for account in [Account::Main, Account::External] {
            if let Some(c) = self.get_account(user, account).await {
                out.push(c);
            }
        }
        out
    }

    /// Unread chat messages for the app badge, as the Chat icon counts them
    /// (`crate::unread_badge::chat_room_badge`): rooms of all the user's
    /// accounts, by their notification level, not low priority, not on a
    /// network or login whose notifications are off; and the ids of the
    /// rooms that count.
    pub async fn badge_rooms(&self, user: &str, muted_networks: &[String], muted_logins: &[String]) -> (u64, Vec<String>) {
        let mut n = 0;
        let mut ids = Vec::new();
        for c in self.all(user).await {
            let histories = match history::rooms(user, &c.client, None).await {
                Ok(histories) => histories,
                Err(error) => {
                    tracing::warn!(%error, "Chat: could not read visibility for unread badge");
                    continue;
                }
            };
            for room in c.client.joined_rooms().into_iter().filter(|r| !boards::is_board(r)) {
                let (unread, notifications) = (room.num_unread_messages(), room.num_unread_notifications());
                if crate::unread_badge::chat_room_unread(unread, notifications) == 0 || room.is_low_priority() {
                    continue;
                }
                // A bridge's notices ("State update …") are not chat.
                if c.meta.bridge_room(&room).await.is_some() {
                    continue;
                }
                if histories.get(room.room_id().as_str()).is_some_and(|h| h.latest.is_none()) {
                    continue;
                }
                let (level, _) = c.meta.mute.level(&room).await;
                let network = c.meta.network(&room).await;
                let logins = c.meta.logins(&room).await;
                let r = crate::unread_badge::ChatBadgeRoom {
                    notify: level.as_str(),
                    low_priority: false,
                    network: network.as_deref(),
                    logins: &logins,
                    unread,
                    notifications,
                };
                let counted = crate::unread_badge::chat_room_badge(&r, muted_networks, muted_logins);
                if counted > 0 {
                    n += counted;
                    ids.push(room.room_id().to_string());
                }
            }
        }
        (n, ids)
    }

    pub async fn running(&self) -> usize {
        self.clients.lock().await.len() + self.external.lock().await.len()
    }

    /// Internal mode: turn chat on. Signs in to the account Rave registered
    /// for this user before, or registers one (`@<localpart>:<server>`, local
    /// part from the Rave login, random password kept sealed). Returns the
    /// Matrix user id.
    pub async fn connect_internal(&self, user: &str, login: &str) -> Result<String, String> {
        let cfg = self.internal.as_ref().ok_or("This server has no chat server of its own")?;
        if self.get(user).await.is_some() {
            return Err("Chat is already on".into());
        }
        if self.running().await >= self.max_clients {
            return Err("This server has as many Matrix connections as it allows".into());
        }
        let dir = self.matrix_dir(user);
        if dir.exists() {
            std::fs::remove_dir_all(&dir).map_err(|e| e.to_string())?;
        }
        let mut client = self.builder(user, Account::Main, &cfg.homeserver).await?;
        let mut signed_in = false;
        if let Some(account) = self.load_account(user) {
            match client
                .matrix_auth()
                .login_username(&account.user_id, &account.password)
                .initial_device_display_name("Rave")
                .send()
                .await
            {
                Ok(_) => signed_in = true,
                // The homeserver lost the account (reset): register again.
                Err(e) if e.client_api_error_kind() == Some(&ErrorKind::Forbidden) => {
                    tracing::warn!(user = %short(user), "Matrix: the stored internal account was refused; registering a new one");
                    drop(client);
                    std::fs::remove_dir_all(&dir).map_err(|e| e.to_string())?;
                    client = self.builder(user, Account::Main, &cfg.homeserver).await?;
                }
                Err(e) => return Err(format!("login: {e}")),
            }
        }
        if !signed_in {
            let password = random_password();
            let localpart = register_internal(&client, cfg, &cfg.localparts(login, user), &password).await?;
            let user_id = format!("@{localpart}:{}", cfg.server_name);
            let plain = serde_json::to_vec(&InternalAccount { user_id: user_id.clone(), password }).map_err(|e| e.to_string())?;
            self.write_sealed(&self.account_path(user), &Self::account_aad(&self.key_name(user)), &plain)?;
            tracing::info!(user = %short(user), "Matrix: registered an internal account");
        }
        let session = client.matrix_auth().session().ok_or("no session after sign-in")?;
        self.save_session(user, Account::Main, &AuthSession::Matrix(session.clone()), &cfg.homeserver)?;
        let user_id = session.meta.user_id.to_string();
        drop(client);
        self.start(user).await?;
        Ok(user_id)
    }

    /// Start a user's main client from the stored session.
    pub async fn start(&self, user: &str) -> Result<(), String> {
        self.start_account(user, Account::Main).await
    }

    /// Start one of a user's clients from the stored session.
    pub async fn start_account(&self, user: &str, account: Account) -> Result<(), String> {
        // Shut down (disabled, being deleted or moved): not until they sign in.
        if self.db.gate().is_closed(user) {
            return Err("this user is shut down".into());
        }
        if !self.may_run(account) {
            return Err(CHAT_OFF.into());
        }
        let others = match account {
            Account::Main => self.external.lock().await.len(),
            Account::External => self.clients.lock().await.len(),
        };
        let mut clients = self.map(account).lock().await;
        if clients.contains_key(user) {
            return Ok(());
        }
        if clients.len() + others >= self.max_clients {
            return Err("Matrix client limit reached".into());
        }
        let stored = self.load_session(user, account)?.ok_or("not connected")?;
        let started = Instant::now();
        let homeserver = stored.homeserver.clone();
        let client = self.restored(user, account, stored).await?;
        let restore_ms = started.elapsed().as_millis() as u64;
        let token_rejected = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stats = Arc::new(std::sync::Mutex::new(SyncStats { started_ms: now_ms(), ..Default::default() }));
        let pages = Arc::new(pages::Pages::new(client.clone(), SecretBox::derive(&self.file_key, "matrix-page", false), &self.key_name(user), account.as_str()));
        let mut tasks = Vec::new();

        // Tokens refreshed: seal them again.
        {
            let mut changes = client.subscribe_to_session_changes();
            let (client, user, homeserver) = (client.clone(), user.to_string(), homeserver);
            let rejected = token_rejected.clone();
            let me = global().cloned();
            tasks.push(tokio::spawn(async move {
                while let Ok(change) = changes.recv().await {
                    match change {
                        SessionChange::TokensRefreshed => {
                            if let (Some(me), Some(session)) = (&me, client.session())
                                && let Err(e) = me.save_session(&user, account, &session, &homeserver)
                            {
                                tracing::warn!(user = %short(&user), error = %e, "Matrix: could not store refreshed tokens");
                            }
                        }
                        SessionChange::UnknownToken(data) => {
                            let soft_logout = data.soft_logout;
                            rejected.store(true, std::sync::atomic::Ordering::Relaxed);
                            tracing::warn!(user = %short(&user), soft_logout, account = account.as_str(), "Matrix: the homeserver rejected the token");
                        }
                    }
                }
            }));
        }

        // The media cache: the user's retention, cleaned daily.
        tasks.push(media::spawn_maintenance(client.clone(), user.to_string()));

        let main = account == Account::Main;
        // An account made before a bridge whose namespace its name falls in
        // was added: the bridge can act as it, and its invites and messages
        // look like the bridge's. Only the administrator can sort that out.
        if main
            && let (Some(own), Some(b)) = (client.user_id(), self.bridges())
            && let Some(cfg) = b.bridge_of(own.as_str())
        {
            tracing::warn!(user = %short(user), bridge = %cfg.id, "Matrix: this user's chat account is in a bridge's namespace; rename or remove the account");
        }
        let bots = if main { self.bridges().map(|b| b.configs().map(|c| c.bot_mxid.clone()).collect()).unwrap_or_default() } else { Vec::new() };
        // The user's contacts name people: phone numbers of the bridges'
        // ghosts (main account), and anyone linked to a contact (both).
        let names = Some(Arc::new(names::ContactNames::new(user, self.db.clone(), main)));
        let mut meta = RoomMeta::new(client.clone(), main && self.internal.is_some(), bots, names);
        if main && let Some(b) = self.bridges() {
            meta = meta.bridges(b.clone());
            if self.demo {
                meta = meta.trust_internal();
            }
        }
        if !main {
            meta = meta.external(client.user_id().map(|u| u.server_name().to_string()).unwrap_or_default());
        }
        let meta = Arc::new(meta);
        let refresh_own = Arc::new(Notify::new());
        // Rooms the user was removed from without sync telling (the
        // internal server's sliding sync; other servers say so). Woken by
        // the room count dropping, once the sync service runs.
        let gone_wake = (main && self.internal.is_some()).then(|| Arc::new(Notify::new()));
        if let Some(wake) = &gone_wake {
            tasks.push(gone::spawn(gone::Gone {
                client: client.clone(),
                bus: self.event_bus.clone(),
                pages: pages.clone(),
                user: user.to_string(),
                wake: wake.clone(),
            }));
        }
        // Snoozed rooms: back to their level when the time is up.
        tasks.push(mute::spawn_task(meta.clone(), client.clone(), self.event_bus.clone(), self.db.clone(), user.to_string(), account));

        // Another of the user's devices asks to verify this one.
        let verifier = Arc::new(verify::Verifier::default());
        if !main {
            let verifier = verifier.clone();
            client.add_event_handler(move |ev: ToDeviceKeyVerificationRequestEvent, client: Client| {
                let verifier = verifier.clone();
                async move {
                    let request: Option<VerificationRequest> =
                        client.encryption().get_verification_request(&ev.sender, &ev.content.transaction_id).await;
                    if let Some(request) = request {
                        verifier.incoming(request);
                    }
                }
            });
        }

        // Every new message to the user's WebSocket.
        let connected_at = MilliSecondsSinceUnixEpoch::now();
        let (history_delivery, history_task) = history::Deliveries::spawn(user.to_string(), meta.account(), index::history_db);
        tasks.push(history_task);
        {
            let history_delivery = history_delivery.clone();
            let (bus, user, stats, meta) = (self.event_bus.clone(), user.to_string(), stats.clone(), meta.clone());
            client.add_event_handler(move |ev: OriginalSyncRoomMessageEvent, room: Room, raw: RawEvent| {
                let (bus, user, stats, meta) = (bus.clone(), user.clone(), stats.clone(), meta.clone());
                let queue = history_delivery.clone();
                async move { queue.dispatch(user, room, |user, room| async move {
                    stats.lock().unwrap().messages_seen += 1;
                    if boards::is_board(&room)
                        || !history::live(&user, &room, ev.event_id.as_str(), ev.origin_server_ts.0.into(), connected_at.0.into()).await
                    {
                        return;
                    }
                    let latency = now_ms().saturating_sub(u64::from(ev.origin_server_ts.0));
                    tracing::info!(user = %short(&user), latency_ms = latency, event = %ev.event_id, "Matrix: chat_ws_event");
                    let mut content = serde_json::to_value(&ev.content).unwrap_or_default();
                    // Bridge markers (a bot's own name) are not in the SDK's content.
                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(raw.get()) {
                        special::add_raw_fields(&mut content, &v["content"]);
                    }
                    meta.vet_content(ev.sender.as_str(), &mut content);
                    let (_, msgtype, formatted) = rooms::content_fields(&content);
                    let shown = rooms::message_shown(&content);
                    let profile_name = shown.as_ref().and_then(|s| s.profile.as_ref()).and_then(|p| p.name.clone());
                    let kind = match &shown {
                        _ if content["m.relates_to"]["rel_type"] == "m.replace" => "edit",
                        Some(s) => s.kind,
                        None => "other",
                    };
                    if kind == "edit" {
                        let Some(target) = content["m.relates_to"]["event_id"].as_str() else { return };
                        if !history::known(&user, &room, target).await.unwrap_or(false) {
                            return;
                        }
                    }
                    let sender = ev.sender.to_string();
                    if kind != "edit" && meta.bridge_room(&room).await.is_none() && let Ok(db) = index::history_db() {
                        db.stats().chat_message(&user, meta.network(&room).await.as_deref(), meta.is_own(&sender), &content);
                    }
                    bus.publish(
                        &user,
                        MailEvent::ChatMessage {
                            room: room.room_id().to_string(),
                            room_name: meta.room_name(&room).await,
                            sender_name: meta.message_sender_name(&room, &sender, profile_name).await,
                            own: meta.is_own(&sender),
                            network: meta.network(&room).await,
                            body: rooms::cap(ev.content.body(), rooms::MAX_BODY),
                            formatted,
                            msgtype: msgtype.unwrap_or_default(),
                            kind: kind.to_string(),
                            filename: shown.and_then(|s| s.filename),
                            sender,
                            event_id: ev.event_id.to_string(),
                            ts: u64::from(ev.origin_server_ts.0),
                            bridge_room: meta.bridge_room(&room).await,
                        },
                    )
                    .await;
                }).await }
            });
        }

        // Reactions and deletions change messages already shown: open
        // rooms load again (nothing to notify). A custom emoji reaction's
        // shortcode is kept for its tooltip.
        {
            let (bus, user, meta) = (self.event_bus.clone(), user.to_string(), meta.clone());
            client.add_event_handler(move |ev: OriginalSyncReactionEvent, room: Room, raw: RawEvent| {
                let (bus, user, meta) = (bus.clone(), user.clone(), meta.clone());
                async move {
                    let key = &ev.content.relates_to.key;
                    if key.starts_with("mxc://")
                        && let Ok(v) = serde_json::from_str::<serde_json::Value>(raw.get())
                        && let Some(code) = v["content"]["com.beeper.reaction.shortcode"].as_str()
                    {
                        meta.set_shortcode(key, code);
                    }
                    if ev.origin_server_ts < connected_at {
                        return;
                    }
                    if meta.is_own(ev.sender.as_str()) && !boards::is_board(&room) && let Ok(db) = index::history_db() {
                        db.stats().bump(&user, crate::internal_stats::Key::ChatReactions);
                    }
                    bus.publish(&user, MailEvent::ChatTimelineChange { room: room.room_id().to_string(), kind: "reaction".into() }).await;
                }
            });
        }
        {
            let (bus, user) = (self.event_bus.clone(), user.to_string());
            client.add_event_handler(move |ev: OriginalSyncRoomRedactionEvent, room: Room| {
                let (bus, user) = (bus.clone(), user.clone());
                async move {
                    if ev.origin_server_ts < connected_at {
                        return;
                    }
                    bus.publish(&user, MailEvent::ChatTimelineChange { room: room.room_id().to_string(), kind: "redaction".into() }).await;
                }
            });
        }
        // The room's kept page (#101) follows deletions and edits as they
        // come, also those synced from before this start.
        {
            let (pages, meta) = (pages.clone(), meta.clone());
            client.add_event_handler(move |ev: matrix_sdk::ruma::serde::Raw<AnySyncTimelineEvent>, room: Room| {
                let (pages, meta) = (pages.clone(), meta.clone());
                async move {
                    let Ok(v) = ev.deserialize_as::<serde_json::Value>() else { return };
                    if let Some(change) = pages::change(&v, |sender, content| meta.vet_content(sender, content)) {
                        pages.follow(&room, change).await;
                    }
                }
            });
        }

        // The timeline response derives statuses from the synced room cache.
        {
            let (bus, user, meta) = (self.event_bus.clone(), user.to_string(), meta.clone());
            client.add_event_handler(move |ev: SyncReceiptEvent, room: Room| {
                let (bus, user, meta) = (bus.clone(), user.clone(), meta.clone());
                async move {
                    let changed = ev.content.values().filter_map(|r| r.get(&ReceiptType::Read))
                        .any(|users| users.keys().any(|id| !meta.is_own(id.as_str())));
                    if changed {
                        bus.publish(&user, MailEvent::ChatTimelineChange { room: room.room_id().to_string(), kind: "receipt".into() }).await;
                    }
                }
            });
        }
        {
            let (bus, user) = (self.event_bus.clone(), user.to_string());
            client.add_event_handler(move |ev: matrix_sdk::ruma::serde::Raw<AnySyncTimelineEvent>, room: Room| {
                let (bus, user) = (bus.clone(), user.clone());
                async move {
                    if ev.get_field::<String>("type").ok().flatten().as_deref() == Some("com.beeper.message_send_status") {
                        bus.publish(&user, MailEvent::ChatTimelineChange { room: room.room_id().to_string(), kind: "delivery".into() }).await;
                    }
                }
            });
        }

        // Who is typing, to the user's WebSocket (an empty list when nobody
        // is): not the user, nor their own network accounts.
        {
            let (bus, user, meta) = (self.event_bus.clone(), user.to_string(), meta.clone());
            client.add_event_handler(move |ev: SyncTypingEvent, room: Room| {
                let (bus, user, meta) = (bus.clone(), user.clone(), meta.clone());
                async move {
                    let ids = crate::routes::chat_typing::typing_users(ev.content.user_ids.iter().map(|u| u.as_str()), |id| meta.is_own(id));
                    let mut users = Vec::with_capacity(ids.len());
                    for id in ids {
                        users.push(crate::realtime::events::ChatTypingUser { user_id: id.to_string(), name: meta.sender_name(&room, id).await });
                    }
                    bus.publish(&user, MailEvent::ChatTyping { room: room.room_id().to_string(), users }).await;
                }
            });
        }

        // Chat search: live events, history, undecrypted ones, files.
        tasks.extend(index::spawn(&client, meta.clone(), user, account));

        // What the user's push rules say to notify about (so not muted
        // rooms), to Web Push: not the user's own messages, nor those of a
        // room open in front.
        let viewing = Arc::new(Viewing::default());
        {
            let (user, stats, meta, viewing) = (user.to_string(), stats.clone(), meta.clone(), viewing.clone());
            let history_delivery = history_delivery.clone();
            client
                .register_notification_handler(move |n: Notification, room: Room, _client: Client| {
                    let (user, stats, meta, viewing) = (user.clone(), stats.clone(), meta.clone(), viewing.clone());
                    let queue = history_delivery.clone();
                    async move { queue.dispatch(user, room, |user, room| async move {
                        notify(&user, n, room, &meta, &viewing, connected_at, stats).await;
                    }).await }
                })
                .await;
        }
        // Rooms set to mentions: replies to the user's messages, and mentions
        // of their network ghosts, that the push rules do not notify about
        // ([`mute::extra_push`]).
        {
            let (user, stats, meta, viewing) = (user.to_string(), stats.clone(), meta.clone(), viewing.clone());
            let history_delivery = history_delivery.clone();
            client.add_event_handler(move |_: OriginalSyncRoomMessageEvent, room: Room, raw: RawEvent| {
                let (user, stats, meta, viewing) = (user.clone(), stats.clone(), meta.clone(), viewing.clone());
                let queue = history_delivery.clone();
                async move { queue.dispatch(user, room, |user, room| async move {
                    notify_mentions_mode(&user, raw, room, &meta, &viewing, connected_at, stats).await;
                }).await }
            });
        }

        // Outgoing webhooks (crate::webhooks): metadata of messages from
        // others, when the user has a chat hook.
        {
            let (user, meta) = (user.to_string(), meta.clone());
            client.add_event_handler(move |ev: OriginalSyncRoomMessageEvent, room: Room, raw: RawEvent| {
                let (user, meta) = (user.clone(), meta.clone());
                let queue = history_delivery.clone();
                async move { queue.dispatch(user, room, |user, room| async move {
                    webhook_event(&user, account, ev, raw, room, &meta, connected_at).await;
                }).await }
            });
        }

        // Offline mode: when the homeserver cannot be reached (not up yet,
        // restarting) the service checks /versions and syncs again by itself.
        let sync = Arc::new(
            SyncService::builder(client.clone())
                .with_offline_mode()
                .build()
                .await
                .map_err(|e| format!("sync service: {e}"))?,
        );
        sync.start().await;
        if let Some(wake) = gone_wake {
            tasks.push(gone::watch_count(sync.room_list_service(), wake));
        }

        // Shared task boards of this account.
        tasks.extend(boards::spawn(&client, sync.clone(), self.db.clone(), self.event_bus.clone(), user, account));

        // Sync errors: start again with backoff; a sync that keeps failing
        // against a homeserver that answers gets new sessions, then a new
        // client (see [`supervise`]).
        {
            let (sync, user) = (sync.clone(), user.to_string());
            tasks.push(tokio::spawn(async move {
                use matrix_sdk_ui::sync_service::State;
                let mut delay = Duration::from_secs(5);
                let mut health = supervise::Health::default();
                let mut states = sync.state();
                let mut current = states.get();
                loop {
                    let seen = match &current {
                        State::Running => supervise::Seen::Running,
                        State::Offline => supervise::Seen::Offline,
                        State::Error(_) => supervise::Seen::Error,
                        _ => supervise::Seen::Other,
                    };
                    if seen == supervise::Seen::Running {
                        delay = Duration::from_secs(5);
                    }
                    match health.on(seen, Instant::now()) {
                        supervise::Action::None => {}
                        supervise::Action::Restart => {
                            if let State::Error(e) = &current {
                                tracing::warn!(user = %short(&user), error = %e, retry_s = delay.as_secs(), "Matrix: sync failed");
                            }
                            tokio::time::sleep(delay).await;
                            sync.start().await;
                            delay = (delay * 2).min(MAX_BACKOFF);
                        }
                        supervise::Action::Reset => {
                            tracing::warn!(user = %short(&user), failures = supervise::FAILURES, "Matrix: sync keeps failing; starting new sync sessions");
                            sync.expire_sessions().await;
                            tokio::time::sleep(delay).await;
                            sync.start().await;
                            delay = (delay * 2).min(MAX_BACKOFF);
                        }
                        supervise::Action::Rebuild => {
                            if let Some(m) = global().cloned() {
                                m.rebuild(&user, account);
                            }
                            return;
                        }
                    }
                    match states.next().await {
                        Some(s) => current = s,
                        None => return,
                    }
                }
            }));
        }

        // A room's summary changed (last message, unread, name): to the
        // user's WebSocket, at most once a second per room and only when
        // what the chat list shows is different.
        {
            let mut notable = client.room_info_notable_update_receiver();
            let (client, meta, bus, user) = (client.clone(), meta.clone(), self.event_bus.clone(), user.to_string());
            tasks.push(tokio::spawn(async move {
                let mut throttle = Throttle::new(ROOM_UPDATE_GAP);
                let mut sent: HashMap<OwnedRoomId, serde_json::Value> = HashMap::new();
                let mut tick = tokio::time::interval(Duration::from_millis(250));
                tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                loop {
                    tokio::select! {
                        u = notable.recv() => match u {
                            Ok(u) => throttle.mark(u.room_id),
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                                for r in client.joined_rooms() {
                                    throttle.mark(r.room_id().to_owned());
                                }
                            }
                            Err(_) => return,
                        },
                        _ = tick.tick() => {
                            for id in throttle.due(Instant::now()) {
                                let Some(room) = client.get_room(&id) else { continue };
                                if room.state() != RoomState::Joined || boards::is_board(&room) {
                                    continue;
                                }
                                let Some(summary) = meta.visible_summary(&user, &room).await else { continue };
                                if sent.get(&id) == Some(&summary) {
                                    continue;
                                }
                                sent.insert(id, summary.clone());
                                bus.publish(&user, MailEvent::ChatRoomUpdate { room: summary }).await;
                            }
                        }
                    }
                }
            }));
        }

        // Internal mode: the bridge ghosts of the user's own network
        // accounts (their messages from the phone are the user's own).
        if let (Some(bridges), Some(cfg)) = (self.bridges().cloned().filter(|_| main), self.internal.as_ref())
            && bridges.configs().next().is_some()
        {
            let (client, meta, wake, server) = (client.clone(), meta.clone(), refresh_own.clone(), cfg.server_name.clone());
            tasks.push(tokio::spawn(async move {
                loop {
                    if let Some(mxid) = client.user_id().map(|u| u.to_string()) {
                        let (mut ghosts, mut logins, mut management) = (HashMap::new(), HashMap::new(), HashMap::new());
                        for b in bridges.configs() {
                            let Some(p) = bridges.provisioner(&b.id) else { continue };
                            match p.whoami(&mxid).await {
                                Ok(w) => {
                                    ghosts.extend(bridges::own_ghosts(b, &w, &server).into_iter().map(|g| (g, b.id.clone())));
                                    logins.extend(bridges::own_logins(b, &w, &server));
                                    if let Some(room) = bridges::management_room(&w) {
                                        management.insert(room, b.id.clone());
                                    }
                                }
                                Err(e) => tracing::debug!(bridge = %b.id, error = %e, "Matrix: whoami for own ghosts"),
                            }
                        }
                        meta.set_own_ghosts(ghosts);
                        meta.set_own_logins(logins);
                        meta.set_management_rooms(management);
                    }
                    tokio::select! {
                        _ = wake.notified() => {}
                        _ = tokio::time::sleep(OWN_GHOSTS_REFRESH) => {}
                    }
                }
            }));
        }

        // Internal mode: join the portal rooms the bridges invite the user to.
        if let Some(bridges) = self.bridges().filter(|b| main && b.configs().next().is_some()) {
            let wake = Arc::new(Notify::new());
            {
                let wake = wake.clone();
                client.add_event_handler(move |ev: StrippedRoomMemberEvent, client: Client| {
                    let wake = wake.clone();
                    async move {
                        if ev.content.membership == MembershipState::Invite && client.user_id() == Some(&*ev.state_key) {
                            wake.notify_one();
                        }
                    }
                });
            }
            let (client, bridges, user) = (client.clone(), bridges.clone(), user.to_string());
            tasks.push(tokio::spawn(async move {
                let mut attempts: HashMap<OwnedRoomId, u8> = HashMap::new();
                loop {
                    join_bridge_invites(&client, &bridges, &user, &mut attempts).await;
                    tokio::select! {
                        _ = wake.notified() => {}
                        _ = tokio::time::sleep(INVITE_SWEEP) => {}
                    }
                }
            }));
        }

        // A room the user joined elsewhere (another client, or an invite not
        // from a bridge) can stay an invite here: sliding sync does not
        // always send the join (seen with Continuwuity), also not after a
        // restart. Invites the homeserver lists as joined are marked joined.
        {
            let (client, user) = (client.clone(), user.to_string());
            tasks.push(tokio::spawn(async move {
                tokio::time::sleep(STALE_INVITE_FIRST).await;
                let mut pace = InvitePace::default();
                // Whether a board invite's inviter is someone the user shares a room with (per invite).
                let mut known: HashMap<OwnedRoomId, bool> = HashMap::new();
                let mut failed: HashMap<OwnedRoomId, (u32, Instant)> = HashMap::new();
                let mut checked: Option<Instant> = None;
                loop {
                    // Only the local room list is looked at each tick; the
                    // homeserver is asked when a check is due.
                    let open: Vec<Room> = client.invited_rooms().into_iter().filter(boards::is_board).collect();
                    known.retain(|id, _| open.iter().any(|r| r.room_id() == id));
                    for r in &open {
                        if !known.contains_key(r.room_id()) {
                            let k = inviter_known(&client, r).await;
                            known.insert(r.room_id().to_owned(), k);
                        }
                    }
                    let from_known: HashSet<OwnedRoomId> = known.iter().filter(|(_, k)| **k).map(|(id, _)| id.clone()).collect();
                    let wait = pace.wait(&from_known, Instant::now());
                    if checked.is_none_or(|t| t.elapsed() >= wait) {
                        checked = Some(Instant::now());
                        settle_joined_invites(&client, &user, &mut failed).await;
                    }
                    tokio::time::sleep(BOARD_INVITE_SWEEP).await;
                }
            }));
        }

        // Spike measurements: first sync (polled; the state may change before
        // a subscriber sees it).
        {
            let (state, rls, stats, user) = (sync.state(), sync.room_list_service(), stats.clone(), user.to_string());
            tasks.push(tokio::spawn(async move {
                let list = rls.all_rooms().await.ok();
                let loading = list.as_ref().map(|l| l.loading_state());
                let mut last_state = None;
                let mut tick = tokio::time::interval(Duration::from_millis(200));
                loop {
                    tick.tick().await;
                    let s = state.get();
                    if last_state.as_ref() != Some(&format!("{s:?}")) {
                        tracing::info!(user = %short(&user), state = ?s, "Matrix: sync state");
                        last_state = Some(format!("{s:?}"));
                    }
                    let max = match loading.as_ref().map(|l| l.get()) {
                        Some(matrix_sdk_ui::room_list_service::RoomListLoadingState::Loaded { maximum_number_of_rooms }) => maximum_number_of_rooms,
                        _ => None,
                    };
                    let rooms = rls.client().joined_rooms().len();
                    let mut st = stats.lock().unwrap();
                    st.rooms = rooms;
                    if st.first_running_ms.is_none() && matches!(s, matrix_sdk_ui::sync_service::State::Running) {
                        st.first_running_ms = Some(started.elapsed().as_millis() as u64);
                    }
                    if st.all_rooms_ms.is_none() && max.is_some_and(|m| rooms as u32 >= m) {
                        st.all_rooms_ms = Some(started.elapsed().as_millis() as u64);
                        tracing::info!(user = %short(&user), rooms, ms = st.all_rooms_ms, "Matrix: all rooms loaded");
                        timing::first_sync(&user, account, rls.client(), restore_ms, st.first_running_ms, st.all_rooms_ms.unwrap_or_default(), rooms);
                    }
                    if st.all_rooms_ms.is_some() && st.first_running_ms.is_some() {
                        break;
                    }
                }
                drop(list);
                // The rooms opened last load in the background now, so they
                // open with what is new (#101).
                if let Some(c) = match global() {
                    Some(m) => m.get_account(&user, account).await,
                    None => None,
                } {
                    crate::routes::chat_timeline::warm_up(&user, c).await;
                }
            }));
        }

        clients.insert(
            user.to_string(),
            Arc::new(UserClient {
                client,
                sync,
                timelines: Mutex::new(HashMap::new()),
                pages,
                tasks,
                started,
                meta,
                refresh_own,
                viewing,
                account,
                verify: verifier,
                token_rejected,
            }),
        );
        tracing::info!(user = %short(user), account = account.as_str(), running = clients.len() + others, "Matrix: client started");
        Ok(())
    }

    /// The user's sync kept failing after new sessions: stop the client and
    /// start it again from the stored session, after a backoff that grows
    /// while rebuilds follow each other (reset after an hour without one).
    fn rebuild(self: &Arc<Self>, user: &str, account: Account) {
        let n = {
            let mut r = self.rebuilds.lock().unwrap();
            let e = r.entry(format!("{user}|{}", account.as_str())).or_insert((0, Instant::now()));
            if e.1.elapsed() > REBUILD_QUIET {
                e.0 = 0;
            }
            e.0 += 1;
            e.1 = Instant::now();
            e.0
        };
        let delay = rebuild_delay(n);
        tracing::warn!(user = %short(user), account = account.as_str(), rebuilds = n, in_s = delay.as_secs(), "Matrix: sync still failing after new sessions; building the client again");
        let (me, user) = (self.clone(), user.to_string());
        // Detached: stopping the client aborts the task that asked.
        tokio::spawn(async move {
            me.stop_account(&user, account).await;
            tokio::time::sleep(delay).await;
            if let Err(e) = me.start_account(&user, account).await {
                tracing::warn!(user = %short(&user), error = %e, "Matrix: could not build the client again");
            }
        });
    }

    /// Stop a user's main client (shutdown, disable, rename, disconnect).
    pub async fn stop(&self, user: &str) {
        self.stop_account(user, Account::Main).await
    }

    /// Stop all of a user's clients.
    pub async fn stop_all(&self, user: &str) {
        for account in [Account::Main, Account::External] {
            self.stop_account(user, account).await;
        }
    }

    pub async fn stop_account(&self, user: &str, account: Account) {
        let Some(c) = self.map(account).lock().await.remove(user) else { return };
        c.sync.stop().await;
        for t in &c.tasks {
            t.abort();
        }
        tracing::info!(user = %short(user), account = account.as_str(), uptime_s = c.started.elapsed().as_secs(), "Matrix: client stopped");
    }

    /// Shut the user's chat down (disable, password reset, directory moved,
    /// delete): both clients stopped with their background tasks, a sign-in
    /// to an external account or a bridge login in progress cancelled. Their
    /// data stays; [`Self::resume`] starts the clients again.
    pub async fn stop_user(&self, user: &str) {
        self.stop_all(user).await;
        self.ext.take_pending(user);
        self.ext.cancel_device_login(user);
        if let Some(bridges) = self.bridges() {
            bridges.cancel_all(user).await;
        }
        let prefix = format!("{user}|");
        self.rebuilds.lock().unwrap().retain(|k, _| !k.starts_with(&prefix));
    }

    /// The user signed in: start their clients that have a stored session
    /// and are not running (stopped by a shutdown, or not started at boot).
    /// In the background; failures are logged.
    pub fn resume(self: &Arc<Self>, user: &str) {
        let (me, user) = (self.clone(), user.to_string());
        tokio::spawn(async move {
            for account in [Account::Main, Account::External] {
                if !me.may_run(account)
                    || me.get_account(&user, account).await.is_some()
                    || !me.account_dir(&user, account).join(SESSION_FILE).is_file()
                {
                    continue;
                }
                if let Err(e) = me.start_account(&user, account).await {
                    tracing::warn!(user = %short(&user), account = account.as_str(), error = %e, "Matrix: could not start client after sign-in");
                }
            }
        });
    }

    /// The user is being deleted: stop their chat, then on the networks and
    /// homeservers remove what Rave made for them. In internal mode every
    /// bridge login of their account is logged out (WhatsApp, Signal and the
    /// like drop the linked device) and the account is deactivated; a device
    /// left (another mode, or deactivation failed) and the external
    /// account's device are logged out. Best effort: failures are logged.
    /// Their files go with the data directory; call this before it is removed.
    pub async fn remove_user(&self, user: &str) -> Removal {
        let mut out = Removal::default();
        let main = self.get(user).await.map(|c| c.client.clone());
        let external = self.get_account(user, Account::External).await.map(|c| c.client.clone());
        self.stop_user(user).await;

        if let (Some(cfg), Some(account)) = (self.internal.as_ref(), self.load_account(user)) {
            out.bridge_logins = cfg.bridges.logout_everywhere(user, &account.user_id).await;
            match deactivate_internal(&cfg.homeserver, &account).await {
                Ok(()) => out.deactivated = true,
                Err(e) => tracing::warn!(user = %short(user), error = %e, "Matrix: could not deactivate the internal account"),
            }
        }
        // Deactivation logged every device out already.
        if !out.deactivated {
            out.main_logged_out = self.log_out(user, Account::Main, main).await;
        }
        out.external_logged_out = self.log_out(user, Account::External, external).await;
        tracing::info!(
            user = %short(user),
            bridge_logins = out.bridge_logins,
            deactivated = out.deactivated,
            main_logged_out = out.main_logged_out,
            external_logged_out = out.external_logged_out,
            "Matrix: chat of a deleted user removed"
        );
        out
    }

    /// Log one of the user's devices out: the stopped client given, else one
    /// built from the stored session. False when there was none or it failed.
    async fn log_out(&self, user: &str, account: Account, client: Option<Client>) -> bool {
        let client = match client {
            Some(c) => c,
            None => match self.load_session(user, account) {
                Ok(Some(stored)) => match self.restored(user, account, stored).await {
                    Ok(c) => c,
                    Err(e) => {
                        tracing::warn!(user = %short(user), account = account.as_str(), error = %e, "Matrix: could not restore the session to log out");
                        return false;
                    }
                },
                _ => return false,
            },
        };
        match client.logout().await {
            Ok(_) => true,
            Err(e) => {
                tracing::warn!(user = %short(user), account = account.as_str(), error = %e, "Matrix: logout failed");
                false
            }
        }
    }

    /// A client on the user's store with the stored session, not syncing.
    async fn restored(&self, user: &str, account: Account, stored: StoredSession) -> Result<Client, String> {
        let client = self.builder(user, account, &stored.homeserver).await?;
        let session: AuthSession = match (stored.oauth, stored.session) {
            (Some(o), _) => o.into(),
            (None, Some(m)) => m.into(),
            (None, None) => return Err("stored session is empty".into()),
        };
        client.restore_session(session).await.map_err(|e| format!("restore: {e}"))?;
        Ok(client)
    }

    /// Disconnect: log the device out at the homeserver and forget it here.
    /// In internal mode the account itself stays (and so do its bridge
    /// logins and chats); logins in progress are cancelled.
    pub async fn disconnect(&self, user: &str) -> Result<(), String> {
        if let Some(bridges) = self.bridges() {
            bridges.cancel_all(user).await;
        }
        let client = self.get(user).await.map(|c| c.client.clone());
        self.stop(user).await;
        if let Some(client) = client
            && let Err(e) = client.logout().await
        {
            tracing::warn!(user = %short(user), error = %e, "Matrix: logout failed");
        }
        let dir = self.matrix_dir(user);
        if dir.exists() {
            std::fs::remove_dir_all(&dir).map_err(|e| e.to_string())?;
        }
        let external = self.get_account(user, Account::External).await.is_some();
        index::forget(user, Account::Main, external).await;
        Ok(())
    }
}

/// Internal mode: the account Rave registered for a user.
#[derive(serde::Serialize, serde::Deserialize)]
struct InternalAccount {
    user_id: String,
    password: String,
}

/// What [`MatrixManager::remove_user`] did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Removal {
    /// Network logins logged out of the bridges.
    pub bridge_logins: usize,
    /// The internal account was deactivated.
    pub deactivated: bool,
    pub main_logged_out: bool,
    pub external_logged_out: bool,
}

/// Each call of a deactivation ends after this.
const DEACTIVATE_TIMEOUT: Duration = Duration::from_secs(20);

/// Deactivate the internal account (the user is deleted): sign in with its
/// password on a client of its own (memory store) and deactivate it with
/// that password (user-interactive auth). The homeserver logs every device
/// out, leaves the rooms and never gives the name out again.
async fn deactivate_internal(homeserver: &str, account: &InternalAccount) -> Result<(), String> {
    use matrix_sdk::ruma::api::client::uiaa::{MatrixUserIdentifier, Password, UserIdentifier};
    let client = Client::builder()
        .homeserver_url(homeserver)
        .request_config(RequestConfig::new().timeout(DEACTIVATE_TIMEOUT))
        .build()
        .await
        .map_err(|e| format!("client: {e}"))?;
    client
        .matrix_auth()
        .login_username(&account.user_id, &account.password)
        .initial_device_display_name("Rave")
        .send()
        .await
        .map_err(|e| format!("login: {e}"))?;
    let mut session: Option<String> = None;
    // First without auth (the server answers with a UIA session), then with the password.
    for attempt in 0..2 {
        let auth = (attempt > 0).then(|| {
            let mut p = Password::new(
                UserIdentifier::Matrix(MatrixUserIdentifier::new(account.user_id.clone())),
                account.password.clone(),
            );
            p.session = session.clone();
            AuthData::Password(p)
        });
        match client.account().deactivate(None, auth, true).await {
            Ok(_) => return Ok(()),
            Err(e) => match e.as_uiaa_response() {
                Some(uiaa) if attempt == 0 => session = uiaa.session.clone(),
                _ => return Err(format!("deactivate: {e}")),
            },
        }
    }
    Err("deactivate: the homeserver asked for more than the password".into())
}

fn random_password() -> String {
    use base64::Engine;
    let bytes: [u8; 32] = rand::random();
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// Register the first free local part with the registration token (UIA
/// `m.login.registration_token`). On success the client holds the session.
async fn register_internal(client: &Client, cfg: &InternalConfig, localparts: &[String], password: &str) -> Result<String, String> {
    for localpart in localparts {
        let mut uia_session: Option<String> = None;
        // First without auth (the server answers with a UIA session), then
        // with the token.
        for attempt in 0..2 {
            let mut req = register::v3::Request::new();
            req.username = Some(localpart.clone());
            req.password = Some(password.to_string());
            req.initial_device_display_name = Some("Rave".to_string());
            if attempt > 0 {
                let mut token = RegistrationToken::new(cfg.registration_token().to_string());
                token.session = uia_session.clone();
                req.auth = Some(AuthData::RegistrationToken(token));
            }
            match client.matrix_auth().register(req).await {
                Ok(_) => return Ok(localpart.clone()),
                Err(e) => {
                    if let Some(uiaa) = e.as_uiaa_response() {
                        if attempt == 0 {
                            uia_session = uiaa.session.clone();
                            continue;
                        }
                        return Err("the chat server refused the registration token".into());
                    }
                    match e.client_api_error_kind() {
                        Some(ErrorKind::UserInUse | ErrorKind::Exclusive | ErrorKind::InvalidUsername) => break,
                        _ => return Err(format!("register: {e}")),
                    }
                }
            }
        }
    }
    Err("no free chat user name".into())
}

/// Join the rooms a configured bridge (bot or ghost) invited the user to;
/// other invites stay invites. A room that will not join is tried a few
/// times, then left.
async fn join_bridge_invites(client: &Client, bridges: &BridgeLogins, user: &str, attempts: &mut HashMap<OwnedRoomId, u8>) {
    let invited = client.invited_rooms();
    let current: HashSet<OwnedRoomId> = invited.iter().map(|r| r.room_id().to_owned()).collect();
    attempts.retain(|id, _| current.contains(id));
    for room in invited {
        let tries = attempts.entry(room.room_id().to_owned()).or_insert(0);
        if *tries >= MAX_JOIN_ATTEMPTS {
            continue;
        }
        let Ok(invite) = room.invite_details().await else { continue };
        let Some(bridge) = bridges.bridge_of(invite.inviter_id.as_str()) else {
            *tries = MAX_JOIN_ATTEMPTS;
            continue;
        };
        *tries += 1;
        match room.join().await {
            Ok(()) => tracing::info!(user = %short(user), bridge = %bridge.id, "Matrix: joined a bridge portal"),
            Err(e) => tracing::warn!(user = %short(user), bridge = %bridge.id, error = %e, "Matrix: could not join a bridge portal"),
        }
    }
}

/// Mark the rooms that are invites here but joined at the homeserver as
/// joined. Joining a room one is in changes nothing on the server; the SDK
/// then records the room as joined. A room that fails is left alone for a
/// while (`failed`: its failures and when it may be tried again).
async fn settle_joined_invites(client: &Client, user: &str, failed: &mut HashMap<OwnedRoomId, (u32, Instant)>) {
    let invited = client.invited_rooms();
    failed.retain(|id, _| invited.iter().any(|r| r.room_id() == id));
    if invited.is_empty() {
        return;
    }
    let joined = match client.send(matrix_sdk::ruma::api::client::membership::joined_rooms::v3::Request::new()).await {
        Ok(r) => r.joined_rooms.into_iter().collect::<HashSet<_>>(),
        Err(e) => {
            tracing::debug!(user = %short(user), error = %e, "Matrix: joined rooms");
            return;
        }
    };
    let now = Instant::now();
    for room in stale_invites(invited.iter().map(|r| r.room_id()), &joined) {
        if failed.get(room).is_some_and(|(_, next)| *next > now) {
            continue;
        }
        match client.join_room_by_id(room).await {
            Ok(_) => {
                failed.remove(room);
                tracing::info!(user = %short(user), "Matrix: an invite joined elsewhere is now a joined room");
                // A board room: its list now, not at the next sweep.
                boards::rooms_changed(user);
            }
            Err(e) => {
                let n = failed.get(room).map_or(0, |(n, _)| *n) + 1;
                failed.insert(room.to_owned(), (n, now + settle_backoff(n)));
                tracing::warn!(user = %short(user), error = %e, "Matrix: could not settle a room joined elsewhere");
            }
        }
    }
}

/// Wait after the `n`th failure to settle a room in a row.
fn settle_backoff(n: u32) -> Duration {
    SETTLE_BACKOFF.saturating_mul(1 << n.saturating_sub(1).min(10)).min(SETTLE_BACKOFF_MAX)
}

/// Whether the one who sent an invite is someone the user shares a room
/// with (a DM or another room): a stranger's invites do not speed up the
/// check.
async fn inviter_known(client: &Client, room: &Room) -> bool {
    let Ok(invite) = room.invite_details().await else { return false };
    let inviter = invite.inviter_id;
    if client.get_dm_room(&inviter).is_some() {
        return true;
    }
    for r in client.joined_rooms().into_iter().take(MAX_INVITER_ROOMS) {
        if matches!(r.get_member_no_sync(&inviter).await, Ok(Some(m)) if *m.membership() == MembershipState::Join) {
            return true;
        }
    }
    false
}

/// How often invites joined elsewhere are checked for: often for a while
/// after a new board invite from someone the user knows (its board should
/// show within seconds of being accepted in another client), else seldom.
/// A fast phase lasts [`FAST_PHASE`], and a new one starts at most
/// [`FAST_GAP`] after the last one started, however many invites come.
#[derive(Default)]
struct InvitePace {
    seen: HashSet<OwnedRoomId>,
    fast_since: Option<Instant>,
}

impl InvitePace {
    /// The wait before the next check, with `open` the board invites from
    /// people the user knows that are open now.
    fn wait(&mut self, open: &HashSet<OwnedRoomId>, now: Instant) -> Duration {
        let new = open.iter().any(|r| !self.seen.contains(r));
        self.seen.clone_from(open);
        if new && self.fast_since.is_none_or(|t| now.duration_since(t) >= FAST_GAP) {
            self.fast_since = Some(now);
        }
        match self.fast_since {
            Some(t) if !open.is_empty() && now.duration_since(t) < FAST_PHASE => BOARD_INVITE_SWEEP,
            _ => STALE_INVITE_SWEEP,
        }
    }
}

/// The invited rooms that the homeserver lists as joined.
fn stale_invites<'a>(invited: impl Iterator<Item = &'a RoomId>, joined: &HashSet<OwnedRoomId>) -> Vec<&'a RoomId> {
    invited.filter(|r| joined.contains(*r)).collect()
}

/// A stored session: native Matrix (password, internal mode) or OAuth.
#[derive(serde::Serialize, serde::Deserialize)]
struct StoredSession {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    session: Option<MatrixSession>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    oauth: Option<OAuthSession>,
    homeserver: String,
}

impl UserClient {
    /// The room's timeline, made once and kept while the client runs.
    pub async fn timeline(&self, room_id: &RoomId) -> Result<Arc<Timeline>, String> {
        if let Some(t) = self.timelines.lock().await.get(room_id) {
            return Ok(t.clone());
        }
        let room = self.client.get_room(room_id).ok_or("no such room")?;
        let t = Arc::new(timing::phase("timeline_open", room.timeline()).await.map_err(|e| e.to_string())?);
        self.timelines.lock().await.insert(room_id.to_owned(), t.clone());
        Ok(t)
    }
}

/// The push rules said "notify": tell the user's devices (Web Push, kind
/// `chat`). Only events since the client started, not the user's own (also
/// from their phone through a bridge), not in a room open in front.
async fn notify(
    user: &str,
    n: Notification,
    room: Room,
    meta: &RoomMeta,
    viewing: &Viewing,
    connected_at: MilliSecondsSinceUnixEpoch,
    stats: Arc<std::sync::Mutex<SyncStats>>,
) {
    if !n.actions.iter().any(|a| a.should_notify()) || boards::is_board(&room) || meta.bridge_room(&room).await.is_some() {
        return;
    }
    let matrix_sdk::deserialized_responses::RawAnySyncOrStrippedTimelineEvent::Sync(raw) = &n.event else { return };
    let Ok(ev) = raw.deserialize() else { return };
    meta.learn_own(ev.sender().as_str()).await;
    if meta.is_own(ev.sender().as_str())
        || !history::live(user, &room, ev.event_id().as_str(), ev.origin_server_ts().0.into(), connected_at.0.into()).await
    {
        return;
    }
    // Snoozed, or muted a moment ago (the rules here may lag behind).
    if meta.mute.level(&room).await.0 == mute::Level::Off {
        tracing::debug!(user = %short(user), "Matrix: no push for a room that is off");
        return;
    }
    push_event(user, ev, raw, room, meta, viewing, stats).await;
}

/// A message in a room set to mentions that the push rules did not notify
/// about but Rave does ([`mute::extra_push`]): a reply to one of the user's
/// messages, or a mention of their network ghost.
async fn notify_mentions_mode(
    user: &str,
    raw: RawEvent,
    room: Room,
    meta: &RoomMeta,
    viewing: &Viewing,
    connected_at: MilliSecondsSinceUnixEpoch,
    stats: Arc<std::sync::Mutex<SyncStats>>,
) {
    if boards::is_board(&room) || meta.bridge_room(&room).await.is_some() {
        return;
    }
    let Ok(v) = serde_json::from_str::<serde_json::Value>(raw.get()) else { return };
    let sender = v["sender"].as_str().unwrap_or_default();
    meta.learn_own(sender).await;
    let Some(event) = v["event_id"].as_str() else { return };
    let sent_at = v["origin_server_ts"].as_u64().unwrap_or_default();
    if meta.is_own(sender) || !history::live(user, &room, event, sent_at, connected_at.0.into()).await {
        return;
    }
    let (level, _) = meta.mute.level(&room).await;
    if level != mute::Level::Mentions {
        return;
    }
    let content = &v["content"];
    let mentioned = mute::mentions_own(content, |id| meta.is_own(id));
    let mut reply_to_own = false;
    if !mentioned
        && let Some(target) = mute::reply_target(content).and_then(|t| matrix_sdk::ruma::OwnedEventId::try_from(t).ok())
        && let Ok(ev) = room.load_or_fetch_event(&target, None).await
        && let Ok(Some(s)) = ev.raw().get_field::<String>("sender")
    {
        reply_to_own = meta.is_own(&s);
    }
    if !mentioned && !reply_to_own {
        return;
    }
    let raw_ev = matrix_sdk::ruma::serde::Raw::<AnySyncTimelineEvent>::from_json(raw.0.clone());
    let rules_notify = matches!(room.event_push_actions(&raw_ev).await, Ok(Some(actions)) if actions.iter().any(|a| a.should_notify()));
    if !mute::extra_push(level, rules_notify, mentioned, reply_to_own) {
        return;
    }
    let Ok(ev) = raw_ev.deserialize() else { return };
    push_event(user, ev, &raw_ev, room, meta, viewing, stats).await;
}

/// A message from someone else for the user's webhooks
/// ([`crate::webhooks::ChatMeta`]): who, where and the flags the hooks'
/// filters use; never the text or a file name. Not edits, not the user's own,
/// not from before the client started.
async fn webhook_event(
    user: &str,
    account: Account,
    ev: OriginalSyncRoomMessageEvent,
    raw: RawEvent,
    room: Room,
    meta: &RoomMeta,
    connected_at: MilliSecondsSinceUnixEpoch,
) {
    let Some(hooks) = crate::webhooks::global() else { return };
    if boards::is_board(&room) || meta.bridge_room(&room).await.is_some() || !hooks.wants_chat(user).await
        || !history::live(user, &room, ev.event_id.as_str(), ev.origin_server_ts.0.into(), connected_at.0.into()).await
    {
        return;
    }
    let sender = ev.sender.to_string();
    meta.learn_own(&sender).await;
    if meta.is_own(&sender) {
        return;
    }
    let Ok(v) = serde_json::from_str::<serde_json::Value>(raw.get()) else { return };
    let content = &v["content"];
    let rel = &content["m.relates_to"];
    if rel["rel_type"] == "m.replace" {
        return;
    }
    let mention = mute::mentions_own(content, |id| meta.is_own(id));
    let reply_to = mute::reply_target(content).map(str::to_string);
    let mut reply_to_own = false;
    if let Some(target) = reply_to.as_deref().and_then(|t| matrix_sdk::ruma::OwnedEventId::try_from(t).ok())
        && let Ok(e) = room.load_or_fetch_event(&target, None).await
        && let Ok(Some(s)) = e.raw().get_field::<String>("sender")
    {
        reply_to_own = meta.is_own(&s);
    }
    let raw_ev = matrix_sdk::ruma::serde::Raw::<AnySyncTimelineEvent>::from_json(raw.0.clone());
    let rules_notify = matches!(room.event_push_actions(&raw_ev).await, Ok(Some(actions)) if actions.iter().any(|a| a.should_notify()));
    let (level, _) = meta.mute.level(&room).await;
    let notify = level != mute::Level::Off && (rules_notify || mute::extra_push(level, rules_notify, mention, reply_to_own));
    let msgtype = content["msgtype"].as_str().unwrap_or_default().to_string();
    // The raw content keeps the bridges' markers (a bot's own name).
    let profile_name = rooms::message_shown(content).and_then(|s| s.profile).and_then(|p| p.name);
    let sender_name = match profile_name {
        Some(n) => n,
        None => meta.sender_name(&room, &sender).await,
    };
    let c = crate::webhooks::ChatMeta {
        account: account.as_str().to_string(),
        room: room.room_id().to_string(),
        room_name: meta.room_name(&room).await,
        network: meta.network(&room).await,
        direct: room.is_direct().await.unwrap_or(false),
        encrypted: room.latest_encryption_state().await.map(|s| s.is_encrypted()).unwrap_or(false),
        event_id: ev.event_id.to_string(),
        sender,
        sender_name,
        has_attachment: matches!(msgtype.as_str(), "m.image" | "m.file" | "m.video" | "m.audio"),
        msgtype,
        mention,
        reply_to_own,
        thread: (rel["rel_type"] == "m.thread").then(|| rel["event_id"].as_str().map(str::to_string)).flatten(),
        reply_to,
        notify,
        ts: u64::from(ev.origin_server_ts.0),
    };
    let login = crate::realtime::background::global().and_then(|w| w.creds(user)).map(|c| c.email).unwrap_or_default();
    hooks.chat_received(user, &login, c).await;
}

/// Push a message (see [`notify`]): not for the room open in front, nor edits.
async fn push_event(
    user: &str,
    ev: AnySyncTimelineEvent,
    // The event as received: content fields the SDK's types drop (bridges' markers).
    raw: &matrix_sdk::ruma::serde::Raw<AnySyncTimelineEvent>,
    room: Room,
    meta: &RoomMeta,
    viewing: &Viewing,
    stats: Arc<std::sync::Mutex<SyncStats>>,
) {
    if viewing.is_open(room.room_id(), Instant::now()) {
        tracing::debug!(user = %short(user), "Matrix: no push for the room open in front");
        return;
    }
    // A bot's own name for this message (Slack).
    let mut profile_name = None;
    // A picture or video with a thumbnail to show (pictures in notifications).
    let mut picture = false;
    let body = match &ev {
        AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::RoomMessage(m)) => {
            let Some(o) = m.as_original() else { return };
            // Edits change a message already notified about.
            if matches!(o.content.relates_to, Some(matrix_sdk::ruma::events::room::message::Relation::Replacement(_))) {
                return;
            }
            let mut content = serde_json::to_value(&o.content).unwrap_or_default();
            if let Ok(v) = raw.deserialize_as::<serde_json::Value>() {
                special::add_raw_fields(&mut content, &v["content"]);
            }
            meta.vet_content(o.sender.as_str(), &mut content);
            let shown = rooms::message_shown(&content);
            profile_name = shown.as_ref().and_then(|s| s.profile.as_ref()).and_then(|p| p.name.clone());
            picture = has_thumbnail(&content);
            preview(shown.as_ref())
        }
        AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::Sticker(_)) => Some("Sticker".to_string()),
        AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::RoomEncrypted(_)) => None,
        _ => return,
    };
    stats.lock().unwrap().notifications += 1;
    let latency = now_ms().saturating_sub(u64::from(ev.origin_server_ts().0));
    let room_name = meta.room_name(&room).await.unwrap_or_else(|| room.room_id().to_string());
    let sender = meta.message_sender_name(&room, ev.sender().as_str(), profile_name).await;
    let network = meta.network(&room).await;
    let logins = meta.logins(&room).await;
    tracing::info!(user = %short(user), latency_ms = latency, encrypted_undecrypted = body.is_none(), event = %ev.event_id(), "Matrix: chat_push_call");
    if let Some(push) = crate::web_push::global() {
        let room_id = room.room_id().to_string();
        let event_id = ev.event_id().to_string();
        let msg = crate::web_push::ChatPush {
            room_id: &room_id,
            room: &room_name,
            sender: &sender,
            sender_id: ev.sender().as_str(),
            body: body.as_deref(),
            group: meta.room_is_group(&room).await,
            avatar: meta.sender_avatar_mxc(&room, ev.sender().as_str()).await.map(|m| (meta.account(), m)),
            picture: picture.then_some(event_id.as_str()),
        };
        if let Err(e) = push.push_chat(user, &msg, crate::web_push::ChatSource { network: network.as_deref(), logins: &logins }).await {
            tracing::warn!(error = %e, "Chat push failed");
        }
    }
}

/// Whether a message's content is a picture or video with a small
/// thumbnail to show in a notification (the sender's, or the homeserver's of
/// a plain picture; see [`crate::routes::files_chat::list_thumbnail`]).
fn has_thumbnail(content: &serde_json::Value) -> bool {
    let Some(msgtype) = content["msgtype"].as_str() else { return false };
    let name = crate::routes::chat_media::content_name(content);
    let heic = crate::routes::files_chat::is_heic(content["info"]["mimetype"].as_str().unwrap_or_default(), &name);
    crate::routes::files_chat::list_thumbnail(msgtype, content, heic)
}

/// What a push shows of a message: its text, or for a file what it is
/// (with the caption, if any).
fn preview(shown: Option<&rooms::Shown>) -> Option<String> {
    let s = shown?;
    if s.kind != "media" {
        return s.body.clone();
    }
    let what = match s.msgtype.as_deref() {
        Some("m.image") => "Photo",
        Some("m.video") => "Video",
        Some("m.audio") => "Audio",
        _ => "File",
    };
    Some(match s.body.as_deref().filter(|b| !b.is_empty()) {
        Some(caption) => format!("{what}: {caption}"),
        None => what.to_string(),
    })
}

#[cfg(test)]
mod lifecycle_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rebuilds_back_off() {
        assert_eq!(rebuild_delay(1), Duration::from_secs(10));
        assert_eq!(rebuild_delay(2), Duration::from_secs(20));
        assert_eq!(rebuild_delay(30), MAX_BACKOFF);
    }

    #[test]
    fn viewing_a_room_expires() {
        let v = Viewing::default();
        let (a, b) = (<&RoomId>::try_from("!a:example.com").unwrap(), <&RoomId>::try_from("!b:example.com").unwrap());
        let t0 = Instant::now();
        v.set(a, true, t0);
        assert!(v.is_open(a, t0 + Duration::from_secs(10)));
        assert!(!v.is_open(b, t0));
        assert!(!v.is_open(a, t0 + VIEWING_TTL), "a window that stopped saying so");
        v.set(a, true, t0);
        v.set(a, false, t0 + Duration::from_secs(1));
        assert!(!v.is_open(a, t0 + Duration::from_secs(2)));
    }

    #[test]
    fn push_previews() {
        let shown = |c: serde_json::Value| rooms::message_shown(&c);
        assert_eq!(preview(shown(serde_json::json!({"msgtype": "m.text", "body": "hi"})).as_ref()).as_deref(), Some("hi"));
        assert_eq!(preview(shown(serde_json::json!({"msgtype": "m.image", "body": "IMG_1.jpg"})).as_ref()).as_deref(), Some("Photo"));
        let captioned = shown(serde_json::json!({"msgtype": "m.file", "body": "the report", "filename": "r.pdf"}));
        assert_eq!(preview(captioned.as_ref()).as_deref(), Some("File: the report"));
        assert_eq!(preview(None), None);
    }

    #[test]
    fn only_invites_the_server_has_joined_are_settled() {
        let a = <&RoomId>::try_from("!a:example.com").unwrap();
        let b = <&RoomId>::try_from("!b:example.com").unwrap();
        let joined: HashSet<OwnedRoomId> = [a.to_owned(), <&RoomId>::try_from("!c:example.com").unwrap().to_owned()].into();
        assert_eq!(stale_invites([a, b].into_iter(), &joined), vec![a]);
        assert!(stale_invites(std::iter::empty(), &joined).is_empty());
    }

    #[test]
    fn board_invites_are_checked_often_for_a_while_not_for_ever() {
        let room = |n: u32| OwnedRoomId::try_from(format!("!r{n}:example.com")).unwrap();
        let set = |ns: &[u32]| ns.iter().map(|n| room(*n)).collect::<HashSet<_>>();
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let mut p = InvitePace::default();
        assert_eq!(p.wait(&set(&[]), at(0)), STALE_INVITE_SWEEP);
        assert_eq!(p.wait(&set(&[1]), at(0)), BOARD_INVITE_SWEEP, "a new invite");
        assert_eq!(p.wait(&set(&[1]), at(299)), BOARD_INVITE_SWEEP);
        assert_eq!(p.wait(&set(&[1]), at(300)), STALE_INVITE_SWEEP, "the same set: seldom after the fast phase");
        // A stream of new invites (one a minute) gets one fast phase per gap, no more.
        let mut fast = 0;
        for m in 0..120u32 {
            if p.wait(&set(&[1, 100 + m]), at(301 + u64::from(m) * 60)) == BOARD_INVITE_SWEEP {
                fast += 1;
            }
        }
        assert!(fast <= 120 / 10 * 5 + 5, "{fast} fast checks");
        assert_eq!(p.wait(&set(&[]), at(100_000)), STALE_INVITE_SWEEP, "none open");
    }

    #[test]
    fn a_room_that_cannot_be_settled_backs_off() {
        assert_eq!(settle_backoff(1), SETTLE_BACKOFF);
        assert_eq!(settle_backoff(2), SETTLE_BACKOFF * 2);
        assert_eq!(settle_backoff(30), SETTLE_BACKOFF_MAX);
    }

    #[test]
    fn passwords_are_random_and_long() {
        let (a, b) = (random_password(), random_password());
        assert_ne!(a, b);
        assert_eq!(a.len(), 43);
    }
}
