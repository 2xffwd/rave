//! Other accounts: fetch mail from the user's other IMAP accounts (Gmail, a
//! work account, ...) into their mailbox here, like Gmail's "Check mail from
//! other accounts", and optionally clean old mail up at the source.
//!
//! - Each user manages their own accounts (Settings → Mail → Other accounts);
//!   the server admin can turn the feature off (`FETCH_ACCOUNTS_ENABLED`).
//!   Passwords (app passwords) and OAuth refresh tokens are stored AES-256-GCM
//!   encrypted with a key derived from `data_dir/fetch_account.key`, bound to
//!   the user and the account (`crate::secret_box`); OAuth states use another
//!   key derived from the same file. They are never sent back to the browser.
//! - Fetching runs in the server, also while no Rave window is open: one task
//!   per fetched remote folder (INBOX, optionally Spam) IDLEs there and checks
//!   at least every 5 minutes, reconnecting with backoff (see `worker`).
//! - What was fetched is kept in a ledger (account, remote folder and UID,
//!   Message-ID, size, time, delivery). A message whose Message-ID (or, without
//!   one, hash of Date+From+Subject+size) is in the ledger is not fetched
//!   again, which also covers a changed UIDVALIDITY (see `cycle`).
//! - A new account fetches only mail that arrives from then on, unless the
//!   user asks for the last N days too; those are skipped when the mailbox
//!   here already has them (by Message-ID).
//! - Delivery (see `deliver`): over LMTP when the server has `LMTP_HOST`
//!   (Dovecot then runs the user's Sieve script, quota and duplicate checks
//!   as for any incoming mail), else IMAP APPEND into INBOX / Junk with the
//!   original arrival time and flags, with the user's own login (the
//!   background login, or the open session's).
//! - Cleanup at the source (see `cleanup`) moves mail older than N days to
//!   the other account's trash, but only mail that is known to have reached
//!   this server (and never mail an import brought).
//! - Delete at the source too (see `mirror`, off by default): a fetched
//!   message deleted for good here (optionally: moved to the Trash) goes to
//!   the source's trash after the next fetch run, whatever its age.
//! - "Import the whole account" (see `import`, Gmail only) reads All Mail
//!   once, in the background, and APPENDs every message with its labels as
//!   tags, within a daily download budget.
//! - Its originals can then be removed at the source, a confirmed batch of
//!   folders at a time (see `source_cleanup`).

pub mod autoconfig;
pub mod cleanup;
pub mod cycle;
pub mod deliver;
#[cfg(test)]
pub mod fake;
pub mod gmail;
pub mod guard;
pub mod import;
pub mod import_imap;
#[cfg(test)]
mod import_imap_e2e;
#[cfg(test)]
mod import_imap_tests;
pub mod import_plan;
#[cfg(test)]
mod import_tests;
pub mod lmtp;
pub mod matching;
pub mod mirror;
pub mod oauth;
pub mod remote;
pub mod source;
pub mod source_cleanup;
#[cfg(test)]
mod source_cleanup_tests;
pub mod spam;
#[cfg(test)]
mod flow_tests;
pub mod worker;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use crate::secret_box::SecretBox;

use crate::config::AppConfig;
use crate::db;
use crate::db::fetch_accounts::FetchAccount;
use crate::imap::client::{ImapClient, ImapCredentials};
use remote::{RemoteConnector, RemoteLogin, Security};

/// Error codes of this feature (translated in the frontend, `errors.server`).
pub mod codes {
    /// The feature is turned off on this server.
    pub const DISABLED: &str = "FETCH_DISABLED";
    /// The other server rejected the username or password.
    pub const AUTH_FAILED: &str = "FETCH_AUTH_FAILED";
    /// The port is not one the admin allows; `detail` has it.
    pub const PORT_NOT_ALLOWED: &str = "FETCH_PORT_NOT_ALLOWED";
    /// The host is on a private network and the admin does not allow that.
    pub const HOST_NOT_ALLOWED: &str = "FETCH_HOST_NOT_ALLOWED";
    /// Unencrypted IMAP is only for test servers.
    pub const PLAIN_NOT_ALLOWED: &str = "FETCH_PLAIN_NOT_ALLOWED";
    /// STARTTLS was asked for but the server would not start TLS.
    pub const STARTTLS_FAILED: &str = "FETCH_STARTTLS_FAILED";
    /// The other server answered something unexpected; `detail` has it.
    pub const PROTOCOL: &str = "FETCH_PROTOCOL";
    /// The remote folder is missing.
    pub const FOLDER_MISSING: &str = "FETCH_FOLDER_MISSING";
    /// Delivering here failed (LMTP or APPEND); `detail` has why.
    pub const DELIVERY_FAILED: &str = "FETCH_DELIVERY_FAILED";
    /// The LMTP server refused the recipient or sender (`detail` has its
    /// reply): LMTP_RECIPIENT or the server's userdb is wrong.
    pub const RECIPIENT_REFUSED: &str = "FETCH_RECIPIENT_REFUSED";
    /// Without LMTP, fetched mail is appended with the user's login, which
    /// the server only has while they are signed in (or watched in the background).
    pub const NEEDS_LOGIN: &str = "FETCH_NEEDS_LOGIN";
    /// The user has as many accounts as FETCH_MAX_ACCOUNTS allows; `detail` has the limit.
    pub const TOO_MANY: &str = "FETCH_TOO_MANY_ACCOUNTS";
    /// The server or login of a saved account changed: its stored password
    /// is not sent anywhere else, it must be typed again.
    pub const PASSWORD_REQUIRED: &str = "FETCH_PASSWORD_REQUIRED";
    /// A required field is empty or out of range; `detail` names it.
    pub const INVALID: &str = "FETCH_INVALID";
    /// Importing the whole account is offered for Gmail only (X-GM-EXT-1).
    pub const IMPORT_NOT_GMAIL: &str = "FETCH_IMPORT_NOT_GMAIL";
    /// Gmail does not show All Mail over IMAP (Gmail's settings, Labels).
    pub const IMPORT_NO_ALL_MAIL: &str = "FETCH_IMPORT_NO_ALL_MAIL";
    /// Another account of the user is being imported (one at a time).
    pub const IMPORT_BUSY: &str = "FETCH_IMPORT_BUSY";
    /// The account is the login's own mailbox (MAIL_PROXY_USER): nothing is
    /// fetched, cleaned up or imported from it, as that would act on the very
    /// mail shown here.
    pub const OWN_MAILBOX: &str = "FETCH_OWN_MAILBOX";
    /// Imported mail of the account is being removed at the source already.
    pub const SOURCE_CLEANUP_BUSY: &str = "FETCH_SOURCE_CLEANUP_BUSY";
    /// Nothing in the folders chosen can be removed at the source.
    pub const SOURCE_CLEANUP_NOTHING: &str = "FETCH_SOURCE_CLEANUP_NOTHING";
    /// The imported mail changed since the preview (`detail`: how many now).
    pub const SOURCE_CLEANUP_CHANGED: &str = "FETCH_SOURCE_CLEANUP_CHANGED";
    /// The account has no trash folder: nothing is moved there (mail is never
    /// expunged outright at the source).
    pub const NO_TRASH: &str = "FETCH_NO_TRASH";
    /// The folder picked as the account's trash is gone at the source:
    /// nothing is moved until another is picked (or the server marks one).
    pub const TRASH_MISSING: &str = "FETCH_TRASH_MISSING";
    /// The folder given cannot be the account's trash (not listed, INBOX, or
    /// a folder of another special use), or the server marks one already.
    pub const TRASH_NOT_PICKABLE: &str = "FETCH_TRASH_NOT_PICKABLE";
    /// The other server offers neither MOVE nor UIDPLUS: moving there would
    /// need a plain EXPUNGE, which removes other messages too. Nothing is moved.
    pub const MOVE_UNSUPPORTED: &str = "FETCH_MOVE_UNSUPPORTED";
}

/// A failure with a code for the frontend and an English message.
#[derive(Debug, Clone, PartialEq)]
pub struct FetchError {
    pub code: &'static str,
    pub message: String,
    pub detail: Option<String>,
}

impl FetchError {
    pub fn new(code: &'static str, message: &str) -> Self {
        FetchError { code, message: message.to_string(), detail: None }
    }

    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub fn is_auth(&self) -> bool {
        self.code == codes::AUTH_FAILED
    }
}

impl std::fmt::Display for FetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.detail {
            Some(d) => write!(f, "{} ({d})", self.message),
            None => write!(f, "{}", self.message),
        }
    }
}

impl From<FetchError> for crate::error::AppError {
    fn from(e: FetchError) -> Self {
        let err = crate::error::AppError::BadRequest(e.to_string()).with_code(e.code);
        match e.detail {
            Some(d) => err.with_detail(d),
            None => err,
        }
    }
}

pub fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// Where fetched mail is delivered.
#[derive(Debug, Clone)]
pub struct LmtpTarget {
    pub host: String,
    pub port: u16,
    /// `{login}` / `{local}` template for the recipient.
    pub recipient: String,
}

impl LmtpTarget {
    pub fn from_config(config: &AppConfig) -> Option<Self> {
        let host = config.lmtp_host.clone().filter(|h| !h.trim().is_empty())?;
        Some(LmtpTarget { host, port: config.lmtp_port, recipient: config.lmtp_recipient.clone() })
    }

    /// The LMTP recipient for a user whose login here is `login`.
    pub fn recipient_for(&self, login: &str) -> String {
        let local = login.split('@').next().unwrap_or(login);
        self.recipient.replace("{login}", login).replace("{local}", local)
    }
}

type AccountLock = Arc<tokio::sync::Mutex<()>>;

/// The other-accounts feature of this server.
pub struct FetchService {
    /// Stored passwords and refresh tokens.
    secrets: SecretBox,
    /// OAuth sign-in states (they travel through the browser).
    pub(crate) states: SecretBox,
    /// Key of the import ids (`X-Rave-Import-Id:`, see `import_id`).
    import_key: Vec<u8>,
    pub db: Arc<db::pool::DbPoolManager>,
    pub connector: Arc<dyn RemoteConnector>,
    /// The local mail server (APPEND, Message-ID lookups).
    pub local_imap: Arc<dyn ImapClient>,
    pub lmtp: Option<LmtpTarget>,
    /// MAIL_PROXY_LOGIN (lower case): the mail server hands this login on to
    /// another IMAP server, so LMTP would deliver to a mailbox nobody reads
    /// any more; its fetched mail is stored with IMAP APPEND (through the
    /// proxy) instead.
    pub lmtp_skip: Option<String>,
    /// MAIL_PROXY_USER (lower case): with `lmtp_skip`, the other account that
    /// is the proxied login's own mailbox (see `is_own_mailbox`).
    pub proxy_user: Option<String>,
    pub allow_plain: bool,
    /// Larger messages are not fetched (FETCH_MAX_MESSAGE_MB).
    pub max_message_bytes: u32,
    /// FETCH_MAX_ACCOUNTS.
    pub max_accounts: u32,
    /// Message bodies downloaded at once, server-wide
    /// (FETCH_MAX_PARALLEL_DOWNLOADS): bounds the memory they take.
    pub downloads: Arc<tokio::sync::Semaphore>,
    /// Logins of open sessions, for APPEND when no background login is kept.
    session_logins: Mutex<HashMap<String, ImapCredentials>>,
    /// OAuth providers the admin set up (Google, Microsoft).
    pub oauth: Vec<oauth::Provider>,
    pub(crate) tokens: oauth::TokenCache,
    pub(crate) http: reqwest::Client,
    /// One fetch or cleanup per account at a time (the import takes it per message).
    account_locks: Mutex<HashMap<(String, i64), AccountLock>>,
    /// Bytes an import may download from one account in 24 hours
    /// (FETCH_IMPORT_DAILY_MB; Gmail allows about 2.5 GB a day).
    pub import_daily_bytes: u64,
    pub(crate) workers: worker::Workers,
}

static GLOBAL: OnceLock<Arc<FetchService>> = OnceLock::new();

/// The running service, when the feature is on.
pub fn global() -> Option<&'static Arc<FetchService>> {
    GLOBAL.get()
}

/// Set up the feature (unless `FETCH_ACCOUNTS_ENABLED=false`) and start the
/// background workers of users with accounts.
pub async fn init(
    config: &AppConfig,
    db: Arc<db::pool::DbPoolManager>,
    local_imap: Arc<dyn ImapClient>,
) -> Result<Option<Arc<FetchService>>, String> {
    if !config.fetch_accounts_enabled {
        tracing::info!("Other accounts off (FETCH_ACCOUNTS_ENABLED=false)");
        return Ok(None);
    }
    let key = crate::link_proxy::load_or_create_key_file(&config.data_dir, "fetch_account.key")?;
    let max_message_bytes = config.fetch_max_message_mb.clamp(1, 1024).saturating_mul(1024 * 1024);
    let connector = Arc::new(remote::RealConnector {
        policy: remote::NetPolicy::from_config(config),
        max_literal: max_message_bytes as u64 + (1 << 20),
    });
    let mut svc = FetchService::new(&key, db, connector, local_imap, LmtpTarget::from_config(config), config.fetch_allow_plain_imap);
    svc.oauth = oauth::providers(config);
    svc.lmtp_skip = Some(config.mail_proxy_login.trim().to_lowercase()).filter(|l| !l.is_empty());
    svc.proxy_user = Some(config.mail_proxy_user.trim().to_lowercase()).filter(|u| !u.is_empty());
    svc.max_message_bytes = max_message_bytes;
    svc.downloads = Arc::new(tokio::sync::Semaphore::new(config.fetch_max_parallel_downloads.max(1) as usize));
    svc.max_accounts = config.fetch_max_accounts;
    svc.import_daily_bytes = u64::from(config.fetch_import_daily_mb.max(1)) * 1024 * 1024;
    let svc = Arc::new(svc);
    if !svc.oauth.is_empty() {
        let ids: Vec<&str> = svc.oauth.iter().map(|p| p.id).collect();
        tracing::info!(providers = ?ids, "Other accounts: OAuth sign-in offered");
    }
    if config.fetch_allow_plain_imap {
        tracing::warn!("FETCH_ALLOW_PLAIN_IMAP is on: other accounts may use unencrypted IMAP (for testing only)");
    }
    match &svc.lmtp {
        Some(l) => tracing::info!(host = %l.host, port = l.port, "Other accounts: delivering over LMTP"),
        None => tracing::info!("Other accounts: delivering with IMAP APPEND (no LMTP_HOST)"),
    }
    if let (Some(login), Some(_)) = (&svc.lmtp_skip, &svc.lmtp) {
        tracing::info!(login = %login, "Other accounts: MAIL_PROXY_LOGIN's mail is stored with IMAP APPEND (its mailbox is behind a proxy)");
    }
    svc.switch_off_own_mailbox(config).await;
    // Secrets from before purpose keys: store them anew, then stop reading the old form.
    let (migrated, unreadable, failed) = svc.migrate_secrets(&config.data_dir).await;
    if failed == 0 {
        svc.secrets.retire_legacy();
    }
    tracing::info!(migrated, unreadable, failed, legacy_off = failed == 0, "Other accounts: stored secrets checked");
    let _ = GLOBAL.set(Arc::clone(&svc));
    worker::start(Arc::clone(&svc), &config.data_dir).await;
    Ok(Some(svc))
}

impl FetchService {
    pub fn new(
        key: &[u8],
        db: Arc<db::pool::DbPoolManager>,
        connector: Arc<dyn RemoteConnector>,
        local_imap: Arc<dyn ImapClient>,
        lmtp: Option<LmtpTarget>,
        allow_plain: bool,
    ) -> Self {
        FetchService {
            secrets: SecretBox::derive(key, "fetch-account-secret", true),
            states: SecretBox::derive(key, "fetch-oauth-state", false),
            import_key: import_imap::import_key(key),
            db,
            connector,
            local_imap,
            lmtp,
            lmtp_skip: None,
            proxy_user: None,
            allow_plain,
            max_message_bytes: 50 * 1024 * 1024,
            max_accounts: 10,
            downloads: Arc::new(tokio::sync::Semaphore::new(4)),
            session_logins: Mutex::new(HashMap::new()),
            oauth: Vec::new(),
            tokens: oauth::TokenCache::default(),
            http: oauth::http_client(),
            account_locks: Mutex::new(HashMap::new()),
            import_daily_bytes: import::DEFAULT_DAILY_BYTES,
            workers: worker::Workers::default(),
        }
    }

    fn aad(user_hash: &str, account_id: i64) -> String {
        format!("fetch-account|{user_hash}|{account_id}")
    }

    /// Seal an account's password or refresh token, bound to the user and account.
    pub fn seal_secret(&self, user_hash: &str, account_id: i64, plain: &[u8]) -> Vec<u8> {
        self.secrets.seal(&Self::aad(user_hash, account_id), plain)
    }

    /// A sealer for a user's accounts that can be moved into a database
    /// closure (for a new account, whose id is known only after the insert).
    pub fn sealer(&self, user_hash: &str) -> impl Fn(i64, &[u8]) -> Vec<u8> + Send + Sync + 'static {
        let (secrets, user) = (self.secrets.clone(), user_hash.to_string());
        move |id, plain| secrets.seal(&Self::aad(&user, id), plain)
    }

    /// The `X-Rave-Import-Id:` of a ledger key of a user's account (see
    /// `import_imap::import_id`).
    pub fn import_id(&self, user_hash: &str, account_id: i64, key: &str) -> String {
        import_imap::import_id(&self.import_key, user_hash, account_id, key)
    }

    /// Open an account's stored secret: the text, and whether it was stored in
    /// the old form (it is then stored again in the new one).
    pub fn open_secret(&self, user_hash: &str, account: &FetchAccount) -> Result<(String, bool), FetchError> {
        self.secrets
            .open(&Self::aad(user_hash, account.id), &account.password_enc)
            .and_then(|(p, legacy)| String::from_utf8(p).ok().map(|p| (p, legacy)))
            .ok_or_else(|| FetchError::new(codes::AUTH_FAILED, "The stored password cannot be read; enter it again"))
    }

    /// Store an account's secret anew, unless it was changed meanwhile
    /// (compare-and-set against the ciphertext it replaces).
    pub async fn store_secret(&self, user_hash: &str, account_id: i64, old: Vec<u8>, plain: &str) -> bool {
        let new = self.seal_secret(user_hash, account_id, plain.as_bytes());
        db::pool::with_user_db(&self.db, user_hash, move |c| db::fetch_accounts::replace_secret(c, account_id, &old, &new))
            .await
            .unwrap_or(false)
    }

    /// The login of a stored account (its password; OAuth: see `login_for`).
    async fn password_login(&self, user_hash: &str, account: &FetchAccount) -> Result<RemoteLogin, FetchError> {
        let (password, legacy) = self.open_secret(user_hash, account)?;
        if legacy {
            self.store_secret(user_hash, account.id, account.password_enc.clone(), &password).await;
        }
        Ok(RemoteLogin {
            host: account.host.clone(),
            port: account.port,
            security: Security::parse(&account.security).unwrap_or(Security::Tls),
            username: account.username.clone(),
            password,
            xoauth2: false,
        })
    }

    /// The login to use now (OAuth accounts get a fresh access token).
    pub async fn login_for(&self, user_hash: &str, account: &FetchAccount) -> Result<RemoteLogin, FetchError> {
        if account.auth == "password" {
            return self.password_login(user_hash, account).await;
        }
        let token = self.access_token(user_hash, account).await?;
        Ok(RemoteLogin {
            host: account.host.clone(),
            port: account.port,
            security: Security::parse(&account.security).unwrap_or(Security::Tls),
            username: account.username.clone(),
            password: token,
            xoauth2: true,
        })
    }

    /// Keep the login of an open session for APPEND (in memory only).
    pub fn note_session(&self, user_hash: &str, creds: ImapCredentials) {
        self.session_logins.lock().unwrap().insert(user_hash.to_string(), creds);
    }

    /// The user's own login for APPEND and lookups: the background login, else
    /// that of a session seen since the server started.
    pub fn local_login(&self, user_hash: &str) -> Option<ImapCredentials> {
        crate::realtime::background::global()
            .and_then(|w| w.creds(user_hash))
            .or_else(|| self.session_logins.lock().unwrap().get(user_hash).cloned())
    }

    /// LMTP for the user whose login here is `login`, unless that login is
    /// MAIL_PROXY_LOGIN (stored with APPEND then).
    pub fn lmtp_for(&self, login: &str) -> Option<&LmtpTarget> {
        let skipped = self.lmtp_skip.as_deref().is_some_and(|s| s == login.trim().to_lowercase());
        self.lmtp.as_ref().filter(|_| !skipped)
    }

    /// Whether the other account `username` of the user `local_login` is that
    /// user's own mailbox: MAIL_PROXY_LOGIN handed on to MAIL_PROXY_USER.
    /// Fetching it would copy every message into itself (APPEND goes through
    /// the proxy into the same mailbox); it can only send.
    pub fn is_own_mailbox(&self, local_login: &str, username: &str) -> bool {
        match (&self.lmtp_skip, &self.proxy_user) {
            (Some(login), Some(user)) => *login == local_login.trim().to_lowercase() && *user == username.trim().to_lowercase(),
            _ => false,
        }
    }

    /// At start: receiving off for MAIL_PROXY_LOGIN's other account that is
    /// its own mailbox (an account fetched into the local mailbox before the
    /// login was handed on). Sending and its addresses stay.
    async fn switch_off_own_mailbox(&self, config: &AppConfig) {
        let (Some(login), Some(user)) = (self.lmtp_skip.clone(), self.proxy_user.clone()) else {
            return;
        };
        let user_hash = config.user_hash(&login);
        if !std::path::Path::new(&config.data_dir).join(&user_hash).join("db.sqlite").exists() {
            return;
        }
        let now = now();
        let result = db::pool::with_user_db(&self.db, &user_hash, move |c| {
            c.execute(
                "UPDATE fetch_accounts SET enabled = 0, updated_at = ?3
                 WHERE enabled = 1 AND lower(trim(username)) = ?1 AND lower(trim(local_login)) = ?2",
                rusqlite::params![user, login, now],
            )
            .map_err(|e| e.to_string())
        })
        .await;
        match result {
            Ok(0) => {}
            Ok(n) => tracing::info!(accounts = n, "Other accounts: receiving switched off for the proxied login's own mailbox (MAIL_PROXY_USER)"),
            Err(e) => tracing::warn!(error = %e, "Other accounts: could not switch off receiving for the proxied login's own mailbox"),
        }
    }

    /// See `user_has_accounts`.
    pub async fn needs_login(&self, db: &db::pool::DbPoolManager, user_hash: &str) -> bool {
        if self.lmtp.is_some() && self.lmtp_skip.is_none() {
            return false;
        }
        let logins = db::pool::with_user_db(db, user_hash, |c| {
            if !db::fetch_accounts::has_enabled(c) {
                return Ok(Vec::new());
            }
            let mut st = c.prepare("SELECT DISTINCT local_login FROM fetch_accounts WHERE enabled = 1").map_err(|e| e.to_string())?;
            let rows = st.query_map([], |r| r.get::<_, String>(0)).map_err(|e| e.to_string())?;
            rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
        })
        .await
        .unwrap_or_default();
        logins.iter().any(|l| self.lmtp_for(l).is_none())
    }

    /// Drop the logins of users without a live session (signed out, or timed
    /// out: called after the session store's periodic purge).
    pub fn retain_sessions(&self, alive: impl Fn(&str) -> bool) {
        self.session_logins.lock().unwrap().retain(|user, _| alive(user));
    }

    /// Store every account secret still in the old form again in the new one
    /// (compare-and-set per row, so a concurrent change wins and an
    /// interrupted run is finished at the next start). Returns
    /// (re-sealed, unreadable, failed).
    pub async fn migrate_secrets(&self, data_dir: &str) -> (u32, u32, u32) {
        let (mut migrated, mut unreadable, mut failed) = (0, 0, 0);
        for user in db::pool::users_with_db(data_dir) {
            let accounts = match db::pool::with_user_db(&self.db, &user, db::fetch_accounts::list_accounts).await {
                Ok(a) => a,
                Err(_) => {
                    failed += 1;
                    continue;
                }
            };
            for a in accounts {
                match self.open_secret(&user, &a) {
                    Ok((plain, true)) => {
                        if self.store_secret(&user, a.id, a.password_enc.clone(), &plain).await {
                            migrated += 1;
                        } else {
                            failed += 1;
                        }
                    }
                    Ok((_, false)) => {}
                    Err(_) => unreadable += 1,
                }
            }
        }
        (migrated, unreadable, failed)
    }

    /// The user's last session here ended: drop the login kept from it.
    pub fn forget_session(&self, user_hash: &str) {
        self.session_logins.lock().unwrap().remove(user_hash);
    }

    /// Forget a session login the server rejected.
    pub fn session_rejected(&self, user_hash: &str, password: &str) {
        let mut logins = self.session_logins.lock().unwrap();
        if logins.get(user_hash).is_some_and(|c| c.password == password) {
            logins.remove(user_hash);
        }
    }

    pub fn account_lock(&self, user_hash: &str, id: i64) -> Arc<tokio::sync::Mutex<()>> {
        self.account_locks
            .lock()
            .unwrap()
            .entry((user_hash.to_string(), id))
            .or_default()
            .clone()
    }

    /// Fetch one account now (all its folders), waiting for a fetch already
    /// running. Records the outcome in the account's status.
    pub async fn fetch_now(&self, user_hash: &str, id: i64) -> Result<cycle::Report, FetchError> {
        let lock = self.account_lock(user_hash, id);
        let _one = lock.lock().await;
        let account = self.load_fetchable(user_hash, id).await?;
        let result = cycle::run_account(self, user_hash, &account).await;
        self.record(user_hash, id, result.as_ref().map(|_| ()).map_err(Clone::clone)).await;
        result
    }

    /// `load`, refusing the login's own mailbox (`is_own_mailbox`): for what
    /// reads or changes the account's mail (fetch, cleanup, import), which
    /// would act on the very mail it shows. Sending stays.
    pub async fn load_fetchable(&self, user_hash: &str, id: i64) -> Result<FetchAccount, FetchError> {
        let account = self.load(user_hash, id).await?;
        if self.is_own_mailbox(&account.local_login, &account.username) {
            return Err(FetchError::new(codes::OWN_MAILBOX, "This account is your mailbox itself: there is nothing to fetch, clean up or import"));
        }
        Ok(account)
    }

    pub async fn load(&self, user_hash: &str, id: i64) -> Result<FetchAccount, FetchError> {
        db::pool::with_user_db(&self.db, user_hash, move |c| db::fetch_accounts::get_account(c, id))
            .await
            .map_err(|e| FetchError::new(codes::PROTOCOL, &e))?
            .ok_or_else(|| FetchError::new(codes::INVALID, "No such account"))
    }

    /// Store how a fetch went.
    pub async fn record(&self, user_hash: &str, id: i64, result: Result<(), FetchError>) {
        let at = now();
        let saved = db::pool::with_user_db(&self.db, user_hash, move |c| match &result {
            Ok(()) => db::fetch_accounts::set_ok(c, id, at),
            Err(e) => db::fetch_accounts::set_error(c, id, e.code, &e.to_string(), at),
        })
        .await;
        if let Err(e) = saved {
            tracing::warn!(error = %e, "Other accounts: could not save the status");
        }
    }
}

/// Whether fetching needs the user's background login beyond the session
/// timeout: only when mail is appended with it (no LMTP) and the user has an
/// account to fetch from. Removing the last account (or signing out of the
/// last session) lets it go as usual.
pub async fn user_has_accounts(db: &db::pool::DbPoolManager, user_hash: &str) -> bool {
    match global() {
        Some(svc) => svc.needs_login(db, user_hash).await,
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Secrets are bound to the user and account; one stored before is
    /// still read, and stored again in the new form on first use.
    #[tokio::test]
    async fn secrets_are_bound_and_old_ones_upgraded() {
        use aes_gcm::aead::{Aead, KeyInit};
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_str().unwrap().to_string();
        crate::auth::user_data::provision_user_data(&dir, "ab12").unwrap();
        let db = Arc::new(db::pool::DbPoolManager::new(dir, 2, std::time::Duration::from_secs(60), 10));
        let svc = fake::service(Arc::clone(&db), fake::FakeRemote::new(), None);
        // The old form: nonce || ciphertext under the file key ([3; 32] in fake::service).
        let file = aes_gcm::Aes256Gcm::new(aes_gcm::Key::<aes_gcm::Aes256Gcm>::from_slice(&[3u8; 32]));
        let mut old = vec![9u8; 12];
        old.extend(file.encrypt(aes_gcm::Nonce::from_slice(&[9u8; 12]), &b"secret"[..]).unwrap());
        let old2 = old.clone();
        let id = db::pool::with_user_db(&db, "ab12", move |c| {
            c.execute(
                "INSERT INTO fetch_accounts (name, host, username, password_enc, created_at, updated_at) VALUES ('g', 'h', 'u', ?1, 1, 1)",
                [old2],
            )
            .map_err(|e| e.to_string())?;
            Ok(c.last_insert_rowid())
        })
        .await
        .unwrap();
        let account = svc.load("ab12", id).await.unwrap();
        assert_eq!(svc.login_for("ab12", &account).await.unwrap().password, "secret");
        let account = svc.load("ab12", id).await.unwrap();
        assert_ne!(account.password_enc, old, "stored again");
        assert_eq!(account.password_enc[0], 2);
        assert_eq!(svc.open_secret("ab12", &account).unwrap(), ("secret".to_string(), false));
        // Bound: another user's or account's row does not open it.
        let mut moved = account.clone();
        moved.id += 1;
        assert!(svc.open_secret("ab12", &moved).is_err());
        assert!(svc.open_secret("cd34", &account).is_err());
    }

    /// The startup migration re-seals old-form secrets (compare-and-set) and
    /// then retires the old form.
    #[tokio::test]
    async fn startup_migration_reseals_old_secrets() {
        use aes_gcm::aead::{Aead, KeyInit};
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_str().unwrap().to_string();
        crate::auth::user_data::provision_user_data(&dir, "ab12").unwrap();
        let db = Arc::new(db::pool::DbPoolManager::new(dir.clone(), 2, std::time::Duration::from_secs(60), 10));
        let svc = fake::service(Arc::clone(&db), fake::FakeRemote::new(), None);
        let file = aes_gcm::Aes256Gcm::new(aes_gcm::Key::<aes_gcm::Aes256Gcm>::from_slice(&[3u8; 32]));
        let mut old = vec![7u8; 12];
        old.extend(file.encrypt(aes_gcm::Nonce::from_slice(&[7u8; 12]), &b"secret"[..]).unwrap());
        let stored = old.clone();
        let id = db::pool::with_user_db(&db, "ab12", move |c| {
            c.execute(
                "INSERT INTO fetch_accounts (name, host, username, password_enc, created_at, updated_at) VALUES ('g', 'h', 'u', ?1, 1, 1)",
                [stored],
            )
            .map_err(|e| e.to_string())?;
            c.execute(
                "INSERT INTO fetch_accounts (name, host, username, password_enc, created_at, updated_at) VALUES ('x', 'h', 'u', x'0011', 1, 1)",
                [],
            )
            .map_err(|e| e.to_string())?;
            Ok(c.last_insert_rowid() - 1)
        })
        .await
        .unwrap();
        assert_eq!(svc.migrate_secrets(&dir).await, (1, 1, 0));
        let account = svc.load("ab12", id).await.unwrap();
        assert_eq!(svc.open_secret("ab12", &account).unwrap(), ("secret".to_string(), false));
        // Run again: nothing left to do.
        assert_eq!(svc.migrate_secrets(&dir).await, (0, 1, 0));
        svc.secrets.retire_legacy();
        let mut stale = account.clone();
        stale.password_enc = old;
        assert!(svc.open_secret("ab12", &stale).is_err(), "the old form is no longer read");
    }

    #[tokio::test]
    async fn logins_are_kept_only_as_long_as_needed() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_str().unwrap().to_string();
        crate::auth::user_data::provision_user_data(&dir, "ab12").unwrap();
        let db = Arc::new(db::pool::DbPoolManager::new(dir, 2, std::time::Duration::from_secs(60), 10));
        let creds = ImapCredentials { host: "h".into(), port: 993, tls: true, email: "a@h".into(), password: "pw".into() };
        let svc = fake::service(Arc::clone(&db), fake::FakeRemote::new(), None);
        svc.note_session("ab12", creds);
        assert!(svc.local_login("ab12").is_some());
        svc.forget_session("ab12");
        assert!(svc.local_login("ab12").is_none(), "gone with the last session");
        // A session that timed out: dropped after the session store's purge.
        svc.note_session("ab12", ImapCredentials { host: "h".into(), port: 993, tls: true, email: "a@h".into(), password: "pw".into() });
        svc.note_session("cd34", ImapCredentials { host: "h".into(), port: 993, tls: true, email: "b@h".into(), password: "pw".into() });
        svc.retain_sessions(|user| user == "cd34");
        assert!(svc.local_login("ab12").is_none());
        assert!(svc.local_login("cd34").is_some());

        assert!(!svc.needs_login(&db, "ab12").await, "no accounts");
        db::pool::with_user_db(&db, "ab12", |c| {
            c.execute(
                "INSERT INTO fetch_accounts (name, host, username, password_enc, created_at, updated_at) VALUES ('g', 'h', 'u', x'00', 1, 1)",
                [],
            )
            .map_err(|e| e.to_string())
        })
        .await
        .unwrap();
        assert!(svc.needs_login(&db, "ab12").await, "APPEND needs it");
        let with_lmtp = fake::service(Arc::clone(&db), fake::FakeRemote::new(), Some(LmtpTarget { host: "m".into(), port: 24, recipient: "{login}".into() }));
        assert!(!with_lmtp.needs_login(&db, "ab12").await, "LMTP does not");
    }

    /// MAIL_PROXY_LOGIN handed on to MAIL_PROXY_USER: the other account for
    /// that mailbox gets receiving switched off at start; others stay.
    #[tokio::test]
    async fn the_proxied_logins_own_mailbox_is_not_received_from() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_str().unwrap().to_string();
        let login = "anna@own.example";
        let user = crate::auth::user_data::hash_email(login);
        crate::auth::user_data::provision_user_data(&dir, &user).unwrap();
        let db = Arc::new(db::pool::DbPoolManager::new(dir.clone(), 2, std::time::Duration::from_secs(60), 10));
        db::pool::with_user_db(&db, &user, move |c| {
            c.execute_batch(
                "INSERT INTO fetch_accounts (id, name, host, username, password_enc, local_login, enabled, created_at, updated_at)
                     VALUES (1, 'Provider', 'imap.provider.example', ' Anna@Provider.example', x'00', 'anna@own.example', 1, 1, 1),
                            (2, 'Elsewhere', 'imap.elsewhere.example', 'anna@elsewhere.example', x'00', 'anna@own.example', 1, 1, 1);",
            )
            .map_err(|e| e.to_string())
        })
        .await
        .unwrap();
        let config: AppConfig = figment::Figment::new()
            .merge(("data_dir", dir.clone()))
            .merge(("imap_host", "127.0.0.1"))
            .merge(("mail_proxy_login", "Anna@own.example"))
            .merge(("mail_proxy_user", "anna@provider.example"))
            .extract()
            .unwrap();
        let remote = fake::FakeRemote::new();
        let mut svc = fake::service(Arc::clone(&db), remote.clone(), None);
        svc.lmtp_skip = Some("anna@own.example".into());
        svc.proxy_user = Some("anna@provider.example".into());
        assert!(svc.is_own_mailbox("Anna@own.example", "anna@PROVIDER.example "));
        assert!(!svc.is_own_mailbox("bob@own.example", "anna@provider.example"), "another login's account");
        assert!(!svc.is_own_mailbox(login, "anna@elsewhere.example"));
        svc.switch_off_own_mailbox(&config).await;
        let enabled = db::pool::with_user_db(&db, &user, |c| {
            let mut st = c.prepare("SELECT id, enabled FROM fetch_accounts ORDER BY id").map_err(|e| e.to_string())?;
            let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, bool>(1)?))).map_err(|e| e.to_string())?;
            rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
        })
        .await
        .unwrap();
        assert_eq!(enabled, vec![(1, false), (2, true)]);

        // Asked for directly, not through the switch: refused before anything
        // connects (a cleanup would move the mailbox's own older mail away).
        let svc = Arc::new(svc);
        assert_eq!(svc.fetch_now(&user, 1).await.unwrap_err().code, codes::OWN_MAILBOX);
        for execute in [false, true] {
            assert_eq!(svc.cleanup_now(&user, 1, Some(7), execute).await.unwrap_err().code, codes::OWN_MAILBOX);
        }
        assert_eq!(svc.import_start(&user, 1).await.unwrap_err().code, codes::OWN_MAILBOX);
        // Nor spam reporting: nothing of the mailbox's own mail is moved.
        let change = db::fetch_accounts::SpamChange { ledger_id: 1, account_id: 1, remote_folder: "INBOX".into(), message_id: "<m@x>".into(), to_spam: true };
        assert_eq!(svc.report_account(&user, 1, std::slice::from_ref(&change)).await.unwrap_err().code, codes::OWN_MAILBOX);
        assert!(remote.state.lock().unwrap().hosts.is_empty(), "nothing connected to the other server");
        assert_eq!(svc.load_fetchable(&user, 2).await.map(|a| a.id), Ok(2), "another account of the login");
        let job = db::pool::with_user_db(&db, &user, |c| db::fetch_import::get_job(c, 1)).await.unwrap();
        assert!(job.is_none(), "no import job");
    }

    #[test]
    fn lmtp_recipients() {
        let t = LmtpTarget { host: "mail".into(), port: 24, recipient: "{login}".into() };
        assert_eq!(t.recipient_for("hek@example.com"), "hek@example.com");
        let t = LmtpTarget { recipient: "{local}@example.com".into(), ..t };
        assert_eq!(t.recipient_for("hek"), "hek@example.com");
    }
}
