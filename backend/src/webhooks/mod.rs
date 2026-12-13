//! Outgoing webhooks: Rave POSTs a small signed JSON event to a URL the user
//! sets up (Settings → Webhooks) when new mail lands in the inbox (or other
//! folders the hook covers, [`folders`]) or a chat message arrives. A webhook
//! is the push channel; the content is fetched through MCP (`crate::mcp`) or
//! the API with the receiver's own token. The contract is in docs/webhooks.md.
//!
//! - Per user, at most [`MAX_PER_USER`] hooks, stored in the user's database
//!   (`db::webhooks`, V115). The URL and the signing secret are sealed
//!   ([`SecretBox`], key file `webhook.key`).
//! - Payloads carry metadata only (who, which folder or chat, when), never a
//!   body, a snippet, chat text or a file name.
//! - Delivery: a durable queue, one request in flight per hook in queue
//!   order, at most [`MAX_IN_FLIGHT`] server-wide; retries with backoff over
//!   about a day ([`BACKOFF_SECS`]); 410 Gone, or a day without success and
//!   [`DISABLE_AFTER_FAILURES`] failures in a row, turn the hook off.
//! - Signature: `X-Rave-Signature: sha256=<hex HMAC-SHA256(secret,
//!   "<X-Rave-Timestamp>.<body>")>`; receivers refuse a timestamp more than
//!   five minutes off and dedupe on the body's `id` ([`sign`]).
//! - Targets: public hosts over https; private ones only when the
//!   administrator lists them in `WEBHOOK_ALLOWED_PRIVATE_HOSTS` (same format
//!   and rules as `CALENDAR_ALLOWED_PRIVATE_HOSTS`, `calendar::http`).
//!   Redirects are never followed.
//! - Not in DEMO_MODE, nor with `WEBHOOKS_ENABLED=false`.
//! - Task events ([`tasks`]): the task store notes changes
//!   (`crate::tasks::hooks`); they go out in batches, with a cap per minute.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use base64::Engine;
use hmac::{KeyInit, Mac, SimpleHmac};
use rand::{Rng, RngCore};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::Sha256;
use tokio::sync::{Notify, Semaphore};

use crate::calendar::http::{PolicyResolver, PrivateHosts};
use crate::db;
use crate::secret_box::SecretBox;

pub const EVENT_MAIL: &str = "message.received";
pub const EVENT_CHAT: &str = "chat.message.received";
pub const EVENT_TEST: &str = "webhook.test";
pub const EVENT_TASK_CREATED: &str = "task.created";
pub const EVENT_TASK_UPDATED: &str = "task.updated";
pub const EVENT_TASK_COMPLETED: &str = "task.completed";
pub const EVENT_TASK_DELETED: &str = "task.deleted";
/// Sent instead of single task events in a storm, to every hook with a task event.
pub const EVENT_TASK_MANY: &str = "task.many_changed";
/// The task events a user can pick.
pub const TASK_EVENTS: &[&str] = &[EVENT_TASK_CREATED, EVENT_TASK_UPDATED, EVENT_TASK_COMPLETED, EVENT_TASK_DELETED];
/// The events a user can pick.
pub const EVENTS: &[&str] = &[EVENT_MAIL, EVENT_CHAT, EVENT_TASK_CREATED, EVENT_TASK_UPDATED, EVENT_TASK_COMPLETED, EVENT_TASK_DELETED];

pub const MAX_PER_USER: i64 = 5;
pub const MAX_NAME_CHARS: usize = 64;
pub const MAX_URL_LEN: usize = 2048;
/// Requests in flight server-wide.
pub const MAX_IN_FLIGHT: usize = 8;
/// More new inbox messages than this in one sync cycle are not announced
/// one by one (a bulk move back into the inbox, a first fetch of a backlog).
pub const MAX_BURST: usize = 100;
/// Delays before attempt 2, 3, … (seconds, ±20 %); after the last the event
/// is given up.
pub const BACKOFF_SECS: &[i64] = &[30, 120, 600, 1800, 3600, 3 * 3600, 6 * 3600, 12 * 3600];
/// Answers 4xx (other than 408, 425, 429) get this many attempts in all.
pub const CLIENT_ERROR_ATTEMPTS: i64 = 3;
/// A hook is turned off after this many failures in a row…
pub const DISABLE_AFTER_FAILURES: i64 = 10;
/// …when it has had no success for this long (seconds).
pub const DISABLE_AFTER_SECS: i64 = 24 * 3600;
/// After a new secret, the old one also signs (`X-Rave-Signature-Previous`) this long.
pub const ROTATION_GRACE_SECS: i64 = 24 * 3600;
/// One test send per hook in this time.
pub const TEST_EVERY: Duration = Duration::from_secs(5);
/// What receivers should accept between `X-Rave-Timestamp` and their clock.
pub const REPLAY_WINDOW_SECS: i64 = 300;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const TOTAL_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_RESPONSE_BYTES: usize = 4096;
const MAX_RETRY_AFTER_SECS: i64 = 3600;
const TICK: Duration = Duration::from_secs(2);
/// Subjects and names in payloads are cut to these many characters.
const MAX_SUBJECT_CHARS: usize = 300;
const MAX_NAME_FIELD_CHARS: usize = 100;

pub mod reasons {
    /// The receiver answered 410 Gone.
    pub const GONE: &str = "gone";
    /// No success for a day and repeated failures.
    pub const FAILING: &str = "failing";
    /// The user changed their password.
    pub const PASSWORD_CHANGED: &str = "password_changed";
    /// The agent token it belongs to was revoked or narrowed.
    pub const TOKEN_REVOKED: &str = "token_revoked";
    /// An administrator disabled or reset the account.
    pub const ACCOUNT_RESET: &str = "account_reset";
    /// Turned off by the user.
    pub const USER: &str = "user";
}

/// The scope an event needs (`auth::app_tokens`).
pub fn scope_of(event: &str) -> Option<&'static str> {
    match event {
        EVENT_MAIL => Some(crate::auth::app_tokens::SCOPE_MAIL_READ),
        // chat.read (`app_tokens::SCOPE_CHAT_READ` exists with the matrix feature only).
        EVENT_CHAT => Some("chat.read"),
        e if TASK_EVENTS.contains(&e) => Some(crate::auth::app_tokens::SCOPE_TASKS_READ),
        _ => None,
    }
}

/// The events (deduplicated, in [`EVENTS`] order) and their scopes as
/// space-separated lists, or what is wrong.
pub fn event_lists(events: &[String]) -> Result<(String, String), String> {
    if let Some(bad) = events.iter().find(|e| !EVENTS.contains(&e.as_str())) {
        return Err(format!("Unknown event: {bad}"));
    }
    let list: Vec<&str> = EVENTS.iter().copied().filter(|e| events.iter().any(|x| x == e)).collect();
    if list.is_empty() {
        return Err("Pick at least one event".into());
    }
    let mut scopes: Vec<&str> = list.iter().filter_map(|e| scope_of(e)).collect();
    scopes.dedup();
    Ok((list.join(" "), scopes.join(" ")))
}

/// Which chat messages a hook gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ChatFilter {
    /// What Rave would notify about.
    #[default]
    Notify,
    /// Direct chats, mentions of the user and replies to them (muted chats too).
    DirectOrMention,
    /// Every message from someone else, muted chats too.
    All,
}

impl ChatFilter {
    /// How much it lets through (widening needs re-authentication).
    fn rank(self) -> u8 {
        match self {
            ChatFilter::Notify => 0,
            ChatFilter::DirectOrMention => 1,
            ChatFilter::All => 2,
        }
    }
}

fn default_accounts() -> Vec<String> {
    vec!["main".into(), "external".into()]
}

/// A hook's options (`webhooks.options`, JSON).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookOptions {
    #[serde(default)]
    pub chat_filter: ChatFilter,
    /// `main` (Rave's own chat account) and/or `external` (the user's own Matrix account).
    #[serde(default = "default_accounts")]
    pub chat_accounts: Vec<String>,
    /// Task events carry the task's notes (off: never).
    #[serde(default)]
    pub task_notes: bool,
    /// Where the user opens Rave (`https://host/path/`): task events link
    /// to the task there. Set by the page; `None`: only the `#/…` path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_url: Option<String>,
    /// Which folders `message.received` covers ([`folders`]).
    #[serde(default)]
    pub mail_folders: MailFolders,
    /// The folders picked (IMAP names), with [`MailFolders::Picked`] only.
    #[serde(default)]
    pub mail_folder_list: Vec<String>,
}

impl Default for HookOptions {
    fn default() -> Self {
        HookOptions {
            chat_filter: ChatFilter::Notify,
            chat_accounts: default_accounts(),
            task_notes: false,
            app_url: None,
            mail_folders: MailFolders::Inbox,
            mail_folder_list: Vec::new(),
        }
    }
}

/// Which folders a hook's `message.received` covers (docs/webhooks.md).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MailFolders {
    /// The inbox only (as before #77).
    #[default]
    Inbox,
    /// The inbox and every other folder but Sent, Drafts, Trash, Spam and
    /// the like ([`folders::excluded_from_all`]).
    All,
    /// The folders in `mail_folder_list` (any folder, Sent and Spam too).
    Picked,
}

/// At most this many picked folders per hook.
pub const MAX_PICKED_FOLDERS: usize = 100;
/// Longest folder name kept.
const MAX_FOLDER_NAME: usize = 1000;

/// Longest `app_url` kept.
pub const MAX_APP_URL_LEN: usize = 512;

/// An address Rave is opened at, as links in task events start: http(s),
/// no query or fragment, ending in `/`. `None` when it is not one.
pub fn clean_app_url(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > MAX_APP_URL_LEN {
        return None;
    }
    let mut u = url::Url::parse(raw).ok()?;
    if !matches!(u.scheme(), "http" | "https") || u.host_str().is_none() || !u.username().is_empty() || u.password().is_some() {
        return None;
    }
    u.set_query(None);
    u.set_fragment(None);
    let mut s = u.to_string();
    if !s.ends_with('/') {
        s.push('/');
    }
    Some(s)
}

impl HookOptions {
    pub fn parse(raw: &str) -> Self {
        serde_json::from_str(raw).unwrap_or_default()
    }

    /// Checked and normalized (known accounts, in order).
    pub fn normalized(mut self) -> Result<Self, String> {
        if let Some(bad) = self.chat_accounts.iter().find(|a| *a != "main" && *a != "external") {
            return Err(format!("Unknown chat account: {bad}"));
        }
        self.chat_accounts = ["main", "external"].iter().filter(|a| self.chat_accounts.iter().any(|x| x == *a)).map(|a| a.to_string()).collect();
        self.app_url = match self.app_url.as_deref().map(str::trim).filter(|u| !u.is_empty()) {
            Some(u) => Some(clean_app_url(u).ok_or("Invalid app_url")?),
            None => None,
        };
        if self.mail_folders == MailFolders::Picked {
            let mut list: Vec<String> = Vec::new();
            for f in std::mem::take(&mut self.mail_folder_list) {
                // IMAP names are kept as they are; only the inbox's case is one.
                let f = if f.eq_ignore_ascii_case(folders::INBOX) { folders::INBOX.to_string() } else { f };
                if f.trim().is_empty() || f.len() > MAX_FOLDER_NAME {
                    return Err("Invalid folder name".into());
                }
                if !list.contains(&f) {
                    list.push(f);
                }
            }
            if list.is_empty() {
                return Err("Pick at least one folder".into());
            }
            if list.len() > MAX_PICKED_FOLDERS {
                return Err(format!("At most {MAX_PICKED_FOLDERS} folders"));
            }
            self.mail_folder_list = list;
        } else {
            self.mail_folder_list.clear();
        }
        Ok(self)
    }

    /// Whether `new` lets more through than `self`.
    pub fn widened_by(&self, new: &HookOptions) -> bool {
        new.chat_filter.rank() > self.chat_filter.rank() || new.chat_accounts.iter().any(|a| !self.chat_accounts.contains(a)) || (new.task_notes && !self.task_notes)
    }
}

// ---------------------------------------------------------------------------
// Signing
// ---------------------------------------------------------------------------

/// `sha256=<lowercase hex HMAC-SHA256(secret, "<timestamp>.<body>")>`: the
/// key is the secret string's UTF-8 bytes.
pub fn sign(secret: &str, timestamp: i64, body: &[u8]) -> String {
    let mut mac = SimpleHmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key length");
    mac.update(timestamp.to_string().as_bytes());
    mac.update(b".");
    mac.update(body);
    let tag = mac.finalize().into_bytes();
    let mut hex = String::with_capacity(7 + tag.len() * 2);
    hex.push_str("sha256=");
    for b in tag {
        hex.push_str(&format!("{b:02x}"));
    }
    hex
}

/// A new signing secret: `whsec_` and 32 random bytes, base64url.
pub fn new_secret() -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    format!("whsec_{}", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes))
}

fn random_base62(n: usize) -> String {
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut rng = rand::rng();
    (0..n).map(|_| CHARS[rng.random_range(0..CHARS.len())] as char).collect()
}

/// A new hook id (`wh_` and 10 base62).
pub fn new_hook_id() -> String {
    format!("wh_{}", random_base62(10))
}

/// An event id: 32 hex.
pub fn new_event_id() -> String {
    let mut bytes = [0u8; 16];
    rand::rng().fill_bytes(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The delay before the attempt after `attempts` failed ones, with ±20 %
/// jitter; `None`: give up.
pub fn backoff(attempts: i64) -> Option<i64> {
    let base = *BACKOFF_SECS.get(usize::try_from(attempts - 1).ok()?)?;
    let jitter = rand::rng().random_range(-0.2..=0.2);
    Some(((base as f64) * (1.0 + jitter)).round().max(1.0) as i64)
}

/// What an answer means for the event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Delivered,
    /// Try again (after `Retry-After` seconds when given).
    Retry(Option<i64>),
    /// A client error (4xx): a couple more attempts, then give up.
    ClientError,
    /// 410: turn the hook off.
    Gone,
}

/// The outcome of an HTTP status (with `Retry-After` in seconds when given).
pub fn outcome_of(status: u16, retry_after: Option<i64>) -> Outcome {
    match status {
        200..=299 => Outcome::Delivered,
        410 => Outcome::Gone,
        408 | 425 | 429 => Outcome::Retry(retry_after.map(|s| s.clamp(1, MAX_RETRY_AFTER_SECS))),
        500..=599 => Outcome::Retry(if status == 503 { retry_after.map(|s| s.clamp(1, MAX_RETRY_AFTER_SECS)) } else { None }),
        // 3xx (redirects are not followed) and other 4xx.
        _ => Outcome::ClientError,
    }
}

/// Whether a hook that just failed (with `streak` failures in a row,
/// counting this one) is to be turned off.
pub fn should_disable(streak: i64, last_success_at: Option<i64>, first_fail_at: i64, now: i64) -> bool {
    let since = last_success_at.map_or(first_fail_at, |s| s.max(first_fail_at));
    streak >= DISABLE_AFTER_FAILURES && now - since >= DISABLE_AFTER_SECS
}

fn clip(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

// ---------------------------------------------------------------------------
// Payloads
// ---------------------------------------------------------------------------

fn rfc3339(ts: i64) -> String {
    chrono::DateTime::from_timestamp(ts, 0).unwrap_or_default().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// A new message in the inbox or another folder a hook covers (metadata only).
pub struct MailMeta {
    /// The folder it arrived in (IMAP name).
    pub folder: String,
    pub uid: u32,
    pub uid_validity: u32,
    pub message_id: Option<String>,
    pub subject: String,
    pub from_name: String,
    pub from_address: String,
    pub date_epoch: i64,
    pub size: u32,
    pub has_attachments: bool,
    pub account: Option<String>,
    /// When it arrived on the server (INTERNALDATE), if known; not sent.
    pub arrived: Option<i64>,
}

/// Which of a batch of new inbox mail a hook gets, and the hook's baseline
/// after it (`Some` when it changes). Only mail newer than the baseline
/// (UIDVALIDITY, highest UID when the hook was created or turned on) counts:
/// hooks never fire for mail that was there before. An unknown baseline (the
/// inbox was not synced yet) is set by the folder's first load, which gives no
/// events; a new UIDVALIDITY (the folder was rebuilt) is a new baseline too.
pub fn mail_after_baseline(baseline: (u32, u32), first_load: bool, batch: &[MailMeta]) -> (Vec<usize>, Option<(u32, u32)>) {
    let Some(validity) = batch.iter().map(|m| m.uid_validity).find(|v| *v != 0).or(batch.first().map(|m| m.uid_validity)) else {
        return (Vec::new(), None);
    };
    let top = batch.iter().map(|m| m.uid).max().unwrap_or(0);
    let (base_validity, base_uid) = baseline;
    if base_validity == 0 && first_load {
        return (Vec::new(), Some((validity, top.max(base_uid))));
    }
    if base_validity != 0 && validity != 0 && validity != base_validity {
        return (Vec::new(), Some((validity, top)));
    }
    let picked: Vec<usize> = batch.iter().enumerate().filter(|(_, m)| m.uid > base_uid).map(|(i, _)| i).collect();
    let moved = (base_validity == 0 && validity != 0).then_some((validity, top.max(base_uid)));
    (picked, moved)
}

pub fn mail_payload(id: &str, sent_at: i64, login: &str, hook: &str, m: &MailMeta) -> Value {
    json!({
        "event": EVENT_MAIL,
        "id": id,
        "sent_at": rfc3339(sent_at),
        "login": login,
        "folder": m.folder,
        "uid": m.uid,
        "uid_validity": m.uid_validity,
        "message_id": m.message_id,
        "subject": clip(&m.subject, MAX_SUBJECT_CHARS),
        "from_name": clip(&m.from_name, MAX_NAME_FIELD_CHARS),
        "from_address": clip(&m.from_address, MAX_NAME_FIELD_CHARS * 3),
        "date_epoch": m.date_epoch,
        "size": m.size,
        "has_attachments": m.has_attachments,
        "account": m.account,
        "hook": hook,
    })
}

/// A new chat message from someone else (metadata only: never its text or
/// a file name).
#[derive(Debug, Clone, Default)]
pub struct ChatMeta {
    pub account: String,
    pub room: String,
    pub room_name: Option<String>,
    pub network: Option<String>,
    pub direct: bool,
    pub encrypted: bool,
    pub event_id: String,
    pub sender: String,
    pub sender_name: String,
    pub msgtype: String,
    pub has_attachment: bool,
    pub mention: bool,
    pub reply_to_own: bool,
    pub thread: Option<String>,
    pub reply_to: Option<String>,
    pub notify: bool,
    pub ts: u64,
}

impl ChatMeta {
    /// Whether a hook with `opts` gets it.
    pub fn passes(&self, opts: &HookOptions) -> bool {
        if !opts.chat_accounts.contains(&self.account) {
            return false;
        }
        match opts.chat_filter {
            ChatFilter::Notify => self.notify,
            ChatFilter::DirectOrMention => self.direct || self.mention || self.reply_to_own,
            ChatFilter::All => true,
        }
    }
}

pub fn chat_payload(id: &str, sent_at: i64, login: &str, hook: &str, c: &ChatMeta) -> Value {
    json!({
        "event": EVENT_CHAT,
        "id": id,
        "sent_at": rfc3339(sent_at),
        "login": login,
        "account": c.account,
        "room": c.room,
        "room_name": c.room_name.as_deref().map(|n| clip(n, MAX_NAME_FIELD_CHARS)),
        "network": c.network,
        "direct": c.direct,
        "encrypted": c.encrypted,
        "event_id": c.event_id,
        "sender": c.sender,
        "sender_name": clip(&c.sender_name, MAX_NAME_FIELD_CHARS),
        "msgtype": c.msgtype,
        "has_attachment": c.has_attachment,
        "mention": c.mention,
        "reply_to_own": c.reply_to_own,
        "thread": c.thread,
        "reply_to": c.reply_to,
        "notify": c.notify,
        "ts": c.ts,
        "hook": hook,
    })
}

pub fn test_payload(id: &str, sent_at: i64, login: &str, hook: &str) -> Value {
    json!({ "event": EVENT_TEST, "id": id, "sent_at": rfc3339(sent_at), "login": login, "hook": hook })
}

// ---------------------------------------------------------------------------
// HTTP
// ---------------------------------------------------------------------------

/// Why a URL is refused or a request failed (never the URL itself).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// bad_url | refused | http_not_allowed (calendar::http::codes)
    pub code: &'static str,
}

/// The guarded client for webhook targets.
pub struct WebhookHttp {
    client: reqwest::Client,
    policy: Arc<PrivateHosts>,
}

impl WebhookHttp {
    pub fn new(policy: PrivateHosts) -> Result<Self, String> {
        let policy = Arc::new(policy);
        let client = crate::net_guard::guarded_client()
            .dns_resolver(Arc::new(PolicyResolver::new(Arc::clone(&policy))))
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(TOTAL_TIMEOUT)
            .https_only(false)
            .min_tls_version(reqwest::tls::Version::TLS_1_2)
            .user_agent(concat!("Rave-Webhook/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| format!("webhook HTTP client: {e}"))?;
        Ok(WebhookHttp { client, policy })
    }

    /// Check a URL before it is stored or used: https to a public host, or a
    /// host listed in WEBHOOK_ALLOWED_PRIVATE_HOSTS (http allowed there); no
    /// credentials, at most [`MAX_URL_LEN`]. Names are checked again on
    /// every connect.
    pub fn check_url(&self, raw: &str) -> Result<url::Url, Refusal> {
        let raw = raw.trim();
        if raw.len() > MAX_URL_LEN {
            return Err(Refusal { code: crate::calendar::http::codes::BAD_URL });
        }
        let lower = raw.to_ascii_lowercase();
        if !(lower.starts_with("https://") || lower.starts_with("http://")) {
            return Err(Refusal { code: crate::calendar::http::codes::BAD_URL });
        }
        crate::calendar::http::check_url(&self.policy, raw).map_err(|f| Refusal { code: f.code })
    }

    pub fn allows_private(&self) -> bool {
        !self.policy.is_empty()
    }
}

/// `scheme://host[:port]` of a URL (its path or query may be a secret).
pub fn url_display(url: &url::Url) -> String {
    let host = url.host_str().unwrap_or_default();
    let host = if host.contains(':') && !host.starts_with('[') { format!("[{host}]") } else { host.to_string() };
    match url.port() {
        Some(p) => format!("{}://{host}:{p}", url.scheme()),
        None => format!("{}://{host}", url.scheme()),
    }
}

/// One request's result, as the log keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sent {
    pub status: Option<u16>,
    /// timeout | connect | refused_host | tls | redirect (with a status) | bad_url
    pub error: Option<String>,
    pub retry_after: Option<i64>,
    pub duration_ms: i64,
}

/// What a request carries besides the body.
pub struct Envelope<'a> {
    pub event_type: &'a str,
    pub delivery_id: &'a str,
    pub attempt: i64,
    pub secret: &'a str,
    pub previous_secret: Option<&'a str>,
}

impl WebhookHttp {
    pub async fn post(&self, url: &str, body: &[u8], env: &Envelope<'_>) -> Sent {
        let started = Instant::now();
        let elapsed = |s: Instant| i64::try_from(s.elapsed().as_millis()).unwrap_or(i64::MAX);
        let url = match self.check_url(url) {
            Ok(u) => u,
            Err(r) => {
                let error = if r.code == crate::calendar::http::codes::BAD_URL { "bad_url" } else { "refused_host" };
                return Sent { status: None, error: Some(error.into()), retry_after: None, duration_ms: elapsed(started) };
            }
        };
        let ts = chrono::Utc::now().timestamp();
        let mut req = self
            .client
            .post(url)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .header("X-Rave-Event", env.event_type)
            .header("X-Rave-Delivery", env.delivery_id)
            .header("X-Rave-Attempt", env.attempt.to_string())
            .header("X-Rave-Timestamp", ts.to_string())
            .header("X-Rave-Signature", sign(env.secret, ts, body));
        if let Some(prev) = env.previous_secret {
            req = req.header("X-Rave-Signature-Previous", sign(prev, ts, body));
        }
        let resp = match req.body(body.to_vec()).send().await {
            Ok(r) => r,
            Err(e) => return Sent { status: None, error: Some(classify(&e).into()), retry_after: None, duration_ms: elapsed(started) },
        };
        let status = resp.status().as_u16();
        let retry_after = resp
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<i64>().ok());
        // Read a little of the answer (so the connection can be reused) and discard it.
        let mut resp = resp;
        let mut read = 0usize;
        while read < MAX_RESPONSE_BYTES {
            match resp.chunk().await {
                Ok(Some(c)) => read += c.len(),
                _ => break,
            }
        }
        let error = (300..400).contains(&status).then(|| "redirect".to_string());
        Sent { status: Some(status), error, retry_after, duration_ms: elapsed(started) }
    }
}

fn classify(e: &reqwest::Error) -> &'static str {
    let chain = format!("{:?}", e.without_url_ref());
    if chain.contains(crate::calendar::http::REFUSED_MARK) {
        return "refused_host";
    }
    if e.is_timeout() {
        return "timeout";
    }
    if chain.contains("certificate") || chain.contains("Certificate") || chain.contains("tls") || chain.contains("Tls") {
        return "tls";
    }
    "connect"
}

trait WithoutUrlRef {
    fn without_url_ref(&self) -> String;
}

impl WithoutUrlRef for reqwest::Error {
    /// The error chain without the URL (it may hold a secret).
    fn without_url_ref(&self) -> String {
        let mut s = String::new();
        let mut cur: Option<&dyn std::error::Error> = std::error::Error::source(self);
        s.push_str(if self.is_timeout() { "timeout" } else { "request" });
        while let Some(e) = cur {
            s.push_str(": ");
            s.push_str(&e.to_string());
            cur = e.source();
        }
        s
    }
}

// ---------------------------------------------------------------------------
// The service
// ---------------------------------------------------------------------------

/// Which events a user has enabled hooks for (cached; refreshed on changes).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Wants {
    mail: bool,
    chat: bool,
}

pub struct Webhooks {
    http: WebhookHttp,
    urls: SecretBox,
    secrets: SecretBox,
    pool: Arc<db::pool::DbPoolManager>,
    server_db: Arc<db::server::ServerDb>,
    /// Users with queued events.
    pending: Mutex<HashSet<String>>,
    wants: Mutex<HashMap<String, Wants>>,
    /// (user, hook) with a request in flight.
    busy: Mutex<HashSet<(String, String)>>,
    tests: Mutex<HashMap<(String, String), Instant>>,
    wake: Notify,
    slots: Arc<Semaphore>,
    /// Users with task changes noted: (first, last) note, and whether this
    /// is the look again after a batch (a write may commit just after it).
    task_pending: Mutex<HashMap<String, (Instant, Instant, bool)>>,
    /// Task events per (user, hook) in the current minute.
    task_windows: Mutex<HashMap<(String, String), tasks::Window>>,
}

static GLOBAL: OnceLock<Arc<Webhooks>> = OnceLock::new();

/// The service, when webhooks are on.
pub fn global() -> Option<&'static Arc<Webhooks>> {
    GLOBAL.get()
}

/// Set up the service (not in demo mode or with WEBHOOKS_ENABLED=false) and
/// start the dispatcher.
pub async fn init(
    config: &crate::config::AppConfig,
    pool: Arc<db::pool::DbPoolManager>,
    server_db: Arc<db::server::ServerDb>,
) -> Result<(), String> {
    if config.demo.mode || !config.webhooks_enabled {
        return Ok(());
    }
    let policy = PrivateHosts::parse_for(&config.webhook_allowed_private_hosts, "WEBHOOK_ALLOWED_PRIVATE_HOSTS")?;
    if !policy.is_empty() {
        tracing::info!("Webhooks may reach the private hosts in WEBHOOK_ALLOWED_PRIVATE_HOSTS");
    }
    let key = crate::link_proxy::load_or_create_key_file(&config.data_dir, "webhook.key")?;
    let svc = Arc::new(Webhooks::new(WebhookHttp::new(policy)?, &key, pool, server_db));
    let _ = GLOBAL.set(Arc::clone(&svc));
    svc.start(&config.data_dir).await;
    Ok(())
}

/// The service for the router tests (`routes::tests::webhooks`): its own
/// data directory, private hosts on 127.0.0.1 allowed, no dispatcher.
#[cfg(test)]
pub fn install_for_tests() -> &'static Arc<Webhooks> {
    GLOBAL.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap().keep();
        let dir = dir.to_str().unwrap().to_string();
        let pool = Arc::new(db::pool::DbPoolManager::new(dir.clone(), 2, Duration::from_secs(600), 10));
        let server_db = Arc::new(db::server::ServerDb::open(&dir).unwrap());
        let policy = PrivateHosts::parse_for("127.0.0.1/32", "WEBHOOK_ALLOWED_PRIVATE_HOSTS").unwrap();
        Arc::new(Webhooks::new(WebhookHttp::new(policy).unwrap(), &[3u8; 32], pool, server_db))
    })
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn url_aad(user: &str, hook: &str) -> String {
    format!("webhook-url|{user}|{hook}")
}

fn secret_aad(user: &str, hook: &str) -> String {
    format!("webhook-secret|{user}|{hook}")
}

impl Webhooks {
    pub fn new(http: WebhookHttp, key: &[u8], pool: Arc<db::pool::DbPoolManager>, server_db: Arc<db::server::ServerDb>) -> Self {
        Webhooks {
            http,
            urls: SecretBox::derive(key, "webhook-url", false),
            secrets: SecretBox::derive(key, "webhook-secret", false),
            pool,
            server_db,
            pending: Mutex::new(HashSet::new()),
            wants: Mutex::new(HashMap::new()),
            busy: Mutex::new(HashSet::new()),
            tests: Mutex::new(HashMap::new()),
            wake: Notify::new(),
            slots: Arc::new(Semaphore::new(MAX_IN_FLIGHT)),
            task_pending: Mutex::new(HashMap::new()),
            task_windows: Mutex::new(HashMap::new()),
        }
    }

    pub fn http(&self) -> &WebhookHttp {
        &self.http
    }

    pub fn seal_url(&self, user: &str, hook: &str, url: &str) -> Vec<u8> {
        self.urls.seal(&url_aad(user, hook), url.as_bytes())
    }

    pub fn seal_secret(&self, user: &str, hook: &str, secret: &str) -> Vec<u8> {
        self.secrets.seal(&secret_aad(user, hook), secret.as_bytes())
    }

    fn open_url(&self, user: &str, hook: &str, sealed: &[u8]) -> Option<String> {
        self.urls.open(&url_aad(user, hook), sealed).and_then(|(p, _)| String::from_utf8(p).ok())
    }

    fn open_secret(&self, user: &str, hook: &str, sealed: &[u8]) -> Option<String> {
        self.secrets.open(&secret_aad(user, hook), sealed).and_then(|(p, _)| String::from_utf8(p).ok())
    }

    async fn start(self: &Arc<Self>, data_dir: &str) {
        for user in db::pool::users_with_db(data_dir) {
            let (queued, tasks) = db::pool::with_user_db(&self.pool, &user, |c| Ok((db::webhooks::has_queued(c), crate::tasks::hooks::has_changes(c))))
                .await
                .unwrap_or((false, false));
            if tasks {
                let at = Instant::now();
                self.task_pending.lock().unwrap().insert(user.clone(), (at, at, false));
            }
            if queued {
                self.pending.lock().unwrap().insert(user);
            }
        }
        let this = Arc::clone(self);
        tokio::spawn(async move {
            loop {
                let _ = tokio::time::timeout(TICK, this.wake.notified()).await;
                this.drain_tasks(false).await;
                this.dispatch().await;
            }
        });
    }

    /// The user's hooks changed: read what they want again.
    pub fn changed(&self, user: &str) {
        self.wants.lock().unwrap().remove(user);
        self.pending.lock().unwrap().insert(user.to_string());
        self.wake.notify_one();
        // Start (or stop) watching the mailbox now: the watch's own tick is a
        // minute, and mail in between would not give an event.
        if let Some(watch) = crate::realtime::background::global() {
            let watch = Arc::clone(watch);
            let user = user.to_string();
            tokio::spawn(async move { watch.recheck(&user).await });
        }
    }

    /// Forget a user (shut down: disabled, reset, deleted, moved).
    pub fn forget(&self, user: &str) {
        self.wants.lock().unwrap().remove(user);
        self.pending.lock().unwrap().remove(user);
        self.task_pending.lock().unwrap().remove(user);
        self.task_windows.lock().unwrap().retain(|(u, _), _| u != user);
    }

    async fn wants(&self, user: &str) -> Wants {
        if let Some(w) = self.wants.lock().unwrap().get(user) {
            return *w;
        }
        let w = db::pool::with_user_db(&self.pool, user, |c| {
            Ok(Wants { mail: db::webhooks::has_enabled_for(c, EVENT_MAIL), chat: db::webhooks::has_enabled_for(c, EVENT_CHAT) })
        })
        .await
        .unwrap_or_default();
        self.wants.lock().unwrap().insert(user.to_string(), w);
        w
    }

    /// Whether the user has an enabled hook for new mail (keeps their login
    /// watched, `realtime::background`).
    pub async fn wants_mail(&self, user: &str) -> bool {
        self.wants(user).await.mail
    }

    #[cfg_attr(not(feature = "matrix"), allow(dead_code))]
    pub async fn wants_chat(&self, user: &str) -> bool {
        self.wants(user).await.chat
    }

    /// New mail in the inbox, after Rave's filter rules (the survivors that
    /// notifications count as new mail): one event per message and hook
    /// that covers the inbox. Other folders: [`Webhooks::folder_mail_received`].
    /// `first_load`: the inbox had nothing cached before this batch.
    pub async fn mail_received(&self, user: &str, login: &str, messages: Vec<MailMeta>, first_load: bool) {
        if messages.is_empty() || !self.wants_mail(user).await {
            return;
        }
        let login = login.to_string();
        let res = db::pool::with_user_db(&self.pool, user, move |c| {
            let hooks: Vec<(db::webhooks::Hook, HookOptions)> = db::webhooks::enabled_for(c, EVENT_MAIL)?
                .into_iter()
                .map(|h| {
                    let o = HookOptions::parse(&h.options);
                    (h, o)
                })
                .filter(|(_, o)| o.covers_inbox())
                .collect();
            let at = now();
            // One event id per message, the same for every hook that gets it.
            let ids: Vec<String> = messages.iter().map(|_| new_event_id()).collect();
            let mut queued = 0usize;
            let mut bursts = Vec::new();
            for (h, opts) in &hooks {
                let (picked, moved) = mail_after_baseline(db::webhooks::mail_baseline(c, &h.id)?, first_load, &messages);
                if let Some(b) = moved {
                    db::webhooks::set_mail_baseline(c, &h.id, b)?;
                }
                if picked.len() > MAX_BURST {
                    db::webhooks::record_attempt(
                        c,
                        &h.id,
                        &db::webhooks::Attempt {
                            event_id: String::new(),
                            event_type: EVENT_MAIL.into(),
                            at,
                            attempt: 0,
                            status: None,
                            error: Some(format!("burst:{}", picked.len())),
                            duration_ms: 0,
                        },
                    )?;
                    bursts.push(picked.len());
                    continue;
                }
                for i in picked {
                    let m = &messages[i];
                    let dedupe = folders::dedupe_key(opts, m);
                    let body = mail_payload(&ids[i], at, &login, &h.id, m).to_string();
                    let delivery = new_event_id();
                    let e = db::webhooks::NewEvent {
                        hook_id: &h.id,
                        event_id: &ids[i],
                        delivery_id: &delivery,
                        event_type: EVENT_MAIL,
                        dedupe_key: &dedupe,
                        body: body.as_bytes(),
                        now: at,
                    };
                    if db::webhooks::enqueue(c, &e)? {
                        queued += 1;
                    }
                }
            }
            Ok((queued, bursts))
        })
        .await;
        match res {
            Ok((queued, bursts)) => {
                for n in bursts {
                    tracing::info!(messages = n, "Webhooks: too many new messages at once, not announced");
                }
                if queued > 0 {
                    self.pending.lock().unwrap().insert(user.to_string());
                    self.wake.notify_one();
                }
            }
            Err(e) => tracing::warn!(error = %e, "Webhooks: could not queue new mail"),
        }
    }

    /// A chat message from someone else: queued for each hook whose filter
    /// lets it through.
    #[cfg_attr(not(feature = "matrix"), allow(dead_code))]
    pub async fn chat_received(&self, user: &str, login: &str, meta: ChatMeta) {
        if !self.wants_chat(user).await {
            return;
        }
        let login = login.to_string();
        let res = db::pool::with_user_db(&self.pool, user, move |c| {
            let hooks = db::webhooks::enabled_for(c, EVENT_CHAT)?;
            let at = now();
            let id = new_event_id();
            let dedupe = format!("chat:{}:{}", meta.account, meta.event_id);
            let mut queued = 0;
            for h in hooks.iter().filter(|h| meta.passes(&HookOptions::parse(&h.options))) {
                let body = chat_payload(&id, at, &login, &h.id, &meta).to_string();
                let delivery = new_event_id();
                let e = db::webhooks::NewEvent {
                    hook_id: &h.id,
                    event_id: &id,
                    delivery_id: &delivery,
                    event_type: EVENT_CHAT,
                    dedupe_key: &dedupe,
                    body: body.as_bytes(),
                    now: at,
                };
                if db::webhooks::enqueue(c, &e)? {
                    queued += 1;
                }
            }
            Ok(queued)
        })
        .await;
        match res {
            Ok(0) => {}
            Ok(_) => {
                self.pending.lock().unwrap().insert(user.to_string());
                self.wake.notify_one();
            }
            Err(e) => tracing::warn!(error = %e, "Webhooks: could not queue a chat message"),
        }
    }

    /// Send `webhook.test` now (not queued); the attempt goes into the log.
    /// `Err` when sent less than [`TEST_EVERY`] ago or the hook is unknown.
    pub async fn send_test(&self, user: &str, login: &str, hook_id: &str) -> Result<Sent, String> {
        {
            let mut tests = self.tests.lock().unwrap();
            let key = (user.to_string(), hook_id.to_string());
            if tests.get(&key).is_some_and(|t| t.elapsed() < TEST_EVERY) {
                return Err("rate_limited".into());
            }
            tests.retain(|_, t| t.elapsed() < TEST_EVERY);
            tests.insert(key, Instant::now());
        }
        let id = hook_id.to_string();
        let hook = db::pool::with_user_db(&self.pool, user, move |c| db::webhooks::get(c, &id)).await?.ok_or("not_found")?;
        let (url, secret, previous) = self.unseal(user, &hook).ok_or("unreadable")?;
        let event_id = new_event_id();
        let body = test_payload(&event_id, now(), login, &hook.id).to_string();
        let delivery = new_event_id();
        let env = Envelope { event_type: EVENT_TEST, delivery_id: &delivery, attempt: 1, secret: &secret, previous_secret: previous.as_deref() };
        let sent = self.http.post(&url, body.as_bytes(), &env).await;
        let attempt = db::webhooks::Attempt {
            event_id,
            event_type: EVENT_TEST.into(),
            at: now(),
            attempt: 1,
            status: sent.status.map(i64::from),
            error: sent.error.clone(),
            duration_ms: sent.duration_ms,
        };
        let hid = hook.id.clone();
        let _ = db::pool::with_user_db(&self.pool, user, move |c| db::webhooks::record_attempt(c, &hid, &attempt)).await;
        Ok(sent)
    }

    /// The URL, the secret and (within the rotation grace) the previous secret.
    fn unseal(&self, user: &str, hook: &db::webhooks::Hook) -> Option<(String, String, Option<String>)> {
        let url = self.open_url(user, &hook.id, &hook.url_sealed)?;
        let secret = self.open_secret(user, &hook.id, &hook.secret_sealed)?;
        let previous = match (&hook.prev_secret_sealed, hook.prev_secret_until) {
            (Some(s), Some(until)) if until > now() => self.open_secret(user, &hook.id, s),
            _ => None,
        };
        Some((url, secret, previous))
    }

    async fn dispatch(self: &Arc<Self>) {
        let users: Vec<String> = self.pending.lock().unwrap().iter().cloned().collect();
        for user in users {
            let at = now();
            let heads = match db::pool::with_user_db(&self.pool, &user, move |c| {
                let heads = db::webhooks::heads(c, at)?;
                if heads.is_empty() {
                    db::webhooks::prune_events(c, at)?;
                }
                Ok(heads)
            })
            .await
            {
                Ok(h) => h,
                Err(e) => {
                    tracing::debug!(error = %e, "Webhooks: could not read the queue");
                    continue;
                }
            };
            if heads.is_empty() {
                self.pending.lock().unwrap().remove(&user);
                continue;
            }
            for ev in heads.into_iter().filter(|e| e.next_attempt_at <= at) {
                let key = (user.clone(), ev.hook_id.clone());
                if !self.busy.lock().unwrap().insert(key.clone()) {
                    continue;
                }
                let Ok(permit) = Arc::clone(&self.slots).try_acquire_owned() else {
                    self.busy.lock().unwrap().remove(&key);
                    return;
                };
                let this = Arc::clone(self);
                tokio::spawn(async move {
                    this.deliver(&key.0, ev).await;
                    this.busy.lock().unwrap().remove(&key);
                    drop(permit);
                    this.wake.notify_one();
                });
            }
        }
    }

    /// Whether the agent token a hook belongs to still exists and covers its scopes.
    async fn token_ok(&self, user: &str, hook: &db::webhooks::Hook) -> bool {
        let Some(token_id) = hook.token_id.clone() else { return true };
        let stored = db::server::with_server_db(&self.server_db, move |c| db::app_tokens::find(c, &token_id)).await;
        match stored {
            Ok(Some(t)) => t.user_hash == user && hook.scopes.split_whitespace().all(|s| t.scope.split_whitespace().any(|x| x == s)),
            Ok(None) => false,
            // A database hiccup is not a revocation.
            Err(_) => true,
        }
    }

    async fn deliver(&self, user: &str, ev: db::webhooks::QueuedEvent) {
        let hid = ev.hook_id.clone();
        let Ok(Some(hook)) = db::pool::with_user_db(&self.pool, user, move |c| db::webhooks::get(c, &hid)).await else {
            return;
        };
        if !hook.enabled {
            return;
        }
        if !self.token_ok(user, &hook).await {
            self.disable(user, &hook.id, reasons::TOKEN_REVOKED, &hook.name).await;
            return;
        }
        let Some((url, secret, previous)) = self.unseal(user, &hook) else {
            tracing::warn!(hook = %hook.id, "Webhooks: the hook's URL or secret cannot be opened (webhook.key changed?)");
            self.disable(user, &hook.id, reasons::FAILING, &hook.name).await;
            return;
        };
        let attempt = ev.attempts + 1;
        let env = Envelope {
            event_type: &ev.event_type,
            delivery_id: &ev.delivery_id,
            attempt,
            secret: &secret,
            previous_secret: previous.as_deref(),
        };
        let sent = self.http.post(&url, &ev.body, &env).await;
        let at = now();
        let outcome = match sent.status {
            Some(s) => outcome_of(s, sent.retry_after),
            None => Outcome::Retry(None),
        };
        tracing::info!(
            hook = %hook.id,
            host = %hook.url_display,
            event = %ev.event_type,
            attempt,
            status = sent.status,
            error = sent.error.as_deref().unwrap_or(""),
            ms = sent.duration_ms,
            "Webhook delivery"
        );
        let log = db::webhooks::Attempt {
            event_id: ev.event_id.clone(),
            event_type: ev.event_type.clone(),
            at,
            attempt,
            status: sent.status.map(i64::from),
            error: sent.error.clone(),
            duration_ms: sent.duration_ms,
        };
        let error_text = match (&sent.error, sent.status) {
            (Some(e), Some(s)) => format!("{e} ({s})"),
            (Some(e), None) => e.clone(),
            (None, Some(s)) => format!("HTTP {s}"),
            (None, None) => "error".into(),
        };
        let (event_row, client_errors) = (ev.id, ev.client_errors);
        let hook_id = hook.id.clone();
        let result = db::pool::with_user_db(&self.pool, user, move |c| {
            db::webhooks::record_attempt(c, &hook_id, &log)?;
            let Some(mut h) = db::webhooks::get(c, &hook_id)? else { return Ok(None) };
            h.last_attempt_at = Some(at);
            let mut disable = None;
            match outcome {
                Outcome::Delivered => {
                    db::webhooks::mark_delivered(c, event_row, attempt, at)?;
                    h.fail_streak = 0;
                    h.first_fail_at = None;
                    h.last_success_at = Some(at);
                    h.last_error = None;
                }
                failed => {
                    h.fail_streak += 1;
                    let first = *h.first_fail_at.get_or_insert(at);
                    h.last_error = Some(error_text);
                    match failed {
                        Outcome::Gone => {
                            db::webhooks::mark_failed(c, event_row, attempt, at)?;
                            disable = Some(reasons::GONE);
                        }
                        Outcome::ClientError if client_errors + 1 >= CLIENT_ERROR_ATTEMPTS => {
                            db::webhooks::mark_failed(c, event_row, attempt, at)?;
                        }
                        Outcome::ClientError | Outcome::Retry(_) => {
                            let ce = client_errors + i64::from(matches!(failed, Outcome::ClientError));
                            let after = match failed {
                                Outcome::Retry(Some(s)) => Some(s),
                                _ => backoff(attempt),
                            };
                            match after {
                                Some(delay) => db::webhooks::retry_at(c, event_row, attempt, ce, at + delay)?,
                                None => db::webhooks::mark_failed(c, event_row, attempt, at)?,
                            }
                        }
                        Outcome::Delivered => unreachable!(),
                    }
                    if disable.is_none() && should_disable(h.fail_streak, h.last_success_at, first, at) {
                        disable = Some(reasons::FAILING);
                    }
                }
            }
            if let Some(reason) = disable {
                h.enabled = false;
                h.disabled_reason = Some(reason.to_string());
            }
            h.updated_at = at;
            db::webhooks::save(c, &h)?;
            Ok(disable.map(|r| (r, h.name.clone())))
        })
        .await;
        match result {
            Ok(Some((reason, name))) => self.disabled(user, &hook.id, reason, &name).await,
            Ok(None) => {}
            Err(e) => tracing::warn!(error = %e, "Webhooks: could not store a delivery"),
        }
    }

    async fn disable(&self, user: &str, hook_id: &str, reason: &'static str, name: &str) {
        let id = hook_id.to_string();
        let r = db::pool::with_user_db(&self.pool, user, move |c| {
            let Some(mut h) = db::webhooks::get(c, &id)? else { return Ok(false) };
            h.enabled = false;
            h.disabled_reason = Some(reason.into());
            h.updated_at = now();
            db::webhooks::save(c, &h)
        })
        .await;
        if matches!(r, Ok(true)) {
            self.disabled(user, hook_id, reason, name).await;
        }
    }

    /// A hook was turned off by the dispatcher: say so in the log and to the
    /// user's devices.
    async fn disabled(&self, user: &str, hook_id: &str, reason: &str, name: &str) {
        tracing::warn!(hook = %hook_id, reason, "Webhook turned off");
        self.wants.lock().unwrap().remove(user);
        if let Some(push) = crate::web_push::global() {
            let body = match reason {
                reasons::GONE => "The receiver said it is gone (410).",
                reasons::TOKEN_REVOKED => "The agent token it belongs to was revoked.",
                _ => "Deliveries kept failing for a day.",
            };
            let title = format!("Webhook {name} was turned off");
            if let Err(e) = push.push_notice(user, &format!("rav-webhook-{hook_id}"), &title, body, "#/settings/webhooks").await {
                tracing::debug!(error = %e, "Webhooks: notice push failed");
            }
        }
    }

    /// Pause every hook of a user (password change; an administrator's reset).
    pub async fn pause_all(&self, user: &str, reason: &'static str) {
        let r = db::pool::with_user_db(&self.pool, user, move |c| db::webhooks::pause_all(c, reason, now())).await;
        match r {
            Ok(n) if n > 0 => tracing::info!(hooks = n, reason, "Webhooks paused"),
            Ok(_) => {}
            Err(e) => tracing::warn!(error = %e, "Webhooks: could not pause"),
        }
        self.wants.lock().unwrap().remove(user);
    }
}

pub mod folders;
pub mod tasks;
pub use folders::note_left;
pub use tasks::task_touched;

#[cfg(test)]
mod tests;
