//! "Import the whole account": every message of the account, once, in the
//! background, alongside the ongoing fetch. This is Gmail's import; other
//! IMAP servers are imported folder by folder (`import_imap`, #97), with the
//! same ledger rules, budget, backoff and quiet marks.
//!
//! - Gmail (`X-GM-EXT-1`): All Mail (found by `\All`, its name is localised)
//!   holds every message once, whatever its labels; Spam and Trash are not in
//!   it. Without `\All` (hidden in Gmail's IMAP settings) the import stops
//!   with a clear error. A job started for the folders of another server
//!   (`kind` folders) that turns out to be Gmail uses All Mail too.
//! - Where a message goes and its tags: see `gmail`. Drafts are skipped and
//!   counted.
//! - Written here with IMAP APPEND and the user's own login (not LMTP: no
//!   Sieve, no vacation replies), with its flags, tags (as IMAP keywords,
//!   when the folders here take new ones: PERMANENTFLAGS `\*`) and its
//!   original arrival time. Nothing changes at the source: the folder is
//!   opened read-only (EXAMINE) and bodies are read with BODY.PEEK.
//! - Order: from the top of All Mail (UIDNEXT - 1 when it started,
//!   `top_uid`) down, newest first; then once upwards for what was filed
//!   above it during the run. Where it stands is saved after every message
//!   (`import_folders`), so a restart resumes there. A changed UIDVALIDITY
//!   starts the folder over; the ledger keeps that from importing anything twice.
//! - Not twice: the ledger is keyed on X-GM-MSGID (stable across labels and
//!   renames). A message is not imported when the user's fetching has it
//!   already (a delivered row of the ongoing fetch of any account, or of
//!   another account's import, by Message-ID), when the mailbox here has a
//!   copy (`matching`; mail from the user's own address must have its copy
//!   in Sent), or when the user deleted it here on purpose before (a
//!   deletion record). Each message is claimed (`pending`) under the
//!   account's lock, the one the INBOX fetch holds, so the two never deliver
//!   the same message. A crash between the claim and the result is settled
//!   by looking for the message's `X-GM-MSGID:` header in the folder it was
//!   going to.
//! - A message that cannot be read or stored (a FETCH that fails to parse,
//!   e.g. a label sent as a literal; a message the server here refuses) is
//!   tried a few times and then recorded as failed; the import goes on. A
//!   failing batch is split in halves until the one message is found; it is
//!   then read without X-GM-LABELS (its system labels found by SEARCH).
//! - Limits: Gmail allows about 2.5 GB of IMAP downloads a day per account
//!   (for all mail programs together) and locks the account for up to a day
//!   when that is exceeded. The bytes downloaded (import and ongoing fetch)
//!   are logged per account; the import waits when the last 24 hours reach
//!   the budget (FETCH_IMPORT_DAILY_MB, default 2 GB), and backs off for hours
//!   on Gmail's ALERT / THROTTLED / OVERQUOTA answers. OAuth sessions are
//!   renewed every 50 minutes (the access token's hour); a refresh token that
//!   no longer works is "sign in again".
//! - Quiet: imported mail is old mail. Each message is marked
//!   (`import_quiet`: by Message-ID before the APPEND, by its UID after) so
//!   the sync sends no new-mail notification or push for it, runs no Rave
//!   rules or vacation reply on it, and does not take it for an invitation;
//!   realtime events for imported batches are throttled. While the deep
//!   indexer has a large backlog the import waits for it.
//! - One import per user at a time; Stop keeps what was imported and Start
//!   resumes. The counts shown come from the ledger.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};

use super::gmail::{self, Place, CATEGORIES};
use super::matching::{local_copies, own_addresses, same_message};
use super::remote::{uid_set, GmailMeta, RemoteSession, Selected};
use super::{codes, FetchError, FetchService};
use crate::db;
use crate::db::fetch_accounts::{FetchAccount, LocalCopy};
use crate::db::fetch_import::{self as fi, result, state, FolderPos, ImportEntry};
use crate::imap::client::ImapCredentials;

/// FETCH_IMPORT_DAILY_MB's default: 2 GB in 24 hours.
pub const DEFAULT_DAILY_BYTES: u64 = 2048 * 1024 * 1024;
pub(super) const DAY: i64 = 86_400;
/// Messages whose headers are read at once.
pub const BATCH: usize = 200;
/// UIDs one search covers.
pub(super) const WINDOW: u32 = 5000;
/// Tries of one message before it is recorded as failed.
pub const MAX_TRIES: u32 = 3;
/// OAuth access tokens last an hour: a new session before that.
pub const OAUTH_RECONNECT: i64 = 50 * 60;
/// Gmail's lockout lasts hours: wait 1 hour, doubling up to 12.
pub const LOCKOUT_FIRST: i64 = 3600;
const LOCKOUT_MAX: i64 = 12 * 3600;
/// Other failures: 1 minute, doubling up to 30.
pub const BACKOFF_FIRST: i64 = 60;
const BACKOFF_MAX: i64 = 30 * 60;
/// Other servers' throttling and connection limits: 5 minutes, doubling up to 2 hours.
pub const THROTTLE_FIRST: i64 = 5 * 60;
const THROTTLE_MAX: i64 = 2 * 3600;
const SIGN_IN_RETRY: i64 = 30 * 60;
const LOGIN_RETRY: i64 = 5 * 60;
/// Unindexed messages here above which the import waits for the indexer.
pub const INDEX_BACKLOG: u32 = 5000;
pub(super) const INDEX_WAIT: i64 = 120;
/// Waits for the indexer before going on anyway (one batch), so an indexer
/// that never catches up does not stop the import.
pub(super) const INDEX_MAX_WAITS: u32 = 15;
/// How long quiet marks are kept.
pub(super) const QUIET_KEEP: i64 = 30 * DAY;
/// Failure reasons in the summary.
const FAILURES_LISTED: u32 = 5;

/// The time, so tests can move it.
pub trait Clock: Send + Sync {
    fn now(&self) -> i64;
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> i64 {
        super::now()
    }
}

/// How a run of the import ended.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Done,
    /// Stopped by the user (or the job is gone).
    Stopped,
    /// Cannot go on; the job is in state `error`.
    Failed(FetchError),
    /// Run again at `until` (Unix seconds).
    Wait { until: i64, reason: &'static str },
}

/// What one import task keeps between its runs.
#[derive(Debug, Default)]
pub struct RunState {
    /// Consecutive failed runs (connection), lockouts, and waits for the indexer.
    pub failures: u32,
    pub lockouts: u32,
    pub index_waits: u32,
    /// Throttling answers and connection limits of a folders import in a row.
    pub throttles: u32,
    /// The last run was a folders import (not Gmail's): its server's limits
    /// are waited out in minutes, not Gmail's hours.
    pub folders: bool,
    /// Folders import: source folders the server refused to open with an
    /// answer that does not say why, and how often in a row.
    pub refusals: HashMap<String, u32>,
    /// Folders import: throttling answers in a row to one read (headers of
    /// a batch, or a message's body, in a source folder), to tell a damaged
    /// item that always answers so from a server that limits us.
    pub poison: HashMap<String, u32>,
}

/// Whether an answer of the source means Gmail limits the account for now.
pub fn is_lockout(e: &FetchError) -> bool {
    let text = format!("{} {}", e.message, e.detail.as_deref().unwrap_or("")).to_ascii_uppercase();
    ["[ALERT]", "[THROTTLED]", "[UNAVAILABLE]", "OVERQUOTA", "BANDWIDTH", "TOO MANY SIMULTANEOUS"]
        .iter()
        .any(|k| text.contains(k))
}

/// Whether an answer of another server means it limits us for now: too many
/// connections (Dovecot's `mail_max_userip_connections`, Yahoo, iCloud),
/// throttling (Outlook, Microsoft 365), `[LIMIT]` / `[INUSE]` (RFC 5530).
pub fn is_throttled(e: &FetchError) -> bool {
    let text = format!("{} {}", e.message, e.detail.as_deref().unwrap_or("")).to_ascii_uppercase();
    [
        "[LIMIT]", "[INUSE]", "[UNAVAILABLE]", "THROTTL", "TOO MANY", "MAXIMUM NUMBER OF CONNECTIONS", "CONNECTION LIMIT",
        "MAX_USERIP_CONNECTIONS", "SERVER UNAVAILABLE", "TRY AGAIN LATER", "RATE LIMIT", "LIMITS THIS ACCOUNT",
    ]
    .iter()
    .any(|k| text.contains(k))
}

/// Errors after which the import cannot go on by itself.
fn is_fatal(e: &FetchError) -> bool {
    [codes::IMPORT_NOT_GMAIL, codes::IMPORT_NO_ALL_MAIL, codes::OWN_MAILBOX, crate::error::codes::QUOTA_EXCEEDED].contains(&e.code)
}

/// When `need` more bytes fit into the budget of the rolling day, given the
/// downloads of the last 24 hours (oldest first): `None` now.
pub fn budget_free_at(log: &[(i64, u64)], budget: u64, need: u64, now: i64) -> Option<i64> {
    let used: u64 = log.iter().map(|(_, b)| b).sum();
    // A message larger than the whole budget waits for an empty day.
    let need = need.min(budget);
    if used + need <= budget {
        return None;
    }
    let mut freed = 0u64;
    for (at, bytes) in log {
        freed += bytes;
        if used - freed + need <= budget {
            return Some((at + DAY + 1).max(now + 1));
        }
    }
    Some(now + DAY)
}

/// The account's downloads of the last 24 hours, and when `need` more fit.
pub(super) async fn budget_wait(svc: &FetchService, user: &str, id: i64, now: i64, need: u64) -> Result<Option<i64>, FetchError> {
    let log = dbq(svc, user, move |c| fi::bytes_log(c, id, now - DAY)).await?;
    Ok(budget_free_at(&log, svc.import_daily_bytes, need, now))
}

pub(super) async fn dbq<T: Send + 'static>(
    svc: &FetchService,
    user: &str,
    f: impl FnOnce(&rusqlite::Connection) -> Result<T, String> + Send + 'static,
) -> Result<T, FetchError> {
    db::pool::with_user_db(&svc.db, user, f).await.map_err(|e| FetchError::new(codes::PROTOCOL, &e))
}

/// The selectable `\All` folder (Gmail's All Mail, localised).
fn all_mail(folders: &[super::remote::RemoteFolder]) -> Option<String> {
    folders.iter().find(|f| f.has("\\All") && !f.has("\\Noselect")).map(|f| f.name.clone())
}

/// Log in and find All Mail: the session, its name, and what EXAMINE says.
async fn open_gmail(svc: &FetchService, user: &str, account: &FetchAccount) -> Result<(Box<dyn RemoteSession>, String, Selected), FetchError> {
    let login = svc.login_for(user, account).await?;
    let mut s = svc.connector.connect(&login).await?;
    let found = async {
        if !s.capabilities().await?.iter().any(|c| c.eq_ignore_ascii_case("X-GM-EXT-1")) {
            return Err(FetchError::new(codes::IMPORT_NOT_GMAIL, "Importing the whole account works with Gmail only"));
        }
        let folder = all_mail(&s.list_folders().await?).ok_or_else(|| {
            FetchError::new(codes::IMPORT_NO_ALL_MAIL, "Gmail does not show All Mail over IMAP: turn on \"Show in IMAP\" for All Mail in Gmail's settings (Labels)")
        })?;
        let sel = s.examine(&folder).await?;
        Ok((folder, sel))
    }
    .await;
    match found {
        Ok((folder, sel)) => Ok((s, folder, sel)),
        Err(e) => {
            s.logout().await;
            Err(e)
        }
    }
}

/// What the import would take, shown before it starts.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Estimate {
    /// `gmail` (All Mail) or `folders` (any IMAP server: `folders` lists them).
    pub kind: &'static str,
    /// The All Mail folder (its localised name); empty for `folders`.
    pub folder: String,
    pub messages: u32,
    /// Estimated from the latest messages' sizes.
    pub bytes: u64,
    /// What Gmail says the account uses (Drive and Photos included).
    pub storage_used: Option<u64>,
    /// Days at the daily budget.
    pub days: u32,
    pub daily_bytes: u64,
    /// Free space in the mailbox here, when it has a quota.
    pub local_free: Option<u64>,
    /// Bodies and the search index take about twice the mail's size here at
    /// first: more than the free space.
    pub disk_warning: bool,
    /// Folders import: the source's folders, where each goes here, their
    /// messages and whether each is chosen (`messages` and `bytes` count the
    /// chosen ones).
    pub folders: Vec<super::import_plan::PlanFolder>,
    /// Folders import: the average message size the estimate used, so the
    /// browser can estimate again for other folders.
    pub average_bytes: u64,
    /// Folders import: where the source's own folders go here (none: at the top).
    pub prefix: Option<String>,
}

/// Messages whose sizes the estimate averages.
const SAMPLE: usize = 500;

/// Look at the account and estimate the import (kept on the job).
pub async fn estimate(svc: &FetchService, user: &str, id: i64) -> Result<Estimate, FetchError> {
    let account = svc.load_fetchable(user, id).await?;
    let (mut s, folder, sel) = match open_gmail(svc, user, &account).await {
        // Any other IMAP server: its folders.
        Err(e) if e.code == codes::IMPORT_NOT_GMAIL => return super::import_imap::estimate(svc, user, id, &account).await,
        other => other?,
    };
    let sizes = async {
        let latest = s.uids_latest(SAMPLE).await?;
        let mut sizes = Vec::new();
        for chunk in latest.chunks(BATCH) {
            sizes.extend(s.fetch_meta(chunk).await?.into_iter().map(|m| m.size as u64));
        }
        let used = s.storage_used().await.unwrap_or(None);
        Ok::<_, FetchError>((sizes, used))
    }
    .await;
    s.logout().await;
    let (sizes, storage_used) = sizes?;
    let average = if sizes.is_empty() { 0 } else { sizes.iter().sum::<u64>() / sizes.len() as u64 };
    let bytes = average * sel.exists as u64;
    let daily = svc.import_daily_bytes.max(1);
    let days = bytes.div_ceil(daily).max(1) as u32;
    let local_free = match svc.local_login(user) {
        Some(creds) => match svc.local_imap.get_quota(&creds).await {
            Ok(Some(q)) if q.limit_bytes > 0 => Some(q.limit_bytes.saturating_sub(q.usage_bytes)),
            _ => None,
        },
        None => None,
    };
    let (messages, now) = (sel.exists, super::now());
    dbq(svc, user, move |c| fi::set_estimate(c, id, messages, bytes, now)).await?;
    Ok(Estimate {
        kind: "gmail",
        folder,
        messages,
        bytes,
        storage_used,
        days,
        daily_bytes: daily,
        local_free,
        disk_warning: local_free.is_some_and(|free| bytes.saturating_mul(2) > free),
        folders: Vec::new(),
        average_bytes: average,
        prefix: None,
    })
}

/// Free space in the mailbox here, when it has a quota.
pub(super) async fn local_free(svc: &FetchService, user: &str) -> Option<u64> {
    let creds = svc.local_login(user)?;
    match svc.local_imap.get_quota(&creds).await {
        Ok(Some(q)) if q.limit_bytes > 0 => Some(q.limit_bytes.saturating_sub(q.usage_bytes)),
        _ => None,
    }
}

/// One run: connect, import until done, stopped or told to wait.
pub async fn run_once(svc: &FetchService, user: &str, id: i64, clock: &dyn Clock, rs: &mut RunState, stop: &AtomicBool) -> Outcome {
    match run(svc, user, id, clock, rs, stop).await {
        Ok(o) => o,
        Err(e) => after_error(svc, user, id, clock, rs, e).await,
    }
}

pub(super) async fn after_error(svc: &FetchService, user: &str, id: i64, clock: &dyn Clock, rs: &mut RunState, e: FetchError) -> Outcome {
    let now = clock.now();
    let (code, text) = (e.code, e.to_string());
    let _ = dbq(svc, user, move |c| fi::set_error(c, id, Some((code, &text)), now)).await;
    if is_fatal(&e) {
        tracing::warn!(account = id, error = %e, "Import: stopped");
        let _ = dbq(svc, user, move |c| fi::set_state(c, id, state::ERROR, now)).await;
        return Outcome::Failed(e);
    }
    let (wait, reason) = if rs.folders && (is_lockout(&e) || is_throttled(&e)) {
        rs.throttles += 1;
        ((THROTTLE_FIRST << (rs.throttles - 1).min(5)).min(THROTTLE_MAX), "throttled")
    } else if is_lockout(&e) {
        rs.lockouts += 1;
        ((LOCKOUT_FIRST << (rs.lockouts - 1).min(4)).min(LOCKOUT_MAX), "lockout")
    } else if e.is_auth() {
        (SIGN_IN_RETRY, "sign_in")
    } else if e.code == codes::NEEDS_LOGIN {
        (LOGIN_RETRY, "login")
    } else {
        rs.failures += 1;
        ((BACKOFF_FIRST << (rs.failures - 1).min(5)).min(BACKOFF_MAX), "backoff")
    };
    tracing::warn!(account = id, error = %e, wait_secs = wait, reason, "Import: waiting");
    Outcome::Wait { until: now + wait, reason }
}

async fn run(svc: &FetchService, user: &str, id: i64, clock: &dyn Clock, rs: &mut RunState, stop: &AtomicBool) -> Result<Outcome, FetchError> {
    let job = dbq(svc, user, move |c| fi::get_job(c, id)).await?;
    if job.as_ref().is_none_or(|j| j.state != state::RUNNING) || stop.load(Ordering::Relaxed) {
        return Ok(Outcome::Stopped);
    }
    let account = svc.load_fetchable(user, id).await?;
    let now = clock.now();
    if let Some(until) = budget_wait(svc, user, id, now, 1).await? {
        return Ok(Outcome::Wait { until, reason: "budget" });
    }
    let creds = svc.local_login(user).ok_or_else(|| {
        FetchError::new(codes::NEEDS_LOGIN, "The import stores mail with your login, which this server keeps only while you are signed in")
    })?;
    rs.folders = job.as_ref().and_then(|j| j.kind.as_deref()) == Some(fi::kind::FOLDERS);
    if rs.folders {
        // Any IMAP server folder by folder; Gmail goes on with All Mail below.
        if let Some(o) = super::import_imap::run(svc, user, clock, rs, stop, account.clone(), creds.clone()).await? {
            return Ok(o);
        }
        rs.folders = false;
    }
    let (session, folder, sel) = open_gmail(svc, user, &account).await?;
    rs.failures = 0;
    let mut cx = Ctx {
        svc,
        user,
        id,
        account,
        clock,
        stop,
        creds,
        session: Some(session),
        connected_at: now,
        folder,
        pos: FolderPos { uid_validity: sel.uid_validity, top_uid: 0, cursor: 0, asc_after: 0 },
        targets: Targets::default(),
        tags_ok: false,
        keywords: HashMap::new(),
        own: HashSet::new(),
        searches: 0,
        tries: HashMap::new(),
    };
    let result = cx.go(sel, rs).await;
    if let Some(mut s) = cx.session.take() {
        s.logout().await;
    }
    result
}

/// The folders here imported mail goes into.
#[derive(Debug, Default)]
struct Targets {
    inbox: String,
    sent: String,
    archive: String,
}

impl Targets {
    fn of(&self, place: Place) -> &str {
        match place {
            Place::Inbox | Place::Skip => &self.inbox,
            Place::Sent => &self.sent,
            Place::Archive => &self.archive,
        }
    }
}

/// Which way through the folder.
#[derive(Clone, Copy, PartialEq)]
enum Dir {
    Down,
    Up,
}

/// A message's meta, or why it could not be read.
type MetaResult = Result<GmailMeta, (u32, String)>;

struct Ctx<'a> {
    svc: &'a FetchService,
    user: &'a str,
    id: i64,
    account: FetchAccount,
    clock: &'a dyn Clock,
    stop: &'a AtomicBool,
    creds: ImapCredentials,
    session: Option<Box<dyn RemoteSession>>,
    connected_at: i64,
    folder: String,
    pos: FolderPos,
    targets: Targets,
    tags_ok: bool,
    /// Tag name (lower case) → keyword.
    keywords: HashMap<String, String>,
    own: HashSet<String>,
    searches: usize,
    /// Tries of the current messages.
    tries: HashMap<u32, u32>,
}

impl<'a> Ctx<'a> {
    fn s(&mut self) -> Result<&mut Box<dyn RemoteSession>, FetchError> {
        self.session.as_mut().ok_or_else(|| FetchError::new(codes::PROTOCOL, "not connected"))
    }

    async fn db<T: Send + 'static>(&mut self, f: impl FnOnce(&rusqlite::Connection) -> Result<T, String> + Send + 'static) -> Result<T, FetchError> {
        dbq(self.svc, self.user, f).await
    }

    /// A new session (after a failed command, or before the OAuth token ends).
    async fn reconnect(&mut self) -> Result<(), FetchError> {
        if let Some(mut s) = self.session.take() {
            s.logout().await;
        }
        let login = self.svc.login_for(self.user, &self.account).await?;
        let mut s = self.svc.connector.connect(&login).await?;
        let sel = match s.examine(&self.folder).await {
            Ok(sel) => sel,
            Err(e) => {
                s.logout().await;
                return Err(e);
            }
        };
        self.session = Some(s);
        self.connected_at = self.clock.now();
        if sel.uid_validity != self.pos.uid_validity {
            // The next run starts the folder over.
            return Err(FetchError::new(codes::PROTOCOL, "All Mail was renumbered (UIDVALIDITY changed)"));
        }
        Ok(())
    }

    async fn save_pos(&mut self) -> Result<(), FetchError> {
        let (id, folder, pos) = (self.id, self.folder.clone(), self.pos);
        self.db(move |c| fi::set_folder_pos(c, id, &folder, &pos)).await
    }

    async fn go(&mut self, sel: Selected, rs: &mut RunState) -> Result<Outcome, FetchError> {
        let (id, folder) = (self.id, self.folder.clone());
        self.pos = match self.db(move |c| fi::folder_pos(c, id, &folder)).await? {
            Some(p) if p.uid_validity == sel.uid_validity => p,
            old => {
                if old.is_some() {
                    tracing::info!(account = id, "Import: All Mail was renumbered, going through it again");
                }
                let top = match sel.uid_next {
                    0 => self.s()?.uids_latest(1).await?.last().copied().unwrap_or(0),
                    n => n - 1,
                };
                FolderPos { uid_validity: sel.uid_validity, top_uid: top, cursor: top, asc_after: top }
            }
        };
        self.save_pos().await?;
        self.prepare_targets().await?;
        let (now, total, tags_ok) = (self.clock.now(), sel.exists, self.tags_ok);
        self.db(move |c| {
            fi::set_found(c, id, total, tags_ok)?;
            fi::set_wait(c, id, None, None, now)?;
            fi::set_error(c, id, None, now)?;
            fi::prune_quiet(c, now - QUIET_KEEP)?;
            fi::prune_bytes(c, now - DAY)
        })
        .await?;
        self.own = own_addresses(self.svc, self.user, &self.account).await;

        // Newest first, from where it stood down to the first message.
        while self.pos.cursor > 0 {
            if let Some(o) = self.pause_point(rs).await? {
                return Ok(o);
            }
            let hi = self.pos.cursor;
            let lo = hi.saturating_sub(WINDOW - 1).max(1);
            let mut uids = self.s()?.search_uids(&format!("UID {lo}:{hi}")).await?;
            uids.retain(|u| (lo..=hi).contains(u));
            uids.sort_unstable_by(|a, b| b.cmp(a));
            uids.dedup();
            for chunk in uids.chunks(BATCH) {
                if let Some(o) = self.pause_point(rs).await? {
                    return Ok(o);
                }
                if let Some(o) = self.batch(chunk, Dir::Down).await? {
                    return Ok(o);
                }
                rs.lockouts = 0;
            }
            self.pos.cursor = lo - 1;
            self.save_pos().await?;
        }

        // Then what was filed above the top while it ran, oldest first.
        let folder = self.folder.clone();
        let sel = self.s()?.examine(&folder).await?;
        if sel.uid_validity != self.pos.uid_validity {
            return Err(FetchError::new(codes::PROTOCOL, "All Mail was renumbered (UIDVALIDITY changed)"));
        }
        let end = sel.uid_next.saturating_sub(1);
        while self.pos.asc_after < end {
            if let Some(o) = self.pause_point(rs).await? {
                return Ok(o);
            }
            let lo = self.pos.asc_after + 1;
            let hi = lo.saturating_add(WINDOW - 1).min(end);
            let mut uids = self.s()?.search_uids(&format!("UID {lo}:{hi}")).await?;
            uids.retain(|u| (lo..=hi).contains(u));
            uids.sort_unstable();
            uids.dedup();
            for chunk in uids.chunks(BATCH) {
                if let Some(o) = self.pause_point(rs).await? {
                    return Ok(o);
                }
                if let Some(o) = self.batch(chunk, Dir::Up).await? {
                    return Ok(o);
                }
            }
            self.pos.asc_after = hi;
            self.save_pos().await?;
        }

        let now = self.clock.now();
        self.db(move |c| fi::set_state(c, id, state::DONE, now)).await?;
        let counts = self.db(move |c| fi::counts(c, id)).await?;
        tracing::info!(account = id, imported = counts.imported, already_here = counts.already_here, failed = counts.failed, "Import: done");
        Ok(Outcome::Done)
    }

    /// Between batches: stop, budget, the indexer, and a fresh OAuth session.
    async fn pause_point(&mut self, rs: &mut RunState) -> Result<Option<Outcome>, FetchError> {
        let id = self.id;
        if self.stop.load(Ordering::Relaxed) || self.db(move |c| fi::get_job(c, id)).await?.is_none_or(|j| j.state != state::RUNNING) {
            return Ok(Some(Outcome::Stopped));
        }
        let now = self.clock.now();
        if let Some(until) = budget_wait(self.svc, self.user, id, now, 1).await? {
            return Ok(Some(Outcome::Wait { until, reason: "budget" }));
        }
        let backlog = self
            .db(|c| Ok(db::display_preferences::get_preferences(c).map(|p| p.deep_index).unwrap_or(false).then(|| fi::index_backlog(c))))
            .await?;
        if backlog.is_some_and(|n| n > INDEX_BACKLOG) && rs.index_waits < INDEX_MAX_WAITS {
            rs.index_waits += 1;
            return Ok(Some(Outcome::Wait { until: now + INDEX_WAIT, reason: "indexing" }));
        }
        rs.index_waits = 0;
        if self.account.auth != "password" && now - self.connected_at >= OAUTH_RECONNECT {
            self.reconnect().await?;
        }
        Ok(None)
    }

    /// The folders here (Archive made when missing) and whether they take tags.
    async fn prepare_targets(&mut self) -> Result<(), FetchError> {
        let local = &self.svc.local_imap;
        let folders = local.list_folders(&self.creds).await.unwrap_or_default();
        let find = |attr: &str, names: &[&str]| {
            folders
                .iter()
                .find(|f| f.attributes.iter().any(|a| a.eq_ignore_ascii_case(attr)))
                .or_else(|| folders.iter().find(|f| names.iter().any(|n| f.name.eq_ignore_ascii_case(n))))
                .map(|f| f.name.clone())
        };
        let inbox = folders.iter().find(|f| f.name.eq_ignore_ascii_case("INBOX")).map(|f| f.name.clone()).unwrap_or_else(|| "INBOX".into());
        let sent = find("\\Sent", &["Sent", "Sent Items", "Sent Messages", "Skickat"]).unwrap_or_else(|| "Sent".into());
        let archive = match find("\\Archive", &["Archive", "Arkiv"]) {
            Some(a) => a,
            None => {
                if local.create_folder(&self.creds, "Archive").await.is_ok() {
                    tracing::info!("Import: created the Archive folder");
                }
                "Archive".into()
            }
        };
        let mut tags_ok = true;
        for f in [&inbox, &sent, &archive] {
            let permanent = local.permanent_flags(&self.creds, f).await.unwrap_or_default();
            tags_ok &= permanent.iter().any(|p| p == "\\*");
        }
        if !tags_ok {
            tracing::info!(account = self.id, "Import: the folders here take no new keywords; labels are kept in the X-Gmail-Labels header only");
        }
        self.tags_ok = tags_ok;
        self.targets = Targets { inbox, sent, archive };
        Ok(())
    }

    /// The headers of these UIDs; a FETCH that fails is split in halves until
    /// the message is found, which is then read without its labels.
    fn metas<'b>(&'b mut self, uids: &'b [u32]) -> Pin<Box<dyn Future<Output = Result<Vec<MetaResult>, FetchError>> + Send + 'b>> {
        Box::pin(async move {
            let e = match self.s()?.fetch_gmail_meta(uids, true).await {
                Ok(v) => return Ok(v.into_iter().map(Ok).collect()),
                Err(e) => e,
            };
            if is_lockout(&e) {
                return Err(e);
            }
            // The session is out of step after a failed command.
            self.reconnect().await?;
            if uids.len() > 1 {
                let (a, b) = uids.split_at(uids.len() / 2);
                let mut out = self.metas(a).await?;
                out.extend(self.metas(b).await?);
                return Ok(out);
            }
            let uid = uids[0];
            match self.s()?.fetch_gmail_meta(uids, false).await {
                Ok(v) => {
                    tracing::warn!(account = self.id, uid, error = %e, "Import: labels of a message could not be read; only its Inbox/Sent/Draft/Starred are kept");
                    let mut out = Vec::new();
                    for mut g in v {
                        g.labels = Some(self.fallback_labels(g.meta.uid).await?);
                        out.push(Ok(g));
                    }
                    Ok(out)
                }
                Err(e2) if is_lockout(&e2) => Err(e2),
                Err(e2) => {
                    self.reconnect().await?;
                    Ok(vec![Err((uid, e2.to_string()))])
                }
            }
        })
    }

    /// The system labels of one message, by SEARCH (when X-GM-LABELS fails).
    async fn fallback_labels(&mut self, uid: u32) -> Result<Vec<String>, FetchError> {
        let mut found = Vec::new();
        for label in gmail::FALLBACK_LABELS {
            if self.s()?.search_uids(&format!("UID {uid} X-GM-LABELS \\{label}")).await?.contains(&uid) {
                found.push(label);
            }
        }
        Ok(gmail::fallback_labels(&found))
    }

    /// The inbox categories of these UIDs (by X-GM-RAW).
    async fn categories(&mut self, uids: &[u32]) -> Result<HashMap<u32, Vec<&'static str>>, FetchError> {
        let mut out: HashMap<u32, Vec<&'static str>> = HashMap::new();
        if uids.is_empty() {
            return Ok(out);
        }
        let set = uid_set(uids);
        for (word, name) in CATEGORIES {
            for uid in self.s()?.search_uids(&format!("UID {set} X-GM-RAW \"category:{word}\"")).await? {
                if uids.contains(&uid) {
                    out.entry(uid).or_default().push(name);
                }
            }
        }
        Ok(out)
    }

    /// Note that the messages up to `uid` were looked at.
    async fn passed(&mut self, uid: u32, dir: Dir) -> Result<(), FetchError> {
        match dir {
            Dir::Down => self.pos.cursor = self.pos.cursor.min(uid.saturating_sub(1)),
            Dir::Up => self.pos.asc_after = self.pos.asc_after.max(uid),
        }
        self.save_pos().await
    }

    async fn batch(&mut self, chunk: &[u32], dir: Dir) -> Result<Option<Outcome>, FetchError> {
        // Looked at before (a run again, a resumed one): not even read again.
        let (id, folder, validity, all) = (self.id, self.folder.clone(), self.pos.uid_validity, chunk.to_vec());
        let settled = self.db(move |c| fi::settled_uids(c, id, &folder, validity, &all)).await?;
        let todo: Vec<u32> = chunk.iter().copied().filter(|u| !settled.contains(u)).collect();
        let mut metas = if todo.is_empty() { Vec::new() } else { self.metas(&todo).await? };
        let uid_of = |m: &MetaResult| match m {
            Ok(g) => g.meta.uid,
            Err((u, _)) => *u,
        };
        match dir {
            Dir::Down => metas.sort_by_key(|m| std::cmp::Reverse(uid_of(m))),
            Dir::Up => metas.sort_by_key(uid_of),
        }
        let ok: Vec<u32> = metas.iter().filter_map(|m| m.as_ref().ok()).map(|g| g.meta.uid).collect();
        let cats = self.categories(&ok).await?;
        let keys: Vec<String> = metas
            .iter()
            .map(|m| match m {
                Ok(g) => gmail::ledger_key(g.msgid, validity, g.meta.uid),
                Err((u, _)) => gmail::ledger_key(None, validity, *u),
            })
            .collect();
        let rows = {
            let keys = keys.clone();
            self.db(move |c| fi::rows(c, id, &keys)).await?
        };
        let mids: Vec<String> = metas
            .iter()
            .zip(&keys)
            .filter(|(_, k)| rows.get(*k).is_none_or(|(r, _)| r == result::PENDING))
            .filter_map(|(m, _)| m.as_ref().ok().and_then(|g| gmail::message_id(&g.meta)).map(str::to_string))
            .collect();
        let (delivered, tombs) = {
            let mids = mids.clone();
            self.db(move |c| Ok((fi::delivered_ids(c, id, &mids)?, db::fetch_accounts::tombstones(c, &mids)?))).await?
        };
        let ask: Vec<String> = mids.iter().filter(|m| !delivered.contains(*m)).cloned().collect();
        let copies = local_copies(self.svc, self.user, Some(&self.creds), &ask, &mut self.searches).await?;
        let found = Found { rows, delivered, tombs, copies };

        for (m, key) in metas.into_iter().zip(keys) {
            if self.stop.load(Ordering::Relaxed) {
                return Ok(Some(Outcome::Stopped));
            }
            let uid = match &m {
                Ok(g) => g.meta.uid,
                Err((u, _)) => *u,
            };
            match m {
                Err((_, reason)) => {
                    if !found.rows.contains_key(&key) {
                        let e = ImportEntry { result: format!("failed: could not be read ({})", short(&reason)), ..self.entry(uid, key, None) };
                        self.record(e).await?;
                    }
                }
                Ok(g) => {
                    let cats = cats.get(&uid).cloned().unwrap_or_default();
                    if let Some(o) = self.one(&g, key, &cats, &found).await? {
                        return Ok(Some(o));
                    }
                }
            }
            self.passed(uid, dir).await?;
        }
        // UIDs that vanished in the meantime are passed too.
        let edge = match dir {
            Dir::Down => chunk.iter().min(),
            Dir::Up => chunk.iter().max(),
        };
        if let Some(&u) = edge {
            self.passed(u, dir).await?;
        }
        Ok(None)
    }

    /// A ledger row of a message (its result and place here still to fill in).
    fn entry(&self, uid: u32, key: String, gm: Option<&GmailMeta>) -> ImportEntry {
        ImportEntry {
            account_id: self.id,
            remote_folder: self.folder.clone(),
            remote_uid: uid,
            uid_validity: self.pos.uid_validity,
            key,
            gm_msgid: gm.and_then(|g| g.msgid).map(|m| m.to_string()),
            message_id: gm.and_then(|g| gmail::message_id(&g.meta)).map(str::to_string),
            size: gm.map(|g| g.meta.size).unwrap_or(0),
            at: self.clock.now(),
            result: String::new(),
            local_folder: None,
            local_uid: None,
        }
    }

    async fn record(&mut self, e: ImportEntry) -> Result<(), FetchError> {
        self.db(move |c| fi::record(c, &e)).await
    }

    /// Whether a message whose APPEND may have happened is in `folder` here
    /// (by its X-GM-MSGID header, else its Message-ID): its UID there.
    async fn find_here(&mut self, folder: &str, gm: &GmailMeta) -> Option<u32> {
        let local = &self.svc.local_imap;
        let uids = match (gm.msgid, gmail::message_id(&gm.meta)) {
            (Some(msgid), _) => local.find_uids_by_header(&self.creds, folder, "X-GM-MSGID", &msgid.to_string()).await.ok()?,
            (None, Some(mid)) => local.find_uids_by_message_id(&self.creds, folder, mid).await.ok()?,
            (None, None) => return None,
        };
        uids.last().copied()
    }

    async fn quiet(&mut self, folder: &str, uid: Option<u32>, mid: Option<&str>) -> Result<(), FetchError> {
        let (folder, mid, now) = (folder.to_string(), mid.map(str::to_string), self.clock.now());
        self.db(move |c| match (uid, mid) {
            (Some(uid), _) => fi::quiet_by_uid(c, &folder, uid, now),
            (None, Some(mid)) => fi::quiet_by_id(c, &folder, &mid, now),
            (None, None) => Ok(()),
        })
        .await
    }

    /// One message: skip it, record why, or import it.
    async fn one(&mut self, g: &GmailMeta, key: String, cats: &[&str], found: &Found) -> Result<Option<Outcome>, FetchError> {
        let uid = g.meta.uid;
        let mid = gmail::message_id(&g.meta).map(str::to_string);
        let labels = g.labels.clone().unwrap_or_default();
        let map = gmail::map_message(&labels, &g.meta.flags, cats);
        let target = self.targets.of(map.place).to_string();
        let size = g.meta.size;
        let base = self.entry(uid, key.clone(), Some(g));
        let settle = |result: &str| ImportEntry { result: result.to_string(), ..base.clone() };
        match found.rows.get(&key) {
            Some((r, _)) if r != result::PENDING => return Ok(None),
            Some((_, folder)) => {
                // Begun but not confirmed (a crash in between): did it arrive?
                let folder = folder.clone().unwrap_or_else(|| target.clone());
                if let Some(here) = self.find_here(&folder, g).await {
                    self.quiet(&folder, Some(here), None).await?;
                    let mut e = settle(result::IMPORT);
                    (e.local_folder, e.local_uid) = (Some(folder), Some(here));
                    self.record(e).await?;
                    return Ok(None);
                }
            }
            None => {}
        }
        if map.place == Place::Skip {
            self.record(settle(result::DRAFT)).await?;
            return Ok(None);
        }
        if let Some(m) = &mid {
            let no_one = HashSet::new();
            let deleted = found
                .tombs
                .get(m)
                .is_some_and(|t| t.iter().any(|(c, deliberate)| *deliberate && same_message(&g.meta, std::slice::from_ref(c), &no_one, false)));
            if deleted {
                self.record(settle(result::DELETED_HERE)).await?;
                return Ok(None);
            }
            if found.delivered.contains(m) {
                self.record(settle(result::LOCAL)).await?;
                return Ok(None);
            }
            if let Some(copies) = found.copies.get(m) {
                if same_message(&g.meta, copies, &self.own, map.place == Place::Sent) {
                    self.record(settle(result::LOCAL)).await?;
                    return Ok(None);
                }
                // The user's own mail with its copy here outside Sent: the
                // same message, but not recorded (see `cycle`).
                if same_message(&g.meta, copies, &no_one, false) {
                    return Ok(None);
                }
            }
        }
        if size > self.svc.max_message_bytes {
            self.record(settle(&too_large(size))).await?;
            return Ok(None);
        }
        self.deliver(g, key, mid, map, target).await
    }

    async fn deliver(&mut self, g: &GmailMeta, key: String, mid: Option<String>, map: gmail::Mapping, target: String) -> Result<Option<Outcome>, FetchError> {
        let (uid, size, id) = (g.meta.uid, g.meta.size, self.id);
        let now = self.clock.now();
        if let Some(until) = budget_wait(self.svc, self.user, id, now, size as u64).await? {
            return Ok(Some(Outcome::Wait { until, reason: "budget" }));
        }
        // The INBOX fetch takes the same lock: never both on one message.
        let lock = self.svc.account_lock(self.user, id);
        let _one = lock.lock().await;
        let base = ImportEntry { local_folder: Some(target.clone()), ..self.entry(uid, key.clone(), Some(g)) };
        let settle = |result: &str| ImportEntry { result: result.to_string(), at: base.at, ..base.clone() };
        if let Some(m) = mid.clone() {
            let known = self.db(move |c| db::fetch_accounts::ledger_known(c, id, std::slice::from_ref(&m))).await?;
            if !known.is_empty() {
                self.record(settle(result::LOCAL)).await?;
                return Ok(None);
            }
        }
        let claim = settle(result::PENDING);
        self.db(move |c| fi::begin(c, &claim).map(|_| ())).await?;
        // Quiet before it arrives: the sync may see it before the APPEND returns.
        self.quiet(&target, None, mid.as_deref()).await?;

        let permit = self.svc.downloads.clone().acquire_owned().await.map_err(|_| FetchError::new(codes::PROTOCOL, "shutting down"))?;
        let raw = match self.download(uid).await? {
            Download::Raw(raw) => raw,
            Download::TooLarge => {
                self.record(settle(&too_large(self.svc.max_message_bytes.saturating_add(1)))).await?;
                return Ok(None);
            }
            Download::Gone => {
                let k = key.clone();
                self.db(move |c| fi::forget_pending(c, id, &k)).await?;
                return Ok(None);
            }
            Download::Failed(why) => {
                self.record(settle(&format!("failed: could not be downloaded ({})", short(&why)))).await?;
                return Ok(None);
            }
        };
        let (bytes, at) = (raw.len() as u64, self.clock.now());
        self.db(move |c| fi::log_bytes(c, id, at, bytes)).await?;

        let mut message = gmail::import_headers(&self.account.name, &map.labels, g.msgid, g.thrid);
        message.extend_from_slice(&raw);
        drop(raw);
        let mut flags: Vec<String> = map.flags.iter().map(|f| f.to_string()).collect();
        if self.tags_ok {
            for tag in &map.tags {
                flags.push(self.keyword(tag).await?);
            }
        }
        let flag_refs: Vec<&str> = flags.iter().map(String::as_str).collect();
        let date = g.meta.internal_date.as_ref().map(super::deliver::imap_internal_date);
        let mut last = String::new();
        for attempt in 1..=MAX_TRIES {
            if attempt > 1
                && let Some(here) = self.find_here(&target, g).await
            {
                // The last try arrived after all.
                return self.stored(settle(result::IMPORT), &target, Some(here)).await.map(|()| None);
            }
            match self.svc.local_imap.append_import(&self.creds, &target, &message, &flag_refs, date.as_deref()).await {
                Ok(here) => {
                    drop(permit);
                    self.svc.db.stats().messages(self.user, crate::internal_stats::Key::MailImported, crate::internal_stats::Key::MailImportedBytes, 1, bytes);
                    return self.stored(settle(result::IMPORT), &target, here).await.map(|()| None);
                }
                Err(crate::imap::error::ImapError::AuthenticationFailed) => {
                    self.svc.session_rejected(self.user, &self.creds.password);
                    let k = key.clone();
                    self.db(move |c| fi::forget_pending(c, id, &k)).await?;
                    return Err(FetchError::new(codes::NEEDS_LOGIN, "This server rejected your stored login"));
                }
                Err(e) => {
                    let text = e.to_string();
                    if crate::error::mentions_quota(&text) {
                        let k = key.clone();
                        self.db(move |c| fi::forget_pending(c, id, &k)).await?;
                        return Err(FetchError::new(crate::error::codes::QUOTA_EXCEEDED, "Your mailbox is full").with_detail(text));
                    }
                    // Is it this message, or the server here?
                    if self.svc.local_imap.permanent_flags(&self.creds, &target).await.is_err() {
                        return Err(FetchError::new(codes::DELIVERY_FAILED, "Storing the message here failed").with_detail(text));
                    }
                    tracing::warn!(account = id, uid, attempt, error = %text, "Import: the server here refused a message");
                    last = text;
                }
            }
        }
        self.record(settle(&format!("failed: refused here ({})", short(&last)))).await?;
        Ok(None)
    }

    async fn stored(&mut self, mut e: ImportEntry, folder: &str, here: Option<u32>) -> Result<(), FetchError> {
        if let Some(uid) = here {
            self.quiet(folder, Some(uid), None).await?;
        }
        e.local_uid = here;
        self.record(e).await
    }

    /// Download one message, reconnecting after a failure; a message that
    /// keeps failing (while the connection works) is given up.
    async fn download(&mut self, uid: u32) -> Result<Download, FetchError> {
        let max = self.svc.max_message_bytes;
        loop {
            let e = match self.s()?.fetch_raw(uid, max).await {
                Ok(Some(raw)) => return Ok(Download::Raw(raw)),
                Ok(None) => return Ok(Download::TooLarge),
                Err(e) => e,
            };
            if is_lockout(&e) {
                return Err(e);
            }
            // A failed command leaves the session out of step.
            self.reconnect().await?;
            if e.message.contains("is gone") {
                return Ok(Download::Gone);
            }
            let tries = self.tries.entry(uid).or_default();
            *tries += 1;
            if *tries >= MAX_TRIES {
                self.tries.remove(&uid);
                tracing::warn!(account = self.id, uid, error = %e, "Import: a message could not be downloaded");
                return Ok(Download::Failed(e.to_string()));
            }
        }
    }

    /// The keyword of a tag (made the first time a label needs it).
    async fn keyword(&mut self, name: &str) -> Result<String, FetchError> {
        if let Some(k) = self.keywords.get(&name.to_lowercase()) {
            return Ok(k.clone());
        }
        let n = name.to_string();
        let keyword = self
            .db(move |c| {
                let tags = db::tags::all_tags(c)?;
                if let Some(t) = tags.iter().find(|t| t.name.to_lowercase() == n.to_lowercase()) {
                    return Ok(t.keyword.clone());
                }
                db::tags::create_tag(c, &uuid::Uuid::new_v4().to_string(), &n, crate::tag_keywords::DEFAULT_TAG_COLOR)
            })
            .await?;
        self.keywords.insert(name.to_lowercase(), keyword.clone());
        Ok(keyword)
    }
}

/// What a batch's lookups found.
struct Found {
    rows: HashMap<String, (String, Option<String>)>,
    delivered: HashSet<String>,
    tombs: HashMap<String, Vec<(LocalCopy, bool)>>,
    copies: HashMap<String, Vec<LocalCopy>>,
}

enum Download {
    Raw(Vec<u8>),
    TooLarge,
    Gone,
    Failed(String),
}

pub(super) fn too_large(size: u32) -> String {
    format!("skipped: too large ({:.1} MB)", size as f64 / (1024.0 * 1024.0))
}

/// A reason short enough for the ledger and the summary.
pub(super) fn short(text: &str) -> String {
    let t: String = text.chars().filter(|c| !c.is_control()).take(160).collect();
    t.trim().to_string()
}

// ---------------------------------------------------------------------------
// The job as the account card shows it
// ---------------------------------------------------------------------------

/// An account's import for the browser.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ImportView {
    pub state: String,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    pub total_estimate: Option<u32>,
    pub bytes_estimate: Option<u64>,
    /// Tags could be stored here (else labels are in the X-Gmail-Labels header only).
    pub tags_ok: Option<bool>,
    pub wait_until: Option<i64>,
    pub wait_reason: Option<String>,
    pub last_error: Option<String>,
    pub last_error_code: Option<String>,
    pub counts: fi::Counts,
    /// The latest reasons messages failed.
    pub failures: Vec<String>,
    /// Folders import: source folders left out so far (the import is not
    /// complete while there are any, also once it is done).
    pub left_out: Vec<fi::LeftOut>,
    /// Downloaded from the account in the last 24 hours, and the budget.
    pub bytes_today: u64,
    pub daily_bytes: u64,
    /// `None`: Gmail's import; `folders`: any IMAP server, folder by folder.
    pub kind: Option<String>,
}

/// The import of an account (`None`: never asked for).
pub fn view(conn: &rusqlite::Connection, account_id: i64, daily_bytes: u64, now: i64) -> Result<Option<ImportView>, String> {
    let Some(j) = fi::get_job(conn, account_id)? else { return Ok(None) };
    Ok(Some(ImportView {
        counts: fi::counts(conn, account_id)?,
        failures: fi::failures(conn, account_id, FAILURES_LISTED)?,
        left_out: fi::left_out_list(conn, account_id)?,
        bytes_today: fi::bytes_log(conn, account_id, now - DAY)?.iter().map(|(_, b)| b).sum(),
        daily_bytes,
        state: j.state,
        started_at: j.started_at,
        finished_at: j.finished_at,
        total_estimate: j.total_estimate,
        bytes_estimate: j.bytes_estimate,
        tags_ok: j.tags_ok,
        wait_until: j.wait_until,
        wait_reason: j.wait_reason,
        last_error: j.last_error,
        last_error_code: j.last_error_code,
        kind: j.kind,
    }))
}
