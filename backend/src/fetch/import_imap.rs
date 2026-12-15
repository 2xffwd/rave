//! "Import the whole account" from any IMAP server (#97): every chosen
//! folder of the account, once, in the background, alongside the ongoing
//! fetch. Gmail keeps its own import (`import`: All Mail and labels); this is
//! everything else (Outlook / Microsoft 365, Yahoo, iCloud, Fastmail, Proton
//! Bridge, Dovecot, hosting providers).
//!
//! - Folders: see `import_plan` (SPECIAL-USE, names, where each goes here,
//!   Trash and Junk only when ticked, Drafts counted but not imported). The
//!   choice is kept with the job (`import_sources`); the folders are listed
//!   again at each run, and one new at the source follows the defaults.
//! - Read-only at the source: each folder is opened with EXAMINE and bodies
//!   are read with BODY.PEEK. Written here with IMAP APPEND and the user's own
//!   login (no Sieve, no vacation replies), with `\Seen`, `\Flagged` and
//!   `\Answered`, its keywords as tags where the folder here takes new ones
//!   (PERMANENTFLAGS `\*`), and its original arrival time.
//! - Order: folder by folder (Inbox, Sent, Archive, the others, then Junk and
//!   Trash when chosen, Drafts last), each from the top (UIDNEXT - 1 when it
//!   started) down, newest first, then once upwards for what was filed above
//!   it during the run. That last pass is left out for the folders the
//!   ongoing fetch reads (the inbox, and the spam folder when it fetches
//!   spam): what arrives there is fetched. Where it stands is saved after
//!   every message (`import_folders`, per folder); a changed UIDVALIDITY
//!   starts that folder over.
//! - Not twice: the ledger is keyed per source folder on (UIDVALIDITY, UID),
//!   `imp:<uidvalidity>:<uid>:<folder>`, with a fingerprint of Message-ID,
//!   size and Date: a folder renumbered at the source finds its earlier rows
//!   by it. Where the server offers OBJECTID (RFC 8474) the key is the
//!   message's EMAILID (`imp:oid:<id>`), the same in every folder: a message
//!   filed in two folders (servers with labels: Fastmail, Proton) comes once.
//!   Without it, such a message comes into each of its folders here. As for
//!   Gmail, nothing is imported that the user's fetching has already (the
//!   ongoing fetch and the inbox's "last few days", of any account; mail
//!   without a Message-ID by its UID in the same folder), that is here
//!   already (`matching`, a copy this import made from another folder not
//!   counting), or that the user deleted here on purpose. Each message is
//!   claimed under the account's lock; a crash between the claim and the
//!   result is settled by looking for the message's `X-Rave-Import-Id:`
//!   header in the folder it was going to (an HMAC of the ledger key with
//!   the server's secret, the user and the account: never the same for two
//!   accounts, and no sender can put it in a mail).
//! - Limits, failures, quiet: as Gmail's import (the daily byte budget,
//!   FETCH_IMPORT_DAILY_MB; failing batches split in halves; a message
//!   tried a few times and then recorded as failed; quiet marks; the
//!   indexer's backlog). Throttling answers and connection limits
//!   (`import::is_throttled`) wait 5 minutes, doubling up to 2 hours.
//! - A folder the source will not open: a limit or a passing fault waits
//!   and tries again; one gone since it was listed is passed; one refused
//!   for good (or without a reason, `MAX_TRIES` runs in a row), like one
//!   that cannot be made here, is left out and kept on the job
//!   (`import_left_out`), so a finished import still says it is not complete.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};

use sha2::{Digest, Sha256};

use super::import::{
    budget_wait, dbq, is_lockout, is_throttled, local_free, short, too_large, Clock, Estimate, Outcome, RunState, BATCH, DAY, INDEX_BACKLOG,
    INDEX_MAX_WAITS, INDEX_WAIT, MAX_TRIES, OAUTH_RECONNECT, QUIET_KEEP, WINDOW,
};
use super::import_plan::{self, Here, PlanFolder, Role};
use super::matching::{local_copies, own_addresses, same_message};
use super::remote::{message_key, RemoteMeta, RemoteSession, Selected};
use super::{codes, FetchError, FetchService};
use crate::db;
use crate::db::fetch_accounts::{FetchAccount, LocalCopy};
use crate::db::fetch_import::{self as fi, result, state, FolderPos, ImportEntry};
use crate::imap::client::ImapCredentials;

/// The header that finds an imported message here after a crash.
pub const IMPORT_ID_HEADER: &str = "X-Rave-Import-Id";
/// Messages whose sizes the estimate averages, and at most per folder.
const SAMPLE: usize = 500;
const SAMPLE_PER_FOLDER: usize = 100;
/// Keywords carried over per message.
const MAX_KEYWORDS: usize = 20;
/// Throttling answers in a row (each after a wait) to the same message
/// before it is taken for a damaged item (Exchange answers "Server
/// Unavailable. 15" to one every time) and recorded as failed.
pub const POISON_TRIES: u32 = 4;

/// The ledger key of a message: its EMAILID, else its folder and UID.
pub fn ledger_key(object_id: Option<&str>, folder: &str, uid_validity: u32, uid: u32) -> String {
    match object_id {
        Some(id) => format!("imp:oid:{id}"),
        None => format!("imp:{uid_validity}:{uid}:{folder}"),
    }
}

/// The fingerprint of a message: its Message-ID (or the hash of Date, From
/// and Subject without one), size and Date, hashed.
pub fn fingerprint(meta: &RemoteMeta) -> String {
    let mut h = Sha256::new();
    h.update(message_key(meta).as_bytes());
    h.update([0]);
    h.update(meta.size.to_le_bytes());
    h.update([0]);
    h.update(crate::db::messages::parse_date_epoch(&meta.date).to_le_bytes());
    h.finalize().iter().take(16).map(|b| format!("{b:02x}")).collect()
}

type HmacSha256 = hmac::SimpleHmac<sha2::Sha256>;

fn hmac(key: &[u8], parts: &[&[u8]]) -> Vec<u8> {
    use hmac::{KeyInit, Mac};
    let mut m = HmacSha256::new_from_slice(key).expect("HMAC takes any key length");
    for (i, p) in parts.iter().enumerate() {
        if i > 0 {
            m.update(&[0]);
        }
        m.update(p);
    }
    m.finalize().into_bytes().to_vec()
}

/// The server's key for import ids, from its key file (its own purpose).
pub fn import_key(file_key: &[u8]) -> Vec<u8> {
    hmac(file_key, &[b"rave import id v1"])
}

/// The value of `X-Rave-Import-Id:` for a ledger key of a user's account
/// (an atom a SEARCH takes): keyed with the server's secret, the user and
/// the account, so it is never the same for two accounts (whose folders may
/// have the same UIDVALIDITY and UIDs) and a sender cannot forge it.
pub fn import_id(server_key: &[u8], user: &str, account: i64, key: &str) -> String {
    hmac(server_key, &[user.as_bytes(), account.to_string().as_bytes(), key.as_bytes()])
        .iter()
        .take(12)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The flags and keywords an imported message gets: `\Seen`, `\Flagged`,
/// `\Answered`, and (with `tags`) the keywords that stand for tags.
pub fn import_flags(meta: &RemoteMeta, tags: bool) -> Vec<String> {
    let mut out: Vec<String> = super::deliver::kept_flags(meta).into_iter().map(str::to_string).collect();
    if tags {
        for f in &meta.flags {
            if crate::tag_keywords::is_tag_keyword(f) && f.len() <= 50 && !out.iter().any(|o| o.eq_ignore_ascii_case(f)) && out.len() < MAX_KEYWORDS {
                out.push(f.clone());
            }
        }
    }
    out
}

/// The folders here (as `import_plan` needs them). A failed LIST is tried
/// once more (a cached session the server closed meanwhile is dropped by
/// the first try); failing again it is an error: planning with defaults
/// would put mail into wrong or new folders on a server here with another
/// delimiter or other special folders.
async fn here(svc: &FetchService, creds: &ImapCredentials) -> Result<Here, FetchError> {
    let first = match svc.local_imap.list_folders(creds).await {
        Ok(f) => return Ok(Here::from_list(&f)),
        Err(e) => e,
    };
    tracing::debug!(error = %first, "Import: listing the folders here failed; trying again");
    match svc.local_imap.list_folders(creds).await {
        Ok(f) => Ok(Here::from_list(&f)),
        Err(e) => Err(FetchError::new(codes::DELIVERY_FAILED, "The folders here cannot be listed").with_detail(e.to_string())),
    }
}

/// Look at the account's folders and estimate the import (kept on the job).
pub async fn estimate(svc: &FetchService, user: &str, id: i64, account: &FetchAccount) -> Result<Estimate, FetchError> {
    let here = match svc.local_login(user) {
        Some(creds) => here(svc, &creds).await?,
        None => Here::from_list(&[]),
    };
    let job = dbq(svc, user, move |c| Ok((fi::get_job(c, id)?, fi::choices(c, id)?))).await?;
    let (job, choices) = job;
    let prefix = job.filter(|j| j.kind.as_deref() == Some(fi::kind::FOLDERS)).and_then(|j| j.prefix);
    let login = svc.login_for(user, account).await?;
    let mut s = svc.connector.connect(&login).await?;
    let looked = async {
        let mut plan = import_plan::plan(&s.list_folders().await?, &here, prefix.as_deref(), &choices);
        let mut sizes: Vec<u64> = Vec::new();
        for f in plan.iter_mut() {
            let sel = match s.examine(&f.name).await {
                Ok(sel) => sel,
                // A folder that cannot be opened is shown without a count.
                Err(e) if e.message.contains("NO") => continue,
                Err(e) => return Err(e),
            };
            f.messages = Some(sel.exists);
            if f.chosen && sel.exists > 0 && sizes.len() < SAMPLE {
                let latest = s.uids_latest(SAMPLE_PER_FOLDER.min(SAMPLE - sizes.len())).await?;
                sizes.extend(s.fetch_meta(&latest).await?.into_iter().map(|m| m.size as u64));
            }
        }
        Ok::<_, FetchError>((plan, sizes))
    }
    .await;
    s.logout().await;
    let (plan, sizes) = looked?;
    let average = if sizes.is_empty() { 0 } else { sizes.iter().sum::<u64>() / sizes.len() as u64 };
    let messages: u32 = plan.iter().filter(|f| f.chosen).filter_map(|f| f.messages).sum();
    let bytes = average * messages as u64;
    let daily = svc.import_daily_bytes.max(1);
    let local_free = local_free(svc, user).await;
    let now = super::now();
    dbq(svc, user, move |c| fi::set_estimate(c, id, messages, bytes, now)).await?;
    Ok(Estimate {
        kind: "folders",
        folder: String::new(),
        messages,
        bytes,
        storage_used: None,
        days: bytes.div_ceil(daily).max(1) as u32,
        daily_bytes: daily,
        local_free,
        disk_warning: local_free.is_some_and(|free| bytes.saturating_mul(2) > free),
        folders: plan,
        average_bytes: average,
        prefix,
    })
}

/// One run of a folders import. `None`: the server is Gmail, whose import
/// (All Mail) runs instead.
pub async fn run(
    svc: &FetchService,
    user: &str,
    clock: &dyn Clock,
    rs: &mut RunState,
    stop: &AtomicBool,
    account: FetchAccount,
    creds: ImapCredentials,
) -> Result<Option<Outcome>, FetchError> {
    let id = account.id;
    let login = svc.login_for(user, &account).await?;
    let mut s = svc.connector.connect(&login).await?;
    let caps = match s.capabilities().await {
        Ok(c) => c,
        Err(e) => {
            s.logout().await;
            return Err(e);
        }
    };
    if caps.iter().any(|c| c.eq_ignore_ascii_case("X-GM-EXT-1")) {
        s.logout().await;
        return Ok(None);
    }
    rs.folders = true;
    let objectid = caps.iter().any(|c| c.eq_ignore_ascii_case("OBJECTID"));
    let now = clock.now();
    let mut cx = Run {
        svc,
        user,
        id,
        account,
        clock,
        stop,
        creds,
        session: Some(s),
        connected_at: now,
        objectid,
        folder: String::new(),
        role: Role::Other,
        target: String::new(),
        pos: FolderPos { uid_validity: 0, top_uid: 0, cursor: 0, asc_after: 0 },
        tags_ok: HashMap::new(),
        own: HashSet::new(),
        searches: 0,
        tries: HashMap::new(),
        poison: std::mem::take(&mut rs.poison),
    };
    let result = cx.go(rs).await;
    rs.poison = std::mem::take(&mut cx.poison);
    if let Some(mut s) = cx.session.take() {
        s.logout().await;
    }
    result.map(Some)
}

/// Which way through a folder.
#[derive(Clone, Copy, PartialEq)]
enum Dir {
    Down,
    Up,
}

/// A message's meta, or why it could not be read.
type MetaResult = Result<RemoteMeta, (u32, String)>;

/// What a batch's lookups found.
struct Found {
    rows: HashMap<String, (String, Option<String>)>,
    by_fp: HashMap<String, fi::FingerprintRow>,
    delivered: HashSet<String>,
    tombs: HashMap<String, Vec<(LocalCopy, bool)>>,
    copies: HashMap<String, Vec<LocalCopy>>,
    /// Message-ID → folders here this import filled from other source folders.
    elsewhere: HashMap<String, HashSet<String>>,
    /// UIDs of this folder the ongoing fetch delivered.
    fetched: HashSet<u32>,
}

/// One message of a batch, read.
struct Msg {
    meta: RemoteMeta,
    key: String,
    fp: String,
}

enum Download {
    Raw(Vec<u8>),
    TooLarge,
    Gone,
    Failed(String),
}

struct Run<'a> {
    svc: &'a FetchService,
    user: &'a str,
    id: i64,
    account: FetchAccount,
    clock: &'a dyn Clock,
    stop: &'a AtomicBool,
    creds: ImapCredentials,
    session: Option<Box<dyn RemoteSession>>,
    connected_at: i64,
    objectid: bool,
    /// The source folder at hand, its role and its folder here.
    folder: String,
    role: Role,
    target: String,
    pos: FolderPos,
    /// Folder here → it takes new keywords.
    tags_ok: HashMap<String, bool>,
    own: HashSet<String>,
    searches: usize,
    tries: HashMap<u32, u32>,
    /// See `RunState::poison`.
    poison: HashMap<String, u32>,
}

impl<'a> Run<'a> {
    fn poison_key(&self, what: &str, uid: u32) -> String {
        format!("{what}:{uid}:{}", self.folder)
    }

    /// One more throttling answer to reading `what` (headers, EMAILIDs, a
    /// body) from `uid` of the folder at hand: whether it is now taken for
    /// a damaged item (then counted from zero again).
    fn poisoned(&mut self, what: &str, uid: u32) -> bool {
        let key = self.poison_key(what, uid);
        let n = self.poison.entry(key.clone()).or_default();
        *n += 1;
        if *n >= POISON_TRIES {
            self.poison.remove(&key);
            tracing::warn!(account = self.id, uid, "Import: the source keeps answering one message with a limit; taken for a damaged item");
            return true;
        }
        false
    }
    fn s(&mut self) -> Result<&mut Box<dyn RemoteSession>, FetchError> {
        self.session.as_mut().ok_or_else(|| FetchError::new(codes::PROTOCOL, "not connected"))
    }

    async fn db<T: Send + 'static>(&mut self, f: impl FnOnce(&rusqlite::Connection) -> Result<T, String> + Send + 'static) -> Result<T, FetchError> {
        dbq(self.svc, self.user, f).await
    }

    fn renumbered(&self) -> FetchError {
        FetchError::new(codes::PROTOCOL, &format!("The folder {} was renumbered (UIDVALIDITY changed)", crate::imap_utf7::decode(&self.folder)))
    }

    /// A new session, back in the folder at hand.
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
            return Err(self.renumbered());
        }
        Ok(())
    }

    async fn save_pos(&mut self) -> Result<(), FetchError> {
        let (id, folder, pos) = (self.id, self.folder.clone(), self.pos);
        self.db(move |c| fi::set_folder_pos(c, id, &folder, &pos)).await
    }

    /// The folders here the plan needs (made when missing), and whether each
    /// takes tags. A folder that cannot be made or opened here (a name the
    /// server here refuses) is left out with its source folder (the names
    /// returned); the inbox here failing too means the server here is down.
    async fn prepare_targets(&mut self, plan: &[PlanFolder]) -> Result<(bool, HashSet<String>), FetchError> {
        let local = &self.svc.local_imap;
        let mut all_ok = true;
        let mut failed: HashSet<String> = HashSet::new();
        for f in plan {
            let Some(t) = f.target.clone() else { continue };
            if self.tags_ok.contains_key(&t) || failed.contains(&t) {
                continue;
            }
            if f.new_here {
                match local.create_folder(&self.creds, &t).await {
                    Ok(()) => tracing::info!(account = self.id, "Import: made a folder for the source's folders"),
                    // Made meanwhile (or by an earlier run): fine if it can be opened.
                    Err(e) => tracing::debug!(account = self.id, error = %e, "Import: making a folder failed"),
                }
            }
            let permanent = match local.permanent_flags(&self.creds, &t).await {
                Ok(p) => p,
                Err(e) if f.role == Role::Inbox => {
                    return Err(FetchError::new(codes::DELIVERY_FAILED, "The inbox here cannot be opened").with_detail(e.to_string()));
                }
                Err(e) => {
                    tracing::warn!(account = self.id, error = %e, "Import: a folder here could not be made or opened; its source folder is left out");
                    failed.insert(t);
                    continue;
                }
            };
            let ok = permanent.iter().any(|p| p == "\\*");
            all_ok &= ok;
            self.tags_ok.insert(t, ok);
        }
        if !all_ok {
            tracing::info!(account = self.id, "Import: some folders here take no new keywords; their mail is imported without tags");
        }
        let left_out = plan.iter().filter(|f| f.target.as_ref().is_some_and(|t| failed.contains(t))).map(|f| f.display.clone()).collect();
        Ok((all_ok, left_out))
    }

    async fn go(&mut self, rs: &mut RunState) -> Result<Outcome, FetchError> {
        let id = self.id;
        let (job, choices) = self.db(move |c| Ok((fi::get_job(c, id)?, fi::choices(c, id)?))).await?;
        let prefix = job.and_then(|j| j.prefix);
        let here = here(self.svc, &self.creds).await?;
        let listed = self.s()?.list_folders().await?;
        // Chosen folders, and Drafts (counted, not imported).
        let mut plan: Vec<PlanFolder> = import_plan::plan(&listed, &here, prefix.as_deref(), &choices)
            .into_iter()
            .filter(|f| f.chosen || f.role == Role::Drafts)
            .collect();
        let (tags_ok, left_out) = self.prepare_targets(&plan).await?;
        {
            let planned: Vec<String> = plan.iter().map(|f| f.name.clone()).collect();
            let rows: Vec<fi::LeftOut> = plan
                .iter()
                .filter(|f| left_out.contains(&f.display))
                .map(|f| fi::LeftOut { folder: f.name.clone(), display: f.display.clone(), reason: fi::left_out::HERE.into(), detail: None })
                .collect();
            let now = self.clock.now();
            self.db(move |c| {
                fi::keep_left_out(c, id, &planned)?;
                rows.iter().try_for_each(|r| fi::set_left_out(c, id, r, now))
            })
            .await?;
        }
        plan.retain(|f| !left_out.contains(&f.display));
        let mut total = 0u32;
        for f in &plan {
            match self.s()?.examine(&f.name).await {
                Ok(sel) => total += sel.exists,
                Err(e) if e.message.contains("NO") => {}
                Err(e) => return Err(e),
            }
        }
        let now = self.clock.now();
        self.db(move |c| {
            fi::set_total(c, id, total, tags_ok)?;
            fi::set_wait(c, id, None, None, now)?;
            fi::set_error(c, id, None, now)?;
            fi::prune_quiet(c, now - QUIET_KEEP)?;
            fi::prune_bytes(c, now - DAY)
        })
        .await?;
        self.own = own_addresses(self.svc, self.user, &self.account).await;
        // The folders the ongoing fetch reads: what arrives there is its.
        let fetched_by_fetch: HashSet<String> = if self.account.enabled {
            plan.iter()
                .filter(|f| f.role == Role::Inbox || (self.account.fetch_spam && f.role == Role::Junk))
                .map(|f| f.name.clone())
                .collect()
        } else {
            HashSet::new()
        };

        for f in plan {
            if let Some(o) = self.pause_point(rs).await? {
                return Ok(o);
            }
            let upward = !fetched_by_fetch.contains(&f.name);
            if let Some(o) = self.folder(f, upward, rs).await? {
                return Ok(o);
            }
        }

        let now = self.clock.now();
        self.db(move |c| fi::set_state(c, id, state::DONE, now)).await?;
        let (counts, left_out) = self.db(move |c| Ok((fi::counts(c, id)?, fi::left_out_list(c, id)?.len()))).await?;
        tracing::info!(account = id, imported = counts.imported, already_here = counts.already_here, failed = counts.failed, left_out, "Import: done");
        Ok(Outcome::Done)
    }

    /// One source folder: from where it stood down, then what came above.
    async fn folder(&mut self, f: PlanFolder, upward: bool, rs: &mut RunState) -> Result<Option<Outcome>, FetchError> {
        self.folder = f.name.clone();
        self.role = f.role;
        // Drafts have no folder here; the inbox's stands in (nothing goes there).
        self.target = f.target.clone().unwrap_or_else(|| "INBOX".into());
        let sel: Selected = match self.s()?.examine(&f.name).await {
            Ok(sel) => sel,
            Err(e) if e.message.contains("NO") => return self.refused(&f, e, rs).await,
            Err(e) => return Err(e),
        };
        rs.refusals.remove(&f.name);
        let (id, folder) = (self.id, self.folder.clone());
        {
            let folder = folder.clone();
            self.db(move |c| fi::clear_left_out(c, id, &folder)).await?;
        }
        self.pos = match self.db(move |c| fi::folder_pos(c, id, &folder)).await? {
            Some(p) if p.uid_validity == sel.uid_validity => p,
            old => {
                if old.is_some() {
                    tracing::info!(account = id, "Import: a folder was renumbered at the source, going through it again");
                }
                let top = match sel.uid_next {
                    0 => self.s()?.uids_latest(1).await?.last().copied().unwrap_or(0),
                    n => n - 1,
                };
                FolderPos { uid_validity: sel.uid_validity, top_uid: top, cursor: top, asc_after: top }
            }
        };
        self.save_pos().await?;

        // Newest first, from where it stood down to the first message.
        while self.pos.cursor > 0 {
            if let Some(o) = self.pause_point(rs).await? {
                return Ok(Some(o));
            }
            let hi = self.pos.cursor;
            let lo = hi.saturating_sub(WINDOW - 1).max(1);
            let mut uids = self.s()?.search_uids(&format!("UID {lo}:{hi}")).await?;
            uids.retain(|u| (lo..=hi).contains(u));
            uids.sort_unstable_by(|a, b| b.cmp(a));
            uids.dedup();
            for chunk in uids.chunks(BATCH) {
                if let Some(o) = self.pause_point(rs).await? {
                    return Ok(Some(o));
                }
                if let Some(o) = self.batch(chunk, Dir::Down).await? {
                    return Ok(Some(o));
                }
                rs.throttles = 0;
            }
            self.pos.cursor = lo - 1;
            self.save_pos().await?;
        }
        if !upward {
            return Ok(None);
        }

        // Then what was filed above the top while it ran, oldest first.
        let folder = self.folder.clone();
        let sel = self.s()?.examine(&folder).await?;
        if sel.uid_validity != self.pos.uid_validity {
            return Err(self.renumbered());
        }
        let end = sel.uid_next.saturating_sub(1);
        while self.pos.asc_after < end {
            if let Some(o) = self.pause_point(rs).await? {
                return Ok(Some(o));
            }
            let lo = self.pos.asc_after + 1;
            let hi = lo.saturating_add(WINDOW - 1).min(end);
            let mut uids = self.s()?.search_uids(&format!("UID {lo}:{hi}")).await?;
            uids.retain(|u| (lo..=hi).contains(u));
            uids.sort_unstable();
            uids.dedup();
            for chunk in uids.chunks(BATCH) {
                if let Some(o) = self.pause_point(rs).await? {
                    return Ok(Some(o));
                }
                if let Some(o) = self.batch(chunk, Dir::Up).await? {
                    return Ok(Some(o));
                }
            }
            self.pos.asc_after = hi;
            self.save_pos().await?;
        }
        Ok(None)
    }

    /// The source refused to open a folder (a NO to EXAMINE). A limit or a
    /// passing fault waits and tries again; a folder gone since it was listed
    /// is passed; a refusal for good (or one without a reason, a few runs in
    /// a row) leaves the folder out, kept on the job so a finished import
    /// still says it is not complete.
    async fn refused(&mut self, f: &PlanFolder, e: FetchError, rs: &mut RunState) -> Result<Option<Outcome>, FetchError> {
        let kind = refusal(&e);
        if kind == Refusal::Later {
            return Err(e);
        }
        // Gone at the source since it was listed: nothing left to import.
        let listed = self.s()?.list_folders().await?;
        if !listed.iter().any(|l| l.name == f.name) {
            tracing::info!(account = self.id, "Import: a folder was removed at the source while it ran; passed");
            rs.refusals.remove(&f.name);
            let (id, folder) = (self.id, f.name.clone());
            return self.db(move |c| fi::clear_left_out(c, id, &folder)).await.map(|()| None);
        }
        if kind == Refusal::Unknown {
            let n = rs.refusals.entry(f.name.clone()).or_default();
            *n += 1;
            if *n < MAX_TRIES {
                return Err(e);
            }
        }
        rs.refusals.remove(&f.name);
        tracing::warn!(account = self.id, error = %e, "Import: the source refuses to open a folder; left out");
        let row = fi::LeftOut { folder: f.name.clone(), display: f.display.clone(), reason: fi::left_out::SOURCE.into(), detail: Some(short(&e.to_string())) };
        let (id, now) = (self.id, self.clock.now());
        self.db(move |c| fi::set_left_out(c, id, &row, now)).await?;
        Ok(None)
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
        if self.account.auth != "password" && now - self.connected_at >= OAUTH_RECONNECT && !self.folder.is_empty() {
            self.reconnect().await?;
        }
        Ok(None)
    }

    /// The headers of these UIDs; a FETCH that fails is split in halves until
    /// the message is found, which is tried once more before it is given up. A throttling answer waits (the run ends), unless
    /// the same batch got it `POISON_TRIES` times in a row: then it is
    /// split too (`isolating`: answers so on the way are failures, not waits),
    /// so one damaged item cannot stall the import.
    fn metas<'b>(&'b mut self, uids: &'b [u32], isolating: bool) -> Pin<Box<dyn Future<Output = Result<Vec<MetaResult>, FetchError>> + Send + 'b>> {
        Box::pin(async move {
            let e = match self.s()?.fetch_meta(uids).await {
                Ok(v) => {
                    let k = self.poison_key("meta", uids[0]);
                    self.poison.remove(&k);
                    return Ok(v.into_iter().map(Ok).collect());
                }
                Err(e) => e,
            };
            let mut isolating = isolating;
            if !isolating && (is_lockout(&e) || is_throttled(&e)) {
                if !self.poisoned("meta", uids[0]) {
                    return Err(e);
                }
                isolating = true;
            }
            // The session is out of step after a failed command.
            self.reconnect().await?;
            if uids.len() > 1 {
                let (a, b) = uids.split_at(uids.len() / 2);
                let mut out = self.metas(a, isolating).await?;
                out.extend(self.metas(b, isolating).await?);
                return Ok(out);
            }
            // One message: once more on the fresh session (a dropped
            // connection or a timeout is no reason to give it up for good).
            match self.s()?.fetch_meta(uids).await {
                Ok(v) => Ok(v.into_iter().map(Ok).collect()),
                Err(e2) if !isolating && (is_lockout(&e2) || is_throttled(&e2)) => Err(e2),
                Err(e2) => {
                    self.reconnect().await?;
                    Ok(vec![Err((uids[0], e2.to_string()))])
                }
            }
        })
    }

    /// The EMAILIDs of these UIDs (OBJECTID); none when it fails.
    async fn object_ids(&mut self, uids: &[u32]) -> Result<HashMap<u32, String>, FetchError> {
        if !self.objectid || uids.is_empty() {
            return Ok(HashMap::new());
        }
        match self.s()?.fetch_object_ids(uids).await {
            Ok(ids) => Ok(ids),
            // A batch that keeps getting a limit is read without EMAILIDs.
            Err(e) if (is_lockout(&e) || is_throttled(&e)) && !self.poisoned("oid", uids[0]) => Err(e),
            Err(e) => {
                tracing::warn!(account = self.id, error = %e, "Import: EMAILIDs could not be read; this batch is keyed by folder and UID");
                self.reconnect().await?;
                Ok(HashMap::new())
            }
        }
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
        let mut metas = if todo.is_empty() { Vec::new() } else { self.metas(&todo, false).await? };
        let uid_of = |m: &MetaResult| match m {
            Ok(m) => m.uid,
            Err((u, _)) => *u,
        };
        match dir {
            Dir::Down => metas.sort_by_key(|m| std::cmp::Reverse(uid_of(m))),
            Dir::Up => metas.sort_by_key(uid_of),
        }
        let ok: Vec<u32> = metas.iter().filter_map(|m| m.as_ref().ok()).map(|m| m.uid).collect();
        let oids = self.object_ids(&ok).await?;
        let keys: Vec<String> = metas
            .iter()
            .map(|m| {
                let uid = uid_of(m);
                ledger_key(oids.get(&uid).map(String::as_str), &self.folder, validity, uid)
            })
            .collect();
        let fps: Vec<Option<String>> = metas.iter().map(|m| m.as_ref().ok().map(fingerprint)).collect();
        let found = {
            let (keys, folder) = (keys.clone(), self.folder.clone());
            let fps: Vec<String> = fps.iter().flatten().cloned().collect();
            let mids: Vec<String> = metas
                .iter()
                .filter_map(|m| m.as_ref().ok().and_then(|m| super::gmail::message_id(m)).map(str::to_string))
                .collect();
            let uids = ok.clone();
            self.db(move |c| {
                let rows = fi::rows(c, id, &keys)?;
                let by_fp = fi::by_fingerprint(c, id, &folder, &fps)?;
                Ok(Found {
                    delivered: fi::delivered_ids(c, id, &mids)?,
                    tombs: db::fetch_accounts::tombstones(c, &mids)?,
                    elsewhere: fi::imported_from_elsewhere(c, id, &folder, &mids)?,
                    fetched: fi::fetched_uids(c, id, &folder, validity, &uids)?,
                    copies: HashMap::new(),
                    rows,
                    by_fp,
                })
            })
            .await?
        };
        let mut found = found;
        let ask: Vec<String> = metas
            .iter()
            .filter_map(|m| m.as_ref().ok().and_then(|m| super::gmail::message_id(m)).map(str::to_string))
            .filter(|m| !found.delivered.contains(m))
            .collect();
        found.copies = local_copies(self.svc, self.user, Some(&self.creds), &ask, &mut self.searches).await?;

        for ((m, key), fp) in metas.into_iter().zip(keys).zip(fps) {
            if self.stop.load(Ordering::Relaxed) {
                return Ok(Some(Outcome::Stopped));
            }
            let uid = uid_of(&m);
            match (m, fp) {
                (Ok(meta), Some(fp)) => {
                    if let Some(o) = self.one(Msg { meta, key, fp }, &found).await? {
                        return Ok(Some(o));
                    }
                }
                (m, _) => {
                    if !found.rows.contains_key(&key) {
                        let reason = m.err().map(|(_, r)| r).unwrap_or_default();
                        let e = ImportEntry { result: format!("failed: could not be read ({})", short(&reason_of(&reason))), ..self.entry(uid, key, None) };
                        self.db(move |c| fi::record(c, &e)).await?;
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
    fn entry(&self, uid: u32, key: String, meta: Option<&RemoteMeta>) -> ImportEntry {
        ImportEntry {
            account_id: self.id,
            remote_folder: self.folder.clone(),
            remote_uid: uid,
            uid_validity: self.pos.uid_validity,
            key,
            gm_msgid: None,
            message_id: meta.and_then(super::gmail::message_id).map(str::to_string),
            size: meta.map(|m| m.size).unwrap_or(0),
            at: self.clock.now(),
            result: String::new(),
            local_folder: None,
            local_uid: None,
        }
    }

    async fn record(&mut self, e: ImportEntry, fp: &str) -> Result<(), FetchError> {
        let fp = fp.to_string();
        self.db(move |c| fi::record_fp(c, &e, &fp)).await
    }

    /// Whether a message whose APPEND may have happened is in `folder` here
    /// (by its `X-Rave-Import-Id:` header): its UID there.
    async fn find_here(&mut self, folder: &str, key: &str) -> Option<u32> {
        let id = self.svc.import_id(self.user, self.id, key);
        let uids = self.svc.local_imap.find_uids_by_header(&self.creds, folder, IMPORT_ID_HEADER, &id).await.ok()?;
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

    /// A message claimed before a crash: settled as imported when it arrived.
    async fn arrived(&mut self, m: &Msg, key: &str, folder: Option<String>) -> Result<bool, FetchError> {
        let folder = folder.unwrap_or_else(|| self.target.clone());
        let Some(here) = self.find_here(&folder, key).await else { return Ok(false) };
        self.quiet(&folder, Some(here), None).await?;
        let mut e = ImportEntry { result: result::IMPORT.into(), ..self.entry(m.meta.uid, key.to_string(), Some(&m.meta)) };
        (e.local_folder, e.local_uid) = (Some(folder), Some(here));
        self.record(e, &m.fp).await?;
        Ok(true)
    }

    /// One message: skip it, record why, or import it.
    async fn one(&mut self, mut m: Msg, found: &Found) -> Result<Option<Outcome>, FetchError> {
        let uid = m.meta.uid;
        let mid = super::gmail::message_id(&m.meta).map(str::to_string);
        let deleted_at_source = m.meta.flags.iter().any(|f| f.eq_ignore_ascii_case("\\Deleted"));
        match found.rows.get(&m.key) {
            // Skipped as deleted at the source, and undeleted there since: anew.
            Some((r, _)) if r == result::DELETED_AT_SOURCE && !deleted_at_source => {
                let (id, key) = (self.id, m.key.clone());
                self.db(move |c| fi::forget_deleted_at_source(c, id, &key)).await?;
            }
            Some((r, _)) if r != result::PENDING => return Ok(None),
            Some((_, folder)) => {
                // Begun but not confirmed (a crash in between): did it arrive?
                let (key, folder) = (m.key.clone(), folder.clone());
                if self.arrived(&m, &key, folder).await? {
                    return Ok(None);
                }
            }
            None => {
                // The folder renumbered at the source: its earlier row, by fingerprint.
                if let Some(row) = found.by_fp.get(&m.fp).filter(|r| r.key != m.key && r.uid_validity != self.pos.uid_validity) {
                    let (id, old, new, validity) = (self.id, row.key.clone(), m.key.clone(), self.pos.uid_validity);
                    let moved = new.clone();
                    if self.db(move |c| fi::rekey(c, id, &old, &moved, validity, uid)).await? {
                        if row.result != result::PENDING {
                            return Ok(None);
                        }
                        if self.arrived(&m, &new, row.local_folder.clone()).await? {
                            return Ok(None);
                        }
                    }
                    // The new key had a row already: that one counts.
                    else {
                        return Ok(None);
                    }
                }
            }
        }
        let base = self.entry(uid, m.key.clone(), Some(&m.meta));
        let settle = |result: &str| ImportEntry { result: result.to_string(), ..base.clone() };
        // Marked deleted at the source (a client that purges later): not live mail.
        if deleted_at_source {
            self.record(settle(result::DELETED_AT_SOURCE), &m.fp).await?;
            return Ok(None);
        }
        if self.role == Role::Drafts || m.meta.flags.iter().any(|f| f.eq_ignore_ascii_case("\\Draft")) {
            self.record(settle(result::DRAFT), &m.fp).await?;
            return Ok(None);
        }
        if found.fetched.contains(&uid) {
            self.record(settle(result::LOCAL), &m.fp).await?;
            return Ok(None);
        }
        if let Some(id) = &mid {
            let no_one = HashSet::new();
            let deleted = found
                .tombs
                .get(id)
                .is_some_and(|t| t.iter().any(|(c, deliberate)| *deliberate && same_message(&m.meta, std::slice::from_ref(c), &no_one, false)));
            if deleted {
                self.record(settle(result::DELETED_HERE), &m.fp).await?;
                return Ok(None);
            }
            if found.delivered.contains(id) {
                self.record(settle(result::LOCAL), &m.fp).await?;
                return Ok(None);
            }
            // A copy this import made from another source folder is not mail that was here.
            let mine = found.elsewhere.get(id);
            let copies: Vec<LocalCopy> = found
                .copies
                .get(id)
                .map(|c| c.iter().filter(|c| mine.is_none_or(|f| !f.contains(&c.folder))).cloned().collect())
                .unwrap_or_default();
            if same_message(&m.meta, &copies, &self.own, self.role == Role::Sent) {
                self.record(settle(result::LOCAL), &m.fp).await?;
                return Ok(None);
            }
            // The user's own mail with its copy here outside Sent: the
            // same message, but not recorded (see `cycle`).
            if same_message(&m.meta, &copies, &no_one, false) {
                return Ok(None);
            }
        }
        if m.meta.size > self.svc.max_message_bytes {
            self.record(settle(&too_large(m.meta.size)), &m.fp).await?;
            return Ok(None);
        }
        m.meta.flags.retain(|f| !f.eq_ignore_ascii_case("\\Recent"));
        self.deliver(m, mid).await
    }

    async fn deliver(&mut self, m: Msg, mid: Option<String>) -> Result<Option<Outcome>, FetchError> {
        let (uid, size, id) = (m.meta.uid, m.meta.size, self.id);
        let now = self.clock.now();
        if let Some(until) = budget_wait(self.svc, self.user, id, now, size as u64).await? {
            return Ok(Some(Outcome::Wait { until, reason: "budget" }));
        }
        let target = self.target.clone();
        // The INBOX fetch takes the same lock: never both on one message.
        let lock = self.svc.account_lock(self.user, id);
        let _one = lock.lock().await;
        let base = ImportEntry { local_folder: Some(target.clone()), ..self.entry(uid, m.key.clone(), Some(&m.meta)) };
        let settle = |result: &str| ImportEntry { result: result.to_string(), at: base.at, ..base.clone() };
        {
            let (folder, validity, mid, fp) = (self.folder.clone(), self.pos.uid_validity, mid.clone(), m.fp.clone());
            let known = self
                .db(move |c| {
                    Ok(fi::fetched_uids(c, id, &folder, validity, &[uid])?.contains(&uid)
                        || mid.is_some_and(|m| fi::known_for_folder(c, id, &folder, &m, size, &fp).unwrap_or(false)))
                })
                .await?;
            if known {
                self.record(settle(result::LOCAL), &m.fp).await?;
                return Ok(None);
            }
        }
        let (claim, fp) = (settle(result::PENDING), m.fp.clone());
        self.db(move |c| fi::begin_fp(c, &claim, &fp).map(|_| ())).await?;
        // Quiet before it arrives: the sync may see it before the APPEND returns.
        self.quiet(&target, None, mid.as_deref()).await?;

        let permit = self.svc.downloads.clone().acquire_owned().await.map_err(|_| FetchError::new(codes::PROTOCOL, "shutting down"))?;
        let raw = match self.download(uid).await? {
            Download::Raw(raw) => raw,
            Download::TooLarge => {
                self.record(settle(&too_large(self.svc.max_message_bytes.saturating_add(1))), &m.fp).await?;
                return Ok(None);
            }
            Download::Gone => {
                let k = m.key.clone();
                self.db(move |c| fi::forget_pending(c, id, &k)).await?;
                return Ok(None);
            }
            Download::Failed(why) => {
                self.record(settle(&format!("failed: could not be downloaded ({})", short(&why))), &m.fp).await?;
                return Ok(None);
            }
        };
        let (bytes, at) = (raw.len() as u64, self.clock.now());
        self.db(move |c| fi::log_bytes(c, id, at, bytes)).await?;

        let mut message = super::deliver::fetched_from_header(&self.account.name);
        message.extend(format!("{IMPORT_ID_HEADER}: {}\r\n", self.svc.import_id(self.user, self.id, &m.key)).into_bytes());
        message.extend_from_slice(&raw);
        drop(raw);
        let flags = import_flags(&m.meta, self.tags_ok.get(&target).copied().unwrap_or(false));
        let flag_refs: Vec<&str> = flags.iter().map(String::as_str).collect();
        let date = m.meta.internal_date.as_ref().map(super::deliver::imap_internal_date);
        let mut last = String::new();
        for attempt in 1..=MAX_TRIES {
            if attempt > 1
                && let Some(here) = self.find_here(&target, &m.key).await
            {
                // The last try arrived after all.
                return self.stored(settle(result::IMPORT), &m.fp, &target, Some(here)).await.map(|()| None);
            }
            match self.svc.local_imap.append_import(&self.creds, &target, &message, &flag_refs, date.as_deref()).await {
                Ok(here) => {
                    drop(permit);
                    self.svc.db.stats().messages(self.user, crate::internal_stats::Key::MailImported, crate::internal_stats::Key::MailImportedBytes, 1, bytes);
                    return self.stored(settle(result::IMPORT), &m.fp, &target, here).await.map(|()| None);
                }
                Err(crate::imap::error::ImapError::AuthenticationFailed) => {
                    self.svc.session_rejected(self.user, &self.creds.password);
                    let k = m.key.clone();
                    self.db(move |c| fi::forget_pending(c, id, &k)).await?;
                    return Err(FetchError::new(codes::NEEDS_LOGIN, "This server rejected your stored login"));
                }
                Err(e) => {
                    let text = e.to_string();
                    if crate::error::mentions_quota(&text) {
                        let k = m.key.clone();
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
        self.record(settle(&format!("failed: refused here ({})", short(&last))), &m.fp).await?;
        Ok(None)
    }

    async fn stored(&mut self, mut e: ImportEntry, fp: &str, folder: &str, here: Option<u32>) -> Result<(), FetchError> {
        if let Some(uid) = here {
            self.quiet(folder, Some(uid), None).await?;
        }
        e.local_uid = here;
        self.record(e, fp).await
    }

    /// Download one message, reconnecting after a failure; a message that
    /// keeps failing (while the connection works) is given up.
    async fn download(&mut self, uid: u32) -> Result<Download, FetchError> {
        let max = self.svc.max_message_bytes;
        loop {
            let e = match self.s()?.fetch_raw(uid, max).await {
                Ok(Some(raw)) => {
                    let k = self.poison_key("body", uid);
                    self.poison.remove(&k);
                    return Ok(Download::Raw(raw));
                }
                Ok(None) => return Ok(Download::TooLarge),
                Err(e) => e,
            };
            let limited = is_lockout(&e) || is_throttled(&e);
            if limited && !self.poisoned("body", uid) {
                return Err(e);
            }
            // A failed command leaves the session out of step.
            self.reconnect().await?;
            if limited {
                // Answered with a limit every time: a damaged item.
                self.tries.remove(&uid);
                return Ok(Download::Failed(e.to_string()));
            }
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
}

/// What a NO to EXAMINE says.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Refusal {
    /// A limit or a passing fault (RFC 5530 `[UNAVAILABLE]`, `[LIMIT]`,
    /// `[INUSE]`, `[SERVERBUG]`, connection limits): try again later.
    Later,
    /// For good: `[NOPERM]`, `[CANNOT]`, `[NONEXISTENT]`, `[CONTACTADMIN]`, ...
    Never,
    /// No reason given: tried again a few times.
    Unknown,
}

fn refusal(e: &FetchError) -> Refusal {
    let text = format!("{} {}", e.message, e.detail.as_deref().unwrap_or("")).to_ascii_uppercase();
    if is_lockout(e) || is_throttled(e) || ["[SERVERBUG]", "[EXPUNGEISSUED]", "TEMPORAR"].iter().any(|k| text.contains(k)) {
        Refusal::Later
    } else if ["[NOPERM]", "[CANNOT]", "[NONEXISTENT]", "[CONTACTADMIN]", "[PRIVACYREQUIRED]", "[AUTHORIZATIONFAILED]", "[CLIENTBUG]"]
        .iter()
        .any(|k| text.contains(k))
    {
        Refusal::Never
    } else {
        Refusal::Unknown
    }
}

/// Why a message could not be read, for the ledger.
fn reason_of(reason: &str) -> String {
    if reason.is_empty() { "unreadable".into() } else { reason.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(flags: &[&str]) -> RemoteMeta {
        RemoteMeta {
            uid: 7,
            size: 1234,
            internal_date: None,
            flags: flags.iter().map(|f| f.to_string()).collect(),
            message_id: Some("<a@example.com>".into()),
            date: "Mon, 1 Dec 2025 10:00:00 +0100".into(),
            from: "alice@example.com".into(),
            subject: "Hi".into(),
        }
    }

    #[test]
    fn keys_fingerprints_and_ids() {
        assert_eq!(ledger_key(None, "Work/Clients", 5, 9), "imp:5:9:Work/Clients");
        assert_eq!(ledger_key(Some("M1a"), "Work", 5, 9), "imp:oid:M1a");
        let a = meta(&[]);
        assert_eq!(fingerprint(&a), fingerprint(&RemoteMeta { uid: 99, flags: vec!["\\Seen".into()], ..a.clone() }), "UID and flags do not count");
        assert_ne!(fingerprint(&a), fingerprint(&RemoteMeta { size: 1235, ..a.clone() }));
        assert_ne!(fingerprint(&a), fingerprint(&RemoteMeta { date: "Tue, 2 Dec 2025 10:00:00 +0100".into(), ..a.clone() }));
        assert_ne!(fingerprint(&a), fingerprint(&RemoteMeta { message_id: Some("<b@example.com>".into()), ..a.clone() }));
        let k = import_key(&[3u8; 32]);
        let id = import_id(&k, "u1", 4, "imp:5:9:Work");
        assert_eq!(id.len(), 24);
        assert!(id.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(id, import_id(&k, "u1", 4, "imp:5:9:Work"));
        // Another account, user or server: another id for the same folder and UID.
        assert_ne!(id, import_id(&k, "u1", 5, "imp:5:9:Work"));
        assert_ne!(id, import_id(&k, "u2", 4, "imp:5:9:Work"));
        assert_ne!(id, import_id(&import_key(&[4u8; 32]), "u1", 4, "imp:5:9:Work"));
        // Not the plain hash it was (anyone could compute that).
        let plain: String = Sha256::digest(b"imp:5:9:Work").iter().take(12).map(|b| format!("{b:02x}")).collect();
        assert_ne!(id, plain);
    }

    #[test]
    fn refusals_to_open_a_folder() {
        let no = |t: &str| FetchError::new(codes::PROTOCOL, &format!("Protocol error: NO: {t}"));
        for t in ["[UNAVAILABLE] Try later", "[LIMIT] Too many", "[INUSE] Mailbox locked", "[SERVERBUG] Internal error", "Server Unavailable. 15", "Temporary failure"] {
            assert_eq!(refusal(&no(t)), Refusal::Later, "{t}");
        }
        for t in ["[NOPERM] Access denied", "[CANNOT] Not a mailbox", "[NONEXISTENT] No such mailbox"] {
            assert_eq!(refusal(&no(t)), Refusal::Never, "{t}");
        }
        assert_eq!(refusal(&no("Mailbox cannot be opened")), Refusal::Unknown);
    }

    #[test]
    fn flags_and_keywords_carry_over() {
        let m = meta(&["\\Seen", "\\Answered", "\\Recent", "$Forwarded", "$label2", "Kunder", "$Junk", "bad\"kw"]);
        assert_eq!(import_flags(&m, false), vec!["\\Seen", "\\Answered"]);
        assert_eq!(import_flags(&m, true), vec!["\\Seen", "\\Answered", "$label2", "Kunder"]);
    }
}
