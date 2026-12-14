use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use dashmap::DashMap;
use rand::RngCore;

use crate::auth::session_persist::{PersistedSession, SessionPersist};

pub type SessionId = String;
pub type BrowserId = String;
pub type AccountId = String;

pub type SessionState = AccountSession;

/// How a session was signed in, kept with it (and persisted): the admin
/// routes under RAVE_ADMIN_REQUIRE_2FA want a session that went through
/// two-step verification, not only an account that has it enrolled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthMethod {
    /// The password alone (also every session from before this was recorded).
    #[default]
    Password,
    /// The password and a code from the authenticator app.
    PasswordTotp,
    /// The password and a second-factor passkey.
    PasswordPasskey,
    /// A passwordless (PRF) passkey.
    Passkey,
}

impl AuthMethod {
    /// Whether the session went through two-step verification. A passwordless
    /// passkey counts only while passkey-only sign-in is on (otherwise the
    /// password alone opens the same account).
    pub fn is_two_step(self, passkey_only: bool) -> bool {
        match self {
            AuthMethod::Password => false,
            AuthMethod::PasswordTotp | AuthMethod::PasswordPasskey => true,
            AuthMethod::Passkey => passkey_only,
        }
    }
}

/// A mail server address, reused for both the IMAP and SMTP side of an
/// account's connection details.
#[derive(Debug, Clone)]
pub struct ServerEndpoint {
    pub host: String,
    pub port: u16,
    pub tls: bool,
}

#[derive(Debug, Clone)]
pub struct AccountSession {
    pub account_id: AccountId,
    pub email: String,
    #[allow(dead_code)]
    pub password: String,
    #[allow(dead_code)]
    pub user_hash: String,
    pub imap_host: String,
    pub imap_port: u16,
    pub imap_tls: bool,
    pub smtp_host: String,
    pub smtp_port: u16,
    pub smtp_tls: bool,
    pub last_accessed: Instant,
    pub timeout_override: Option<Duration>,
    /// AES-256-GCM key derived from the session token via HMAC-SHA256.
    /// Used to encrypt/decrypt IMAP folder names in API responses and requests.
    pub folder_key: [u8; 32],
    /// How the session was signed in (or last stepped up by a re-authentication).
    pub auth_method: AuthMethod,
}

/// The start of the account id of a session an AI agent's tool calls run as
/// (MCP, `crate::mcp`). A `:` never occurs in a signed-in session's id
/// (URL-safe base64).
pub const AGENT_ACCOUNT_PREFIX: &str = "mcp:";

impl AccountSession {
    /// Whether an AI agent acts through this session (an MCP tool call), not
    /// the user: such actions are not taken as the user's habits (#89).
    pub fn is_agent(&self) -> bool {
        self.account_id.starts_with(AGENT_ACCOUNT_PREFIX)
    }

    /// The IMAP server this session signed in to.
    pub fn imap_endpoint(&self) -> ServerEndpoint {
        ServerEndpoint { host: self.imap_host.clone(), port: self.imap_port, tls: self.imap_tls }
    }

    /// The SMTP server this session signed in with.
    pub fn smtp_endpoint(&self) -> ServerEndpoint {
        ServerEndpoint { host: self.smtp_host.clone(), port: self.smtp_port, tls: self.smtp_tls }
    }

    /// The session's IMAP login: always the server it signed in to, never
    /// the configured default, so its password goes nowhere else.
    pub fn imap_creds(&self) -> crate::imap::client::ImapCredentials {
        self.imap_endpoint().imap_login(&self.email, &self.password)
    }
}

/// Derives a 32-byte folder cipher key from the session token using HMAC-SHA256.
/// Domain separation via the `folder-ids` label prevents key confusion with
/// other derived secrets.
fn derive_folder_key(token: &str) -> [u8; 32] {
    use hmac::{KeyInit, Mac, SimpleHmac};
    use sha2::Sha256;
    let mut mac = SimpleHmac::<Sha256>::new_from_slice(token.as_bytes())
        .expect("HMAC accepts any key length");
    mac.update(b"folder-ids");
    let result = mac.finalize().into_bytes();
    let mut key = [0u8; 32];
    key.copy_from_slice(&result);
    key
}

/// A session of a mailbox, as listed under Settings → Security.
#[derive(Debug, Clone)]
pub struct LiveSession {
    /// Opaque id ([`SessionStore::public_id`]).
    pub id: String,
    pub account_id: String,
    /// Persisted file name (SESSION_PERSIST).
    pub file: Option<String>,
    /// Unix seconds.
    pub last_active: i64,
}

fn unix(t: std::time::SystemTime) -> i64 {
    t.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Thread-safe, in-memory session store backed by `DashMap`.
///
/// Shared across all Axum handlers via `Arc`. Sessions expire after
/// `timeout` of inactivity (sliding window).
///
/// Browser binding allows multiple accounts to be associated with a single
/// browser session, enabling account switching without re-authentication.
#[derive(Debug, Clone)]
pub struct SessionStore {
    sessions: Arc<DashMap<SessionId, AccountSession>>,
    browsers: Arc<DashMap<BrowserId, Vec<AccountId>>>,
    account_to_session: Arc<DashMap<AccountId, SessionId>>,
    account_to_browser: Arc<DashMap<AccountId, BrowserId>>,
    timeout: Duration,
    /// Encrypted on-disk copies of sessions (SESSION_PERSIST), see session_persist.rs.
    persist: Option<Arc<SessionPersist>>,
    /// When each persisted session's file was last touched (throttles disk writes).
    persist_touched: Arc<DashMap<SessionId, Instant>>,
}

/// Persisted sessions record activity on disk at most this often.
const PERSIST_TOUCH_INTERVAL: Duration = Duration::from_secs(300);

impl SessionStore {
    pub fn new(timeout: Duration) -> Self {
        Self {
            sessions: Arc::new(DashMap::new()),
            browsers: Arc::new(DashMap::new()),
            account_to_session: Arc::new(DashMap::new()),
            account_to_browser: Arc::new(DashMap::new()),
            timeout,
            persist: None,
            persist_touched: Arc::new(DashMap::new()),
        }
    }

    /// Whether sessions are persisted (restore attempts are pointless otherwise).
    pub fn persists(&self) -> bool {
        self.persist.is_some()
    }

    /// Keep encrypted copies of sessions on disk so they survive a restart.
    pub fn with_persistence(mut self, persist: SessionPersist) -> Self {
        persist.prune(self.timeout);
        self.persist = Some(Arc::new(persist));
        self
    }

    fn persist_save(&self, token: &str, browser_id: &str, s: &AccountSession) {
        if let Some(p) = &self.persist {
            p.save(
                token,
                &PersistedSession {
                    browser_id: browser_id.to_string(),
                    account_id: s.account_id.clone(),
                    email: s.email.clone(),
                    password: s.password.clone(),
                    user_hash: s.user_hash.clone(),
                    imap_host: s.imap_host.clone(),
                    imap_port: s.imap_port,
                    imap_tls: s.imap_tls,
                    smtp_host: s.smtp_host.clone(),
                    smtp_port: s.smtp_port,
                    smtp_tls: s.smtp_tls,
                    auth_method: s.auth_method,
                },
            );
            self.persist_touched.insert(token.to_string(), Instant::now());
        }
    }

    fn persist_delete(&self, token: &str) {
        if let Some(p) = &self.persist {
            p.delete(token);
            self.persist_touched.remove(token);
        }
    }

    /// Bring back a persisted session after a restart, when its browser presents
    /// the browser id and the session token (both from cookies). Returns true when
    /// the account is (now) in memory.
    #[cfg(test)]
    pub fn restore(&self, browser_id: &str, account_id: &str, token: &str) -> bool {
        self.restore_unless(browser_id, account_id, token, |_| false)
    }

    /// What was saved of a session that is not in memory (after a restart),
    /// if its browser and account match, without restoring it: so the caller
    /// can look things up (asynchronously) before deciding with
    /// [`Self::restore_unless`].
    pub fn peek_persisted(&self, browser_id: &str, account_id: &str, token: &str) -> Option<PersistedSession> {
        if self.account_to_session.contains_key(account_id) {
            return None;
        }
        let saved = self.persist.as_ref()?.load(token, self.timeout)?;
        (saved.browser_id == browser_id && saved.account_id == account_id).then_some(saved)
    }

    /// As `restore`, but a session `refused` (given what was saved of it) is
    /// deleted instead: a user disabled since it was saved, or one saved
    /// under another directory than sign-in would use now.
    pub fn restore_unless(
        &self,
        browser_id: &str,
        account_id: &str,
        token: &str,
        refused: impl Fn(&PersistedSession) -> bool,
    ) -> bool {
        if self.account_to_session.contains_key(account_id) {
            return true;
        }
        let Some(p) = &self.persist else { return false };
        let Some(saved) = p.load(token, self.timeout) else { return false };
        if saved.browser_id != browser_id || saved.account_id != account_id {
            return false;
        }
        if refused(&saved) {
            p.delete(token);
            tracing::info!("Persisted session not restored (user disabled, or not the data directory sign-in gives its login now)");
            return false;
        }

        let session = AccountSession {
            account_id: saved.account_id.clone(),
            email: saved.email,
            password: saved.password,
            user_hash: saved.user_hash,
            imap_host: saved.imap_host,
            imap_port: saved.imap_port,
            imap_tls: saved.imap_tls,
            smtp_host: saved.smtp_host,
            smtp_port: saved.smtp_port,
            smtp_tls: saved.smtp_tls,
            last_accessed: Instant::now(),
            timeout_override: None,
            folder_key: derive_folder_key(token),
            auth_method: saved.auth_method,
        };
        self.sessions.insert(token.to_string(), session);
        self.account_to_session.insert(account_id.to_string(), token.to_string());
        self.account_to_browser.insert(account_id.to_string(), browser_id.to_string());
        let mut accounts = self.browsers.entry(browser_id.to_string()).or_default();
        if !accounts.iter().any(|a| a == account_id) {
            accounts.push(account_id.to_string());
        }
        drop(accounts);
        p.touch(token);
        self.persist_touched.insert(token.to_string(), Instant::now());
        tracing::info!("Restored a persisted session");
        true
    }

    pub fn generate_token() -> SessionId {
        let mut bytes = [0u8; 32];
        rand::rng().fill_bytes(&mut bytes);
        URL_SAFE_NO_PAD.encode(bytes)
    }

    fn generate_id() -> String {
        let mut bytes = [0u8; 16];
        rand::rng().fill_bytes(&mut bytes);
        URL_SAFE_NO_PAD.encode(bytes)
    }

    pub fn create_browser(&self) -> BrowserId {
        let browser_id = Self::generate_id();
        self.browsers.insert(browser_id.clone(), Vec::new());
        browser_id
    }

    pub fn add_account_to_browser(
        &self,
        browser_id: &str,
        email: String,
        password: String,
        user_hash: String,
        imap: ServerEndpoint,
        smtp: ServerEndpoint,
    ) -> (SessionId, AccountId) {
        let ServerEndpoint { host: imap_host, port: imap_port, tls: imap_tls } = imap;
        let ServerEndpoint { host: smtp_host, port: smtp_port, tls: smtp_tls } = smtp;
        let token = Self::generate_token();
        let account_id = Self::generate_id();

        let session = AccountSession {
            account_id: account_id.clone(),
            email,
            password,
            user_hash,
            imap_host,
            imap_port,
            imap_tls,
            smtp_host,
            smtp_port,
            smtp_tls,
            last_accessed: Instant::now(),
            timeout_override: None,
            folder_key: derive_folder_key(&token),
            auth_method: AuthMethod::Password,
        };

        self.persist_save(&token, browser_id, &session);
        self.sessions.insert(token.clone(), session);
        self.account_to_session
            .insert(account_id.clone(), token.clone());
        self.account_to_browser
            .insert(account_id.clone(), browser_id.to_string());
        self.browsers
            .entry(browser_id.to_string())
            .or_default()
            .push(account_id.clone());

        (token, account_id)
    }

    /// Record how the session of `account_id` was signed in (or stepped up
    /// by a re-authentication), in memory and on disk.
    pub fn set_auth_method(&self, account_id: &str, method: AuthMethod) {
        let Some(session_id) = self.account_to_session.get(account_id).map(|s| s.value().clone()) else { return };
        let Some(mut session) = self.sessions.get_mut(&session_id) else { return };
        session.auth_method = method;
        let snapshot = session.clone();
        drop(session);
        if let Some(browser_id) = self.account_to_browser.get(account_id).map(|b| b.value().clone()) {
            self.persist_save(&session_id, &browser_id, &snapshot);
        }
    }

    /// How the session of `account_id` was signed in.
    #[cfg(test)]
    pub fn auth_method_of(&self, account_id: &str) -> Option<AuthMethod> {
        let session_id = self.account_to_session.get(account_id).map(|s| s.value().clone())?;
        self.sessions.get(&session_id).map(|s| s.auth_method)
    }

    pub fn get_browser_accounts(&self, browser_id: &str) -> Vec<AccountSession> {
        let account_ids = self
            .browsers
            .get(browser_id)
            .map(|entry| entry.clone())
            .unwrap_or_default();

        account_ids
            .into_iter()
            .filter_map(|account_id| {
                let session_id = self.account_to_session.get(&account_id)?;
                self.sessions.get(session_id.value()).map(|s| s.clone())
            })
            .collect()
    }

    /// Apply a mailbox password change: store `new_password` in the session
    /// of `account_id` and sign out every other session of the same mailbox
    /// (same `user_hash`), in any browser. Returns how many were signed out.
    pub fn rotate_password(&self, account_id: &str, user_hash: &str, new_password: &str) -> usize {
        // Collect first: removing while iterating a DashMap would deadlock.
        let others: Vec<AccountId> = self
            .sessions
            .iter()
            .filter(|s| s.user_hash == user_hash && s.account_id != account_id)
            .map(|s| s.account_id.clone())
            .collect();

        if let Some(session_id) = self.account_to_session.get(account_id).map(|s| s.value().clone())
            && let Some(mut session) = self.sessions.get_mut(&session_id)
        {
            session.password = new_password.to_string();
            let snapshot = session.clone();
            drop(session);
            if let Some(browser_id) = self.account_to_browser.get(account_id).map(|b| b.value().clone()) {
                self.persist_save(&session_id, &browser_id, &snapshot);
            }
        }

        others.iter().filter(|id| self.remove_account(id)).count()
    }

    /// The opaque id of the session with this token, for listing sessions:
    /// a hash, so the token (the cookie value) never leaves the server.
    pub fn public_id(token: &str) -> String {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        h.update(b"rav-session-id\n");
        h.update(token.as_bytes());
        h.finalize()[..16].iter().map(|b| format!("{b:02x}")).collect()
    }

    /// Name of the persisted file of the session with this token, when
    /// sessions are persisted.
    pub fn persisted_file(&self, token: &str) -> Option<String> {
        self.persist.as_ref().map(|_| SessionPersist::file_name(token))
    }

    /// The signed-in, unexpired sessions of a mailbox held in memory.
    pub fn user_sessions(&self, user_hash: &str) -> Vec<LiveSession> {
        let now = Instant::now();
        let wall = std::time::SystemTime::now();
        self.sessions
            .iter()
            .filter(|e| e.user_hash == user_hash)
            .filter(|e| now.duration_since(e.last_accessed) <= e.timeout_override.unwrap_or(self.timeout))
            .map(|e| LiveSession {
                id: Self::public_id(e.key()),
                account_id: e.account_id.clone(),
                file: self.persisted_file(e.key()),
                last_active: unix(wall - now.duration_since(e.last_accessed)),
            })
            .collect()
    }

    /// When a persisted session not (yet) in memory was last active, if it
    /// could still be restored.
    pub fn persisted_last_active(&self, file: &str) -> Option<i64> {
        self.persist.as_ref()?.last_active(file, self.timeout).map(unix)
    }

    /// Sign out the session with this public id, if it belongs to the mailbox
    /// and is in memory. Its persisted copy goes too. True if one was removed.
    pub fn revoke(&self, user_hash: &str, id: &str) -> bool {
        let account = self
            .sessions
            .iter()
            .find(|e| e.user_hash == user_hash && Self::public_id(e.key()) == id)
            .map(|e| e.account_id.clone());
        account.is_some_and(|a| self.remove_account(&a))
    }

    /// The logins of the mailbox's sessions held in memory.
    pub fn user_logins(&self, user_hash: &str) -> Vec<String> {
        let mut logins: Vec<String> =
            self.sessions.iter().filter(|s| s.user_hash == user_hash).map(|s| s.email.clone()).collect();
        logins.sort();
        logins.dedup();
        logins
    }

    /// Sign out every session of the mailbox held in memory (and their
    /// persisted copies). Returns how many. Persisted sessions not restored
    /// yet are not known here: see `crate::users::shutdown`.
    pub fn remove_user(&self, user_hash: &str) -> usize {
        // Collect first: removing while iterating a DashMap would deadlock.
        let accounts: Vec<AccountId> =
            self.sessions.iter().filter(|s| s.user_hash == user_hash).map(|s| s.account_id.clone()).collect();
        let removed = accounts.iter().filter(|a| self.remove_account(a)).count();
        // Sessions without an account entry (`insert`) go too.
        let before = self.sessions.len();
        self.sessions.retain(|_, s| s.user_hash != user_hash);
        removed + (before - self.sessions.len())
    }

    /// Delete a persisted session that is not in memory, by its file name.
    pub fn delete_persisted(&self, file: &str) {
        if let Some(p) = &self.persist {
            p.delete_named(file);
        }
    }

    /// Whether this account is still signed in (not signed out or revoked).
    pub fn account_signed_in(&self, account_id: &str) -> bool {
        self.account_to_session.contains_key(account_id)
    }

    /// Whether any session of this mailbox (in any browser) is still signed in.
    pub fn has_user_sessions(&self, user_hash: &str) -> bool {
        self.sessions.iter().any(|s| s.user_hash == user_hash)
    }

    /// Whether a browser id from a client (cookie or request body) has the
    /// shape of one this store hands out: 1–64 of `A-Z a-z 0-9 - _`. Anything
    /// else is ignored, so a client cannot store arbitrary text as a key or
    /// put it into the Set-Cookie header.
    pub fn valid_browser_id(id: &str) -> bool {
        (1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    }

    /// Sign out the least recently used sessions until at most `keep` are
    /// left (expired ones first). Returns how many went. For the public demo,
    /// whose sign-ins need no password.
    pub fn trim_to(&self, keep: usize) -> usize {
        self.purge_expired();
        let excess = self.sessions.len().saturating_sub(keep);
        if excess == 0 {
            return 0;
        }
        let mut by_age: Vec<(Instant, AccountId)> =
            self.sessions.iter().map(|e| (e.last_accessed, e.account_id.clone())).collect();
        by_age.sort_by_key(|(t, _)| *t);
        by_age.into_iter().take(excess).filter(|(_, a)| self.remove_account(a)).count()
    }

    pub fn browser_exists(&self, browser_id: &str) -> bool {
        self.browsers.contains_key(browser_id)
    }

    pub fn get_account_session(
        &self,
        browser_id: &str,
        account_id: &str,
        token: &str,
    ) -> Option<AccountSession> {
        let accounts = self.browsers.get(browser_id)?;
        if !accounts.contains(&account_id.to_string()) {
            return None;
        }
        drop(accounts);

        let session_id = self.account_to_session.get(account_id)?;
        if session_id.value() != token {
            return None;
        }
        drop(session_id);

        self.get(token)
    }

    pub fn remove_account(&self, account_id: &str) -> bool {
        if let Some((removed_account_id, session_id)) = self.account_to_session.remove(account_id) {
            // Remove from sessions; restore account_to_session on panic.
            if let Err(payload) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                self.sessions.remove(&session_id);
            })) {
                self.account_to_session
                    .insert(removed_account_id, session_id);
                std::panic::resume_unwind(payload);
            }
            self.persist_delete(&session_id);

            // Use reverse index for O(1) browser lookup instead of iterating.
            if let Some((_, browser_id)) = self.account_to_browser.remove(account_id)
                && let Some(mut entry) = self.browsers.get_mut(&browser_id)
                && let Some(pos) = entry.value().iter().position(|id| id == account_id)
            {
                entry.value_mut().remove(pos);
            }
            true
        } else {
            false
        }
    }

    pub fn remove_browser(&self, browser_id: &str) {
        if let Some((_, account_ids)) = self.browsers.remove(browser_id) {
            // Clean up each account. Individual failures are tolerated --
            // the browser entry is already gone, so the accounts become
            // unreachable via browser lookups. They will be reaped by
            // purge_expired or a subsequent remove_account call.
            for account_id in account_ids {
                self.account_to_browser.remove(&account_id);
                if let Some((_, session_id)) = self.account_to_session.remove(&account_id) {
                    self.sessions.remove(&session_id);
                    self.persist_delete(&session_id);
                }
            }
        }
    }

    #[allow(dead_code)]
    pub fn insert(
        &self,
        email: String,
        password: String,
        user_hash: String,
        timeout_override: Option<Duration>,
    ) -> SessionId {
        let token = Self::generate_token();
        let account_id = Self::generate_id();
        let state = AccountSession {
            account_id,
            email,
            password,
            user_hash,
            imap_host: String::new(),
            imap_port: 993,
            imap_tls: true,
            smtp_host: String::new(),
            smtp_port: 587,
            smtp_tls: true,
            last_accessed: Instant::now(),
            timeout_override,
            folder_key: derive_folder_key(&token),
            auth_method: AuthMethod::Password,
        };
        self.sessions.insert(token.clone(), state);
        token
    }

    pub fn get(&self, token: &str) -> Option<AccountSession> {
        let mut entry = self.sessions.get_mut(token)?;
        let now = Instant::now();
        let effective_timeout = entry.timeout_override.unwrap_or(self.timeout);
        if now.duration_since(entry.last_accessed) > effective_timeout {
            let account_id = entry.account_id.clone();
            drop(entry);
            self.sessions.remove(token);
            self.evict_account(&account_id);
            self.persist_delete(token);
            return None;
        }
        entry.last_accessed = now;
        let session = entry.clone();
        drop(entry);

        if let Some(p) = &self.persist {
            let due = self
                .persist_touched
                .get(token)
                .is_none_or(|t| now.duration_since(*t) > PERSIST_TOUCH_INTERVAL);
            if due {
                p.touch(token);
                self.persist_touched.insert(token.to_string(), now);
            }
        }
        Some(session)
    }

    #[allow(dead_code)]
    pub fn remove(&self, token: &str) -> bool {
        self.sessions.remove(token).is_some()
    }

    /// Remove an account's entries from `account_to_session` and `browsers`.
    /// If a browser's account list becomes empty, the browser entry is removed
    /// too -- keeping it would serve no purpose and would itself be a leak.
    fn evict_account(&self, account_id: &str) {
        self.account_to_session.remove(account_id);
        self.account_to_browser.remove(account_id);

        // We cannot predict which browser owns this account, so scan all.
        self.browsers.retain(|_, accounts| {
            accounts.retain(|id| id != account_id);
            // Keep the browser entry only if it still has accounts.
            !accounts.is_empty()
        });
    }

    pub fn purge_expired(&self) {
        let now = Instant::now();

        // Collect expired account IDs while retaining live sessions.
        let mut expired_accounts = Vec::new();
        let mut expired_tokens = Vec::new();
        self.sessions.retain(|token, state| {
            let effective_timeout = state.timeout_override.unwrap_or(self.timeout);
            let alive = now.duration_since(state.last_accessed) <= effective_timeout;
            if !alive {
                expired_accounts.push(state.account_id.clone());
                expired_tokens.push(token.clone());
            }
            alive
        });

        for account_id in &expired_accounts {
            self.evict_account(account_id);
        }
        for token in &expired_tokens {
            self.persist_delete(token);
        }
    }

    /// Verify internal consistency across all four maps. Returns a list of
    /// inconsistency descriptions. An empty vec means the store is consistent.
    /// Intended for testing and diagnostics.
    #[allow(dead_code)]
    pub fn check_consistency(&self) -> Vec<String> {
        let mut issues = Vec::new();

        // Every session's account_id should have a matching account_to_session entry.
        for entry in self.sessions.iter() {
            let token = entry.key();
            let account_id = &entry.value().account_id;
            match self.account_to_session.get(account_id) {
                Some(mapped_token) if mapped_token.value() == token => {}
                Some(mapped_token) => {
                    issues.push(format!(
                        "account_to_session[{account_id}] points to {} but session token is {token}",
                        mapped_token.value()
                    ));
                }
                None => {
                    issues.push(format!(
                        "session {token} references account {account_id} with no account_to_session entry"
                    ));
                }
            }
        }

        // Every account_to_session entry should point to an existing session.
        for entry in self.account_to_session.iter() {
            let account_id = entry.key();
            let session_id = entry.value();
            if !self.sessions.contains_key(session_id) {
                issues.push(format!(
                    "account_to_session[{account_id}] references missing session {session_id}"
                ));
            }
        }

        // Every account_id in a browser list should exist in account_to_session.
        for entry in self.browsers.iter() {
            let browser_id = entry.key();
            for account_id in entry.value().iter() {
                if !self.account_to_session.contains_key(account_id) {
                    issues.push(format!(
                        "browser {browser_id} references account {account_id} missing from account_to_session"
                    ));
                }
            }
        }

        // Every account_to_browser entry should reference a valid account and browser.
        for entry in self.account_to_browser.iter() {
            let account_id = entry.key();
            let browser_id = entry.value();
            if !self.account_to_session.contains_key(account_id) {
                issues.push(format!(
                    "account_to_browser[{account_id}] references account missing from account_to_session"
                ));
            }
            if !self.browsers.contains_key(browser_id) {
                issues.push(format!(
                    "account_to_browser[{account_id}] references missing browser {browser_id}"
                ));
            }
        }

        issues
    }

    #[allow(dead_code)]
    pub fn len(&self) -> usize {
        self.sessions.len()
    }

    #[allow(dead_code)]
    pub fn is_empty(&self) -> bool {
        self.sessions.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::thread;

    fn long_lived_store() -> SessionStore {
        SessionStore::new(Duration::from_secs(3600))
    }

    fn short_lived_store() -> SessionStore {
        SessionStore::new(Duration::from_millis(50))
    }

    fn create_test_session(email: &str, password: &str, user_hash: &str) -> AccountSession {
        AccountSession {
            account_id: SessionStore::generate_id(),
            email: email.to_string(),
            password: password.to_string(),
            user_hash: user_hash.to_string(),
            imap_host: "imap.test.com".to_string(),
            imap_port: 993,
            imap_tls: true,
            smtp_host: "smtp.test.com".to_string(),
            smtp_port: 587,
            smtp_tls: true,
            last_accessed: Instant::now(),
            timeout_override: None,
            folder_key: [0u8; 32],
            auth_method: AuthMethod::Password,
        }
    }

    #[test]
    fn generate_token_produces_unique_values() {
        let mut tokens = HashSet::new();
        for _ in 0..1000 {
            let t = SessionStore::generate_token();
            assert!(tokens.insert(t), "duplicate token generated");
        }
    }

    #[test]
    fn generate_token_length_is_correct() {
        let token = SessionStore::generate_token();
        assert_eq!(token.len(), 43);
    }

    #[test]
    fn generate_token_is_valid_base64url() {
        let token = SessionStore::generate_token();
        let decoded = URL_SAFE_NO_PAD.decode(&token);
        assert!(decoded.is_ok(), "token is not valid base64url");
        assert_eq!(decoded.unwrap().len(), 32);
    }

    #[test]
    fn generate_id_produces_22_chars() {
        let id = SessionStore::generate_id();
        assert_eq!(id.len(), 22);
    }

    #[test]
    fn create_browser_returns_valid_id() {
        let store = long_lived_store();
        let browser_id = store.create_browser();
        assert_eq!(browser_id.len(), 22);
        assert!(store.browsers.contains_key(&browser_id));
    }

    #[test]
    fn browser_ids_from_clients_are_checked() {
        let store = long_lived_store();
        assert!(SessionStore::valid_browser_id(&store.create_browser()), "our own ids pass");
        assert!(SessionStore::valid_browser_id("abc-DEF_123"));
        for bad in ["", "a b", "a;b", "a=b", "x\r\nSet-Cookie: y", "ö", &"a".repeat(65)] {
            assert!(!SessionStore::valid_browser_id(bad), "{bad:?}");
        }
    }

    #[test]
    fn trim_to_signs_out_the_least_recently_used() {
        let store = long_lived_store();
        let ep = || ServerEndpoint { host: "imap.example.com".into(), port: 993, tls: true };
        let mut tokens = Vec::new();
        for i in 0..5 {
            let b = store.create_browser();
            let (token, _) = store.add_account_to_browser(&b, format!("u{i}@example.com"), crate::test_support::FAKE_PASSWORD.into(), "hash".into(), ep(), ep());
            tokens.push(token);
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(store.trim_to(10), 0);
        assert_eq!(store.trim_to(3), 2);
        assert_eq!(store.len(), 3);
        assert!(store.get(&tokens[0]).is_none() && store.get(&tokens[1]).is_none());
        assert!(store.get(&tokens[4]).is_some());
        assert!(store.check_consistency().is_empty());
    }

    #[test]
    fn add_account_to_browser() {
        let store = long_lived_store();
        let browser_id = store.create_browser();

        let (token, account_id) = store.add_account_to_browser(&browser_id, "alice@example.com".into(), crate::test_support::FAKE_PASSWORD.into(), "hash123".into(), ServerEndpoint { host: "imap.example.com".into(), port: 993, tls: true }, ServerEndpoint { host: "smtp.example.com".into(), port: 587, tls: true });

        assert_eq!(token.len(), 43);
        assert_eq!(account_id.len(), 22);

        let accounts = store.get_browser_accounts(&browser_id);
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].email, "alice@example.com");
        assert_eq!(accounts[0].imap_host, "imap.example.com");

        let session = store.get(&token).expect("session should exist");
        assert_eq!(session.email, "alice@example.com");
    }

    #[test]
    fn get_account_session_validates_browser_binding() {
        let store = long_lived_store();
        let browser_id = store.create_browser();

        let (token, account_id) = store.add_account_to_browser(&browser_id, "user@example.com".into(), crate::test_support::FAKE_PASSWORD.into(), "hash".into(), ServerEndpoint { host: "imap.example.com".into(), port: 993, tls: true }, ServerEndpoint { host: "smtp.example.com".into(), port: 587, tls: true });

        let session = store
            .get_account_session(&browser_id, &account_id, &token)
            .expect("should return session");
        assert_eq!(session.email, "user@example.com");
    }

    #[test]
    fn get_account_session_rejects_wrong_browser() {
        let store = long_lived_store();
        let browser1 = store.create_browser();
        let browser2 = store.create_browser();

        let (token, account_id) = store.add_account_to_browser(&browser1, "user@example.com".into(), crate::test_support::FAKE_PASSWORD.into(), "hash".into(), ServerEndpoint { host: "imap.example.com".into(), port: 993, tls: true }, ServerEndpoint { host: "smtp.example.com".into(), port: 587, tls: true });

        assert!(
            store
                .get_account_session(&browser2, &account_id, &token)
                .is_none(),
            "should reject wrong browser"
        );
    }

    #[test]
    fn get_account_session_rejects_wrong_token() {
        let store = long_lived_store();
        let browser_id = store.create_browser();

        let (_, account_id) = store.add_account_to_browser(&browser_id, "user@example.com".into(), crate::test_support::FAKE_PASSWORD.into(), "hash".into(), ServerEndpoint { host: "imap.example.com".into(), port: 993, tls: true }, ServerEndpoint { host: "smtp.example.com".into(), port: 587, tls: true });

        let wrong_token = SessionStore::generate_token();
        assert!(
            store
                .get_account_session(&browser_id, &account_id, &wrong_token)
                .is_none(),
            "should reject wrong token"
        );
    }

    #[test]
    fn remove_account() {
        let store = long_lived_store();
        let browser_id = store.create_browser();

        let (token, account_id) = store.add_account_to_browser(&browser_id, "user@example.com".into(), crate::test_support::FAKE_PASSWORD.into(), "hash".into(), ServerEndpoint { host: "imap.example.com".into(), port: 993, tls: true }, ServerEndpoint { host: "smtp.example.com".into(), port: 587, tls: true });

        assert!(store.remove_account(&account_id));
        assert!(store.get(&token).is_none());
        assert!(store.get_browser_accounts(&browser_id).is_empty());
        assert!(!store.remove_account(&account_id));
    }

    #[test]
    fn remove_browser_clears_all_accounts() {
        let store = long_lived_store();
        let browser_id = store.create_browser();

        let (token1, account1) = store.add_account_to_browser(&browser_id, "user1@example.com".into(), crate::test_support::FAKE_PASSWORD.into(), "hash1".into(), ServerEndpoint { host: "imap.example.com".into(), port: 993, tls: true }, ServerEndpoint { host: "smtp.example.com".into(), port: 587, tls: true });
        let (token2, account2) = store.add_account_to_browser(&browser_id, "user2@example.com".into(), crate::test_support::FAKE_PASSWORD.into(), "hash2".into(), ServerEndpoint { host: "imap.example.com".into(), port: 993, tls: true }, ServerEndpoint { host: "smtp.example.com".into(), port: 587, tls: true });

        assert_eq!(store.get_browser_accounts(&browser_id).len(), 2);

        store.remove_browser(&browser_id);

        assert!(store.get(&token1).is_none());
        assert!(store.get(&token2).is_none());
        assert!(store.get_browser_accounts(&browser_id).is_empty());
        assert!(!store.account_to_session.contains_key(&account1));
        assert!(!store.account_to_session.contains_key(&account2));
    }

    #[test]
    fn expired_session_returns_none() {
        let store = short_lived_store();
        let browser_id = store.create_browser();

        let (token, account_id) = store.add_account_to_browser(&browser_id, "user@example.com".into(), crate::test_support::FAKE_PASSWORD.into(), "hash".into(), ServerEndpoint { host: "imap.example.com".into(), port: 993, tls: true }, ServerEndpoint { host: "smtp.example.com".into(), port: 587, tls: true });

        thread::sleep(Duration::from_millis(100));

        assert!(
            store.get(&token).is_none(),
            "expired session should not be returned"
        );
        assert!(
            store
                .get_account_session(&browser_id, &account_id, &token)
                .is_none(),
            "expired session via get_account_session should return none"
        );
    }

    #[test]
    fn multiple_accounts_per_browser() {
        let store = long_lived_store();
        let browser_id = store.create_browser();

        store.add_account_to_browser(&browser_id, "user1@example.com".into(), crate::test_support::FAKE_PASSWORD.into(), "hash1".into(), ServerEndpoint { host: "imap.example.com".into(), port: 993, tls: true }, ServerEndpoint { host: "smtp.example.com".into(), port: 587, tls: true });
        store.add_account_to_browser(&browser_id, "user2@example.com".into(), crate::test_support::FAKE_PASSWORD.into(), "hash2".into(), ServerEndpoint { host: "imap.example.com".into(), port: 993, tls: true }, ServerEndpoint { host: "smtp.example.com".into(), port: 587, tls: true });
        store.add_account_to_browser(&browser_id, "user3@example.com".into(), crate::test_support::FAKE_PASSWORD.into(), "hash3".into(), ServerEndpoint { host: "imap.example.com".into(), port: 993, tls: true }, ServerEndpoint { host: "smtp.example.com".into(), port: 587, tls: true });

        let accounts = store.get_browser_accounts(&browser_id);
        assert_eq!(accounts.len(), 3);

        let emails: HashSet<_> = accounts.iter().map(|a| a.email.as_str()).collect();
        assert!(emails.contains("user1@example.com"));
        assert!(emails.contains("user2@example.com"));
        assert!(emails.contains("user3@example.com"));
    }

    #[test]
    fn browsers_are_isolated() {
        let store = long_lived_store();
        let browser1 = store.create_browser();
        let browser2 = store.create_browser();

        store.add_account_to_browser(&browser1, "user1@example.com".into(), crate::test_support::FAKE_PASSWORD.into(), "hash".into(), ServerEndpoint { host: "imap.example.com".into(), port: 993, tls: true }, ServerEndpoint { host: "smtp.example.com".into(), port: 587, tls: true });
        store.add_account_to_browser(&browser2, "user2@example.com".into(), crate::test_support::FAKE_PASSWORD.into(), "hash".into(), ServerEndpoint { host: "imap.example.com".into(), port: 993, tls: true }, ServerEndpoint { host: "smtp.example.com".into(), port: 587, tls: true });

        let accounts1 = store.get_browser_accounts(&browser1);
        let accounts2 = store.get_browser_accounts(&browser2);

        assert_eq!(accounts1.len(), 1);
        assert_eq!(accounts2.len(), 1);
        assert_eq!(accounts1[0].email, "user1@example.com");
        assert_eq!(accounts2[0].email, "user2@example.com");

        store.remove_browser(&browser1);
        assert_eq!(store.get_browser_accounts(&browser2).len(), 1);
    }

    #[test]
    fn sliding_window_refreshes_expiry() {
        let store = SessionStore::new(Duration::from_millis(150));
        let browser_id = store.create_browser();

        let (token, _account_id) = store.add_account_to_browser(&browser_id, "user@example.com".into(), crate::test_support::FAKE_PASSWORD.into(), "hash".into(), ServerEndpoint { host: "imap.example.com".into(), port: 993, tls: true }, ServerEndpoint { host: "smtp.example.com".into(), port: 587, tls: true });

        thread::sleep(Duration::from_millis(80));
        assert!(store.get(&token).is_some());

        thread::sleep(Duration::from_millis(80));
        assert!(store.get(&token).is_some());
    }

    #[test]
    fn helper_creates_valid_session() {
        let session = create_test_session("test@example.com", crate::test_support::FAKE_PASSWORD, "hash");
        assert_eq!(session.email, "test@example.com");
        assert_eq!(session.imap_host, "imap.test.com");
        assert_eq!(session.imap_port, 993);
    }

    // --- Consistency tests ---

    fn add_test_account(store: &SessionStore, browser_id: &str, email: &str) -> (SessionId, AccountId) {
        store.add_account_to_browser(browser_id, email.into(), crate::test_support::FAKE_PASSWORD.into(), "hash".into(), ServerEndpoint { host: "imap.example.com".into(), port: 993, tls: true }, ServerEndpoint { host: "smtp.example.com".into(), port: 587, tls: true })
    }

    #[test]
    fn consistency_after_add_account() {
        let store = long_lived_store();
        let browser = store.create_browser();
        add_test_account(&store, &browser, "a@example.com");
        add_test_account(&store, &browser, "b@example.com");
        assert!(
            store.check_consistency().is_empty(),
            "store should be consistent after adding accounts"
        );
    }

    #[test]
    fn consistency_after_remove_account() {
        let store = long_lived_store();
        let browser = store.create_browser();
        let (_, aid1) = add_test_account(&store, &browser, "a@example.com");
        let (_, _aid2) = add_test_account(&store, &browser, "b@example.com");

        store.remove_account(&aid1);

        let issues = store.check_consistency();
        assert!(
            issues.is_empty(),
            "store should be consistent after remove_account, got: {issues:?}"
        );
        assert_eq!(store.get_browser_accounts(&browser).len(), 1);
    }

    #[test]
    fn consistency_after_remove_browser() {
        let store = long_lived_store();
        let browser = store.create_browser();
        add_test_account(&store, &browser, "a@example.com");
        add_test_account(&store, &browser, "b@example.com");

        store.remove_browser(&browser);

        let issues = store.check_consistency();
        assert!(
            issues.is_empty(),
            "store should be consistent after remove_browser, got: {issues:?}"
        );
        assert_eq!(store.sessions.len(), 0);
        assert_eq!(store.account_to_session.len(), 0);
    }

    #[test]
    fn consistency_after_purge_expired() {
        let store = short_lived_store();
        let browser = store.create_browser();
        add_test_account(&store, &browser, "a@example.com");
        add_test_account(&store, &browser, "b@example.com");

        thread::sleep(Duration::from_millis(100));
        store.purge_expired();

        let issues = store.check_consistency();
        assert!(
            issues.is_empty(),
            "store should be consistent after purge_expired, got: {issues:?}"
        );
        assert_eq!(store.sessions.len(), 0);
        assert_eq!(store.account_to_session.len(), 0);
        // Browser entry is removed when its account list becomes empty.
        assert!(!store.browser_exists(&browser));
    }

    #[test]
    fn purge_expired_respects_timeout_override() {
        let store = short_lived_store(); // 50ms default
        let browser = store.create_browser();

        // Add one account with a long timeout override
        let (token, account_id) = add_test_account(&store, &browser, "long@example.com");
        store.sessions.get_mut(&token).unwrap().timeout_override = Some(Duration::from_secs(3600));

        // Add one with default (short) timeout
        add_test_account(&store, &browser, "short@example.com");

        thread::sleep(Duration::from_millis(100));
        store.purge_expired();

        // The long-timeout session should survive.
        assert!(store.get(&token).is_some());
        assert!(store.account_to_session.contains_key(&account_id));
        assert_eq!(store.sessions.len(), 1);

        let issues = store.check_consistency();
        assert!(
            issues.is_empty(),
            "store should be consistent after selective purge, got: {issues:?}"
        );
    }

    #[test]
    fn consistency_empty_store() {
        let store = long_lived_store();
        assert!(store.check_consistency().is_empty());
    }

    #[test]
    fn consistency_mixed_operations() {
        let store = long_lived_store();
        let b1 = store.create_browser();
        let b2 = store.create_browser();

        let (_, a1) = add_test_account(&store, &b1, "a@example.com");
        add_test_account(&store, &b1, "b@example.com");
        add_test_account(&store, &b2, "c@example.com");

        store.remove_account(&a1);
        store.remove_browser(&b2);

        let issues = store.check_consistency();
        assert!(
            issues.is_empty(),
            "store should be consistent after mixed operations, got: {issues:?}"
        );
        // Only b@example.com should remain.
        assert_eq!(store.sessions.len(), 1);
        assert_eq!(store.account_to_session.len(), 1);
    }

    // --- Reverse index tests ---

    #[test]
    fn remove_account_uses_reverse_index() {
        let store = long_lived_store();

        // Create many browsers to demonstrate the O(1) lookup
        let mut other_browsers = Vec::new();
        for _ in 0..100 {
            let bid = store.create_browser();
            store.add_account_to_browser(&bid, "other@example.com".into(), crate::test_support::FAKE_PASSWORD.into(), "hash".into(), ServerEndpoint { host: "imap.example.com".into(), port: 993, tls: true }, ServerEndpoint { host: "smtp.example.com".into(), port: 587, tls: true });
            other_browsers.push(bid);
        }

        let target_browser = store.create_browser();
        let (token, account_id) = store.add_account_to_browser(&target_browser, "target@example.com".into(), crate::test_support::FAKE_PASSWORD.into(), "hash".into(), ServerEndpoint { host: "imap.example.com".into(), port: 993, tls: true }, ServerEndpoint { host: "smtp.example.com".into(), port: 587, tls: true });

        // Verify reverse index was populated
        assert!(store.account_to_browser.contains_key(&account_id));
        assert_eq!(
            store.account_to_browser.get(&account_id).unwrap().value(),
            &target_browser
        );

        // Remove the account -- uses O(1) reverse index, not O(n) iteration
        assert!(store.remove_account(&account_id));

        // Verify full cleanup
        assert!(store.get(&token).is_none());
        assert!(!store.account_to_session.contains_key(&account_id));
        assert!(!store.account_to_browser.contains_key(&account_id));
        assert!(store.get_browser_accounts(&target_browser).is_empty());

        // Other browsers are untouched
        for bid in &other_browsers {
            assert_eq!(store.get_browser_accounts(bid).len(), 1);
        }
    }

    #[test]
    fn remove_browser_cleans_up_reverse_index() {
        let store = long_lived_store();
        let browser_id = store.create_browser();

        let (_, account1) = store.add_account_to_browser(&browser_id, "user1@example.com".into(), crate::test_support::FAKE_PASSWORD.into(), "hash1".into(), ServerEndpoint { host: "imap.example.com".into(), port: 993, tls: true }, ServerEndpoint { host: "smtp.example.com".into(), port: 587, tls: true });
        let (_, account2) = store.add_account_to_browser(&browser_id, "user2@example.com".into(), crate::test_support::FAKE_PASSWORD.into(), "hash2".into(), ServerEndpoint { host: "imap.example.com".into(), port: 993, tls: true }, ServerEndpoint { host: "smtp.example.com".into(), port: 587, tls: true });

        assert!(store.account_to_browser.contains_key(&account1));
        assert!(store.account_to_browser.contains_key(&account2));

        store.remove_browser(&browser_id);

        assert!(!store.account_to_browser.contains_key(&account1));
        assert!(!store.account_to_browser.contains_key(&account2));
    }

    #[test]
    fn purge_expired_cleans_up_reverse_index() {
        let store = short_lived_store();
        let browser_id = store.create_browser();

        let (_, account_id) = store.add_account_to_browser(&browser_id, "user@example.com".into(), crate::test_support::FAKE_PASSWORD.into(), "hash".into(), ServerEndpoint { host: "imap.example.com".into(), port: 993, tls: true }, ServerEndpoint { host: "smtp.example.com".into(), port: 587, tls: true });

        assert!(store.account_to_browser.contains_key(&account_id));

        thread::sleep(Duration::from_millis(100));
        store.purge_expired();

        assert!(!store.account_to_browser.contains_key(&account_id));
        assert!(!store.account_to_session.contains_key(&account_id));
        assert!(store.get_browser_accounts(&browser_id).is_empty());
    }

    // --- Cascade eviction tests ---

    #[test]
    fn purge_expired_cascades_to_browsers_and_account_map() {
        let store = short_lived_store();
        let browser_id = store.create_browser();

        let (_token, account_id) = store.add_account_to_browser(&browser_id, "user@example.com".into(), crate::test_support::FAKE_PASSWORD.into(), "hash".into(), ServerEndpoint { host: "imap.example.com".into(), port: 993, tls: true }, ServerEndpoint { host: "smtp.example.com".into(), port: 587, tls: true });

        thread::sleep(Duration::from_millis(100));

        store.purge_expired();

        assert!(store.sessions.is_empty(), "session should be purged");
        assert!(
            !store.account_to_session.contains_key(&account_id),
            "account_to_session entry should be removed"
        );
        assert!(
            !store.browsers.contains_key(&browser_id),
            "empty browser entry should be removed"
        );
    }

    #[test]
    fn purge_expired_keeps_live_accounts_in_browser() {
        let store = SessionStore::new(Duration::from_millis(150));
        let browser_id = store.create_browser();

        // First account -- will expire.
        let (_token1, account1) = store.add_account_to_browser(&browser_id, "old@example.com".into(), crate::test_support::FAKE_PASSWORD.into(), "hash".into(), ServerEndpoint { host: "imap.example.com".into(), port: 993, tls: true }, ServerEndpoint { host: "smtp.example.com".into(), port: 587, tls: true });

        thread::sleep(Duration::from_millis(100));

        // Second account -- added later, still alive after sleep.
        let (_token2, account2) = store.add_account_to_browser(&browser_id, "new@example.com".into(), crate::test_support::FAKE_PASSWORD.into(), "hash".into(), ServerEndpoint { host: "imap.example.com".into(), port: 993, tls: true }, ServerEndpoint { host: "smtp.example.com".into(), port: 587, tls: true });

        thread::sleep(Duration::from_millis(60));

        store.purge_expired();

        assert_eq!(store.sessions.len(), 1, "only the live session should remain");
        assert!(
            !store.account_to_session.contains_key(&account1),
            "expired account mapping should be gone"
        );
        assert!(
            store.account_to_session.contains_key(&account2),
            "live account mapping should remain"
        );

        let browser_accounts = store.browsers.get(&browser_id).unwrap();
        assert_eq!(browser_accounts.len(), 1);
        assert_eq!(browser_accounts[0], account2);
    }

    #[test]
    fn lazy_eviction_on_get_cascades() {
        let store = short_lived_store();
        let browser_id = store.create_browser();

        let (token, account_id) = store.add_account_to_browser(&browser_id, "user@example.com".into(), crate::test_support::FAKE_PASSWORD.into(), "hash".into(), ServerEndpoint { host: "imap.example.com".into(), port: 993, tls: true }, ServerEndpoint { host: "smtp.example.com".into(), port: 587, tls: true });

        thread::sleep(Duration::from_millis(100));

        // Accessing the expired session should trigger cascade cleanup.
        assert!(store.get(&token).is_none());

        assert!(
            !store.account_to_session.contains_key(&account_id),
            "account_to_session should be cleaned up by lazy eviction"
        );
        assert!(
            !store.browsers.contains_key(&browser_id),
            "empty browser should be cleaned up by lazy eviction"
        );
    }

    #[test]
    fn lazy_eviction_on_get_account_session_cascades() {
        let store = short_lived_store();
        let browser_id = store.create_browser();

        let (token, account_id) = store.add_account_to_browser(&browser_id, "user@example.com".into(), crate::test_support::FAKE_PASSWORD.into(), "hash".into(), ServerEndpoint { host: "imap.example.com".into(), port: 993, tls: true }, ServerEndpoint { host: "smtp.example.com".into(), port: 587, tls: true });

        thread::sleep(Duration::from_millis(100));

        assert!(store.get_account_session(&browser_id, &account_id, &token).is_none());

        assert!(
            !store.account_to_session.contains_key(&account_id),
            "account_to_session should be cleaned up via get_account_session"
        );
    }

    #[test]
    fn rotate_password_updates_current_and_signs_out_other_sessions() {
        let store = long_lived_store();
        let imap = || ServerEndpoint { host: "imap.example.com".into(), port: 993, tls: true };
        let smtp = || ServerEndpoint { host: "smtp.example.com".into(), port: 587, tls: true };

        let laptop = store.create_browser();
        let phone = store.create_browser();
        let (token, account_id) = store.add_account_to_browser(&laptop, "user@example.com".into(), "old".into(), "hash".into(), imap(), smtp());
        let (phone_token, phone_account) = store.add_account_to_browser(&phone, "user@example.com".into(), "old".into(), "hash".into(), imap(), smtp());
        let (other_token, _) = store.add_account_to_browser(&laptop, "other@example.com".into(), "theirs".into(), "other-hash".into(), imap(), smtp());

        assert_eq!(store.rotate_password(&account_id, "hash", "new"), 1);

        assert_eq!(store.get(&token).unwrap().password, "new");
        assert!(store.get(&phone_token).is_none());
        assert!(store.get_account_session(&phone, &phone_account, &phone_token).is_none());
        assert_eq!(store.get(&other_token).unwrap().password, "theirs");
    }
}

#[cfg(test)]
mod persist_tests {
    use std::time::Duration;

    use super::{ServerEndpoint, SessionStore};
    use crate::auth::session_persist::SessionPersist;

    fn endpoint(host: &str) -> ServerEndpoint {
        ServerEndpoint { host: host.to_string(), port: 993, tls: true }
    }

    #[test]
    fn sessions_survive_a_restart_only_for_their_own_browser() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(Duration::from_secs(3600))
            .with_persistence(SessionPersist::new(dir.path()).unwrap());
        let browser = store.create_browser();
        let (token, account) = store.add_account_to_browser(
            &browser, "u@example.com".into(), "pw".into(), "hash".into(), endpoint("imap"), endpoint("smtp"),
        );

        // "Restart": a fresh store on the same directory.
        let restarted = SessionStore::new(Duration::from_secs(3600))
            .with_persistence(SessionPersist::new(dir.path()).unwrap());
        assert!(restarted.get_account_session(&browser, &account, &token).is_none());
        assert!(!restarted.restore("other-browser", &account, &token));
        assert!(!restarted.restore(&browser, &account, "wrong-token"));
        assert!(restarted.restore(&browser, &account, &token));

        let s = restarted.get_account_session(&browser, &account, &token).unwrap();
        assert_eq!(s.password, "pw");
        assert_eq!(restarted.get_browser_accounts(&browser).len(), 1);
        assert!(restarted.check_consistency().is_empty());

        // Signing out removes the file: a later restart cannot bring it back.
        assert!(restarted.remove_account(&account));
        let again = SessionStore::new(Duration::from_secs(3600))
            .with_persistence(SessionPersist::new(dir.path()).unwrap());
        assert!(!again.restore(&browser, &account, &token));
    }

    #[test]
    fn sessions_are_listed_per_mailbox_and_revoked_by_their_public_id() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(Duration::from_secs(3600))
            .with_persistence(SessionPersist::new(dir.path()).unwrap());
        let laptop = store.create_browser();
        let phone = store.create_browser();
        let (laptop_token, _) = store.add_account_to_browser(&laptop, "u@example.com".into(), "pw".into(), "hash".into(), endpoint("imap"), endpoint("smtp"));
        let (phone_token, phone_account) = store.add_account_to_browser(&phone, "u@example.com".into(), "pw".into(), "hash".into(), endpoint("imap"), endpoint("smtp"));
        let (other_token, _) = store.add_account_to_browser(&laptop, "o@example.com".into(), "pw".into(), "other".into(), endpoint("imap"), endpoint("smtp"));

        let listed = store.user_sessions("hash");
        assert_eq!(listed.len(), 2);
        for s in &listed {
            assert_ne!(s.id, laptop_token);
            assert_ne!(s.id, phone_token);
            assert!(s.file.is_some());
        }
        let phone_id = SessionStore::public_id(&phone_token);
        assert!(listed.iter().any(|s| s.id == phone_id));

        // Another mailbox cannot revoke it.
        assert!(!store.revoke("other", &phone_id));
        assert!(store.revoke("hash", &phone_id));
        assert!(store.get_account_session(&phone, &phone_account, &phone_token).is_none());
        assert!(!store.account_signed_in(&phone_account));
        // Gone from disk too: a restart cannot bring it back.
        let restarted = SessionStore::new(Duration::from_secs(3600))
            .with_persistence(SessionPersist::new(dir.path()).unwrap());
        assert!(!restarted.restore(&phone, &phone_account, &phone_token));
        assert!(store.get(&laptop_token).is_some());
        assert!(store.get(&other_token).is_some());
    }

    #[test]
    fn a_persisted_session_not_in_memory_can_be_deleted_by_file_name() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(Duration::from_secs(3600))
            .with_persistence(SessionPersist::new(dir.path()).unwrap());
        let browser = store.create_browser();
        let (token, account) = store.add_account_to_browser(&browser, "u@example.com".into(), "pw".into(), "hash".into(), endpoint("imap"), endpoint("smtp"));
        let file = store.persisted_file(&token).unwrap();

        let restarted = SessionStore::new(Duration::from_secs(3600))
            .with_persistence(SessionPersist::new(dir.path()).unwrap());
        assert!(restarted.user_sessions("hash").is_empty());
        assert!(restarted.persisted_last_active(&file).is_some());
        restarted.delete_persisted(&file);
        assert!(restarted.persisted_last_active(&file).is_none());
        assert!(!restarted.restore(&browser, &account, &token));
    }
}
