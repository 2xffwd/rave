//! Remove imported mail at the source (#36): after "Import the whole account",
//! move the originals of imported messages to the source's trash, a batch of
//! folders at a time, only after the user saw a preview and confirmed it.
//!
//! - Which messages: the account's import rows (`import`: appended here by the
//!   import; `local`: found here by it) whose copy here is in Rave's cache,
//!   outside the Trash, at about the same size, with a Message-ID no other
//!   imported message of the account has. Everything else stays at the
//!   source and is counted as skipped in the preview: not imported (failed,
//!   too large, drafts, deleted here before), no Message-ID (its copy here
//!   cannot be checked), ambiguous (two imported messages with one ID), not
//!   here (the copy here is gone, in the Trash, or another size).
//! - Preview: per folder here (where each copy is now), the verified and the
//!   skipped messages. It reads Rave's records only and changes nothing.
//! - Batch: the user picks folders and confirms with the preview's `token`
//!   (a hash of the verified messages it showed; anything verified since or
//!   no longer, in any folder, means something changed, and nothing starts).
//!   The verified messages in those folders are queued (`cleanup_queued`),
//!   and only they: mail imported later, other folders and failed imports are
//!   never touched.
//! - Each message is checked at the source right before it is moved: the
//!   folder's UIDVALIDITY as at the import, the message at that UID with the
//!   same Gmail id (X-GM-MSGID), Message-ID and size, and a copy here that is
//!   the same message (sender, Date, about the size; `matching`), found on
//!   the mailbox here over IMAP right then, not only in Rave's cache. One that
//!   fails a check stays at the source ("skipped": changed, ambiguous, not
//!   here) and can be chosen again later; one no longer there is "gone".
//! - How: moved to the source's `\Trash` folder, else the one the user
//!   picked as its trash (`cleanup::trash_for`, checked to be there at each
//!   run), by UID MOVE, or COPY + UID EXPUNGE with UIDPLUS (Gmail: from All
//!   Mail, so every label goes; Gmail empties its trash after 30 days).
//!   Without a trash folder (none marked, none picked, the picked one gone),
//!   or on a server with neither MOVE nor UIDPLUS, nothing is moved (the
//!   batch stops with an error): imported mail is never expunged outright,
//!   and no other message is touched. The copies here stay.
//! - Progress: each message's result is written right after its chunk was
//!   moved. A batch cut off (a dropped connection, a restart) goes on where it
//!   stood: what was moved but not recorded is no longer at the source and is
//!   recorded as gone, never moved twice. Stop ends the batch; what was not
//!   moved yet stays at the source: it is checked again right before each
//!   chunk's move (after waiting for the account), and what was moved
//!   anyway is still recorded. Pointing the account at another server or
//!   login ends the batch too (`settle_stale`).

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Notify;

use super::cleanup::trash_for;
use super::import::is_lockout;
use super::matching::{own_addresses, same_message};
use super::remote::{can_move, move_unsupported, uid_set, GmailMeta, RemoteMeta, RemoteSession};
use super::{codes, now, FetchError, FetchService};
use crate::db;
use crate::db::fetch_accounts::{FetchAccount, LocalCopy};
use crate::db::import_cleanup::{self as ic, outcome, state, Batch, Preview, Refused};

/// Messages checked and moved at a time.
pub const CHUNK: usize = 100;
const BACKOFF_FIRST: i64 = 60;
const BACKOFF_MAX: i64 = 30 * 60;
const LOCKOUT_WAIT: i64 = 3600;

/// How a run of a batch ended.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Done,
    Stopped,
    Failed(FetchError),
    /// Run again at this time (Unix seconds).
    Wait(i64),
}

/// The preview and the account's batch, if any.
#[derive(Debug, Clone, serde::Serialize, PartialEq)]
pub struct View {
    pub preview: Preview,
    pub batch: Option<Batch>,
}

async fn dbq<T: Send + 'static>(
    svc: &FetchService,
    user: &str,
    f: impl FnOnce(&rusqlite::Connection) -> Result<T, String> + Send + 'static,
) -> Result<T, FetchError> {
    db::pool::with_user_db(&svc.db, user, f).await.map_err(|e| FetchError::new(codes::PROTOCOL, &e))
}

/// What can go at the source, by folder here; changes nothing.
pub async fn view(svc: &FetchService, user: &str, id: i64) -> Result<View, FetchError> {
    svc.load_fetchable(user, id).await?;
    dbq(svc, user, move |c| Ok(View { preview: ic::preview(c, id)?, batch: ic::get(c, id)? })).await
}

/// One run of the account's batch: connect, check and move until it is done,
/// stopped or has to wait. `failures` counts failed runs in a row.
pub async fn run_once(svc: &FetchService, user: &str, id: i64, stop: &AtomicBool, failures: &mut u32) -> Outcome {
    let e = match run(svc, user, id, stop).await {
        Ok(o) => {
            *failures = 0;
            return o;
        }
        Err(e) => e,
    };
    let at = now();
    if e.is_auth() || e.code == codes::OWN_MAILBOX || e.code == codes::INVALID {
        tracing::warn!(account = id, error = %e, "Other accounts: removing imported mail at the source stopped");
        let text = e.to_string();
        let _ = dbq(svc, user, move |c| ic::finish(c, id, state::ERROR, Some(&text), at)).await;
        return Outcome::Failed(e);
    }
    let wait = if is_lockout(&e) {
        LOCKOUT_WAIT
    } else {
        *failures += 1;
        (BACKOFF_FIRST << (*failures - 1).min(5)).min(BACKOFF_MAX)
    };
    tracing::warn!(account = id, error = %e, wait_secs = wait, "Other accounts: removing imported mail at the source waits");
    let text = e.to_string();
    let _ = dbq(svc, user, move |c| ic::set_wait(c, id, Some(at + wait), Some(&text), at)).await;
    Outcome::Wait(at + wait)
}

async fn run(svc: &FetchService, user: &str, id: i64, stop: &AtomicBool) -> Result<Outcome, FetchError> {
    let batch = dbq(svc, user, move |c| ic::get(c, id)).await?;
    if batch.is_none_or(|b| b.state != state::RUNNING) || stop.load(Ordering::Relaxed) {
        return Ok(Outcome::Stopped);
    }
    let account = svc.load_fetchable(user, id).await?;
    let login = svc.login_for(user, &account).await?;
    let mut session = svc.connector.connect(&login).await?;
    let result = go(svc, user, &account, session.as_mut(), stop).await;
    session.logout().await;
    result
}

async fn go(svc: &FetchService, user: &str, account: &FetchAccount, session: &mut dyn RemoteSession, stop: &AtomicBool) -> Result<Outcome, FetchError> {
    let id = account.id;
    let folders = session.list_folders().await?;
    let trash = match trash_for(&folders, account.trash_folder.as_deref()) {
        Ok(t) => t,
        Err(why) => {
            let e = if why == db::fetch_accounts::mirror::blocked::TRASH_MISSING {
                FetchError::new(codes::TRASH_MISSING, "The folder picked as the account's trash is gone; imported mail is not deleted outright")
            } else {
                FetchError::new(codes::NO_TRASH, "The account has no trash folder; imported mail is not deleted outright")
            };
            let (text, at) = (e.to_string(), now());
            dbq(svc, user, move |c| ic::finish(c, id, state::ERROR, Some(&text), at)).await?;
            return Ok(Outcome::Failed(e));
        }
    };
    if !can_move(session).await? {
        let e = move_unsupported();
        let (text, at) = (e.to_string(), now());
        dbq(svc, user, move |c| ic::finish(c, id, state::ERROR, Some(&text), at)).await?;
        return Ok(Outcome::Failed(e));
    }
    // The copies here are looked up on the mailbox here before each move.
    let creds = svc
        .local_login(user)
        .ok_or_else(|| FetchError::new(codes::PROTOCOL, "Not signed in to the mailbox here: the copies cannot be checked yet"))?;
    {
        let t = trash.clone();
        dbq(svc, user, move |c| ic::set_trash(c, id, &t)).await?;
    }
    let listed: HashSet<String> = folders.iter().filter(|f| !f.has("\\Noselect")).map(|f| f.name.clone()).collect();
    let gmail = session.capabilities().await?.iter().any(|c| c == "X-GM-EXT-1");
    let own = own_addresses(svc, user, account).await;
    loop {
        if stopped(svc, user, id, stop).await? {
            return Ok(Outcome::Stopped);
        }
        let mut rows = dbq(svc, user, move |c| ic::next(c, id, CHUNK)).await?;
        if rows.is_empty() {
            let at = now();
            // Only a batch still running is done (a Stop may have just ended it).
            dbq(svc, user, move |c| ic::complete(c, id, at)).await?;
            return Ok(Outcome::Done);
        }
        // One source folder at a time.
        let folder = rows[0].remote_folder.clone();
        rows.retain(|r| r.remote_folder == folder);
        let mut results: Vec<(i64, &'static str)> = Vec::new();
        let mut stopped_here = false;
        if folder == trash || !listed.contains(&folder) {
            results.extend(rows.iter().map(|r| (r.ledger_id, outcome::CHANGED)));
        } else {
            let selected = session.select(&folder).await?;
            let (same_numbers, renumbered): (Vec<_>, Vec<_>) = rows.into_iter().partition(|r| r.uid_validity == selected.uid_validity);
            results.extend(renumbered.iter().map(|r| (r.ledger_id, outcome::CHANGED)));
            let uids: Vec<u32> = same_numbers.iter().map(|r| r.remote_uid).collect();
            let metas: HashMap<u32, GmailMeta> = if uids.is_empty() {
                HashMap::new()
            } else if gmail {
                session.fetch_gmail_meta(&uids, false).await?.into_iter().map(|g| (g.meta.uid, g)).collect()
            } else {
                let metas = session.fetch_meta(&uids).await?;
                metas.into_iter().map(|m| (m.uid, GmailMeta { meta: m, msgid: None, thrid: None, labels: None })).collect()
            };
            let ids: Vec<String> = same_numbers.iter().filter_map(|r| r.message_id.clone()).collect();
            let copies = dbq(svc, user, move |c| ic::copies_outside_trash(c, &ids)).await?;
            let checks: Vec<(i64, String)> = same_numbers.iter().filter_map(|r| r.message_id.clone().map(|m| (r.ledger_id, m))).collect();
            let shared: HashSet<i64> = dbq(svc, user, move |c| {
                let mut out = HashSet::new();
                for (lid, mid) in &checks {
                    if ic::id_shared(c, id, *lid, mid)? {
                        out.insert(*lid);
                    }
                }
                Ok(out)
            })
            .await?;
            let no_one = HashSet::new();
            let mut to_move: Vec<(u32, i64)> = Vec::new();
            for r in &same_numbers {
                let Some(g) = metas.get(&r.remote_uid) else {
                    results.push((r.ledger_id, outcome::GONE));
                    continue;
                };
                let changed = (gmail && r.gm_msgid.is_some() && g.msgid.map(|m| m.to_string()) != r.gm_msgid)
                    || r.message_id.is_none()
                    || g.meta.message_id != r.message_id
                    || (r.size != 0 && r.size != g.meta.size);
                if changed {
                    results.push((r.ledger_id, outcome::CHANGED));
                    continue;
                }
                if shared.contains(&r.ledger_id) {
                    results.push((r.ledger_id, outcome::AMBIGUOUS));
                    continue;
                }
                // Appended by the import from this very message: its copy needs no
                // own-address rule. Found here by the import: as cleanup checks it.
                let own_rule = if r.result == db::fetch_import::result::IMPORT { &no_one } else { &own };
                // The copy in Rave's cache that is this message, then that copy
                // on the mailbox here (a cache can be stale).
                let cached: Vec<LocalCopy> = r
                    .message_id
                    .as_ref()
                    .and_then(|m| copies.get(m))
                    .map(|c| c.iter().filter(|c| same_message(&g.meta, std::slice::from_ref(*c), own_rule, false)).cloned().collect())
                    .unwrap_or_default();
                let here = match (&r.message_id, cached.is_empty()) {
                    (Some(mid), false) => on_mailbox_here(svc, &creds, &cached, mid, &g.meta, own_rule).await?,
                    _ => false,
                };
                if !here {
                    results.push((r.ledger_id, outcome::NOT_HERE));
                    continue;
                }
                to_move.push((r.remote_uid, r.ledger_id));
            }
            if !to_move.is_empty() {
                // Not while the account's fetch (or the import) is at a message.
                let lock = svc.account_lock(user, id);
                let _one = lock.lock().await;
                // Stopped (or ended) while this chunk was checked or waited for
                // the account: nothing more is moved.
                if stopped(svc, user, id, stop).await? {
                    stopped_here = true;
                } else {
                    let uids: Vec<u32> = to_move.iter().map(|(u, _)| *u).collect();
                    session.move_to(&uids, &trash).await?;
                    svc.db.stats().messages(user, crate::internal_stats::Key::SourceRemoved, crate::internal_stats::Key::SourceRemovedBytes, uids.len() as u64, uids.iter().filter_map(|u| metas.get(u)).map(|g| u64::from(g.meta.size)).sum());
                    results.extend(to_move.iter().map(|(_, lid)| (*lid, outcome::MOVED)));
                }
            }
        }
        let at = now();
        // Moved and gone are recorded even when the batch was stopped meanwhile.
        dbq(svc, user, move |c| ic::record(c, id, &results, at)).await?;
        if stopped_here {
            return Ok(Outcome::Stopped);
        }
    }
}

/// Whether the batch is to stop: Stop pressed, or it no longer runs (stopped
/// through another way in, ended by a change of the account's server).
async fn stopped(svc: &FetchService, user: &str, id: i64, stop: &AtomicBool) -> Result<bool, FetchError> {
    if stop.load(Ordering::Relaxed) {
        return Ok(true);
    }
    let batch = dbq(svc, user, move |c| ic::get(c, id)).await?;
    Ok(batch.is_none_or(|b| b.state != state::RUNNING))
}

/// Whether the mailbox here has the copy now: looked up by Message-ID in
/// each folder Rave's cache has it in, and the same message as `meta` at the
/// source (sender, Date, about the size). A failed look-up fails the run (it
/// is tried again later), never counts as found.
async fn on_mailbox_here(
    svc: &FetchService,
    creds: &crate::imap::client::ImapCredentials,
    cached: &[LocalCopy],
    message_id: &str,
    meta: &RemoteMeta,
    own: &HashSet<String>,
) -> Result<bool, FetchError> {
    let local = |e: crate::imap::error::ImapError| FetchError::new(codes::PROTOCOL, &format!("The mailbox here: {e}"));
    let mut folders: Vec<&LocalCopy> = Vec::new();
    for c in cached {
        if !folders.iter().any(|f| f.folder == c.folder) {
            folders.push(c);
        }
    }
    for c in folders {
        let uids = svc.local_imap.find_uids_by_message_id(creds, &c.folder, message_id).await.map_err(local)?;
        if uids.is_empty() {
            continue;
        }
        let headers = svc.local_imap.fetch_headers_basic(creds, &c.folder, &uid_set(&uids)).await.map_err(local)?;
        let found: Vec<LocalCopy> = headers
            .into_iter()
            .filter(|h| h.message_id.as_deref() == Some(message_id))
            .map(|h| LocalCopy {
                folder: c.folder.clone(),
                from: h.from.first().map(|a| a.address.to_lowercase()).unwrap_or_default(),
                date_epoch: h.date_epoch,
                size: h.size,
                sent: c.sent,
            })
            .collect();
        if same_message(meta, &found, own, false) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// A running batch: stopped through `stop` + `wake`.
pub struct Task {
    stop: Arc<AtomicBool>,
    wake: Arc<Notify>,
    handle: tokio::task::JoinHandle<()>,
}

impl Task {
    pub fn abort(&self) {
        self.handle.abort();
    }
}

impl FetchService {
    /// Confirm a batch: move the originals of the verified imported messages
    /// in `folders` (here) to the source's trash, in the background.
    /// `token` is the preview's: the verified messages the user saw.
    pub async fn source_cleanup_start(self: &Arc<Self>, user: &str, id: i64, folders: Vec<String>, token: String) -> Result<u32, FetchError> {
        self.load_fetchable(user, id).await?;
        let at = now();
        let started = dbq(self, user, move |c| ic::start(c, id, &folders, &token, at)).await?;
        let n = match started {
            Ok(n) => n,
            Err(Refused::Busy) => return Err(FetchError::new(codes::SOURCE_CLEANUP_BUSY, "Imported mail of this account is being removed at the source already")),
            Err(Refused::Nothing) => return Err(FetchError::new(codes::SOURCE_CLEANUP_NOTHING, "Nothing in those folders can be removed at the source")),
            Err(Refused::Changed { now }) => {
                return Err(FetchError::new(codes::SOURCE_CLEANUP_CHANGED, "The imported mail changed since the preview; look again").with_detail(now.to_string()));
            }
        };
        self.workers.users.lock().unwrap().insert(user.to_string());
        if let Some(old) = self.workers.source_cleanups.lock().unwrap().remove(&(user.to_string(), id)) {
            old.abort();
        }
        self.ensure_source_cleanup(user, id);
        Ok(n)
    }

    /// Stop the account's batch: what was not moved yet stays at the source.
    pub async fn source_cleanup_stop(&self, user: &str, id: i64) -> Result<(), FetchError> {
        let at = now();
        dbq(self, user, move |c| match ic::get(c, id)? {
            Some(b) if b.state == state::RUNNING => ic::finish(c, id, state::STOPPED, None, at),
            _ => Ok(()),
        })
        .await?;
        if let Some(t) = self.workers.source_cleanups.lock().unwrap().get(&(user.to_string(), id)) {
            t.stop.store(true, Ordering::Relaxed);
            t.wake.notify_one();
        }
        Ok(())
    }

    /// Keep a task running for a running batch (also after a restart).
    pub(super) fn ensure_source_cleanup(self: &Arc<Self>, user: &str, id: i64) {
        let key = (user.to_string(), id);
        let mut tasks = self.workers.source_cleanups.lock().unwrap();
        if tasks.get(&key).is_some_and(|t| !t.handle.is_finished()) {
            return;
        }
        let (stop, wake) = (Arc::new(AtomicBool::new(false)), Arc::new(Notify::new()));
        let svc = Arc::clone(self);
        let (u, s, w) = (user.to_string(), Arc::clone(&stop), Arc::clone(&wake));
        let handle = tokio::spawn(async move { svc.source_cleanup_task(u, id, s, w).await });
        tasks.insert(key, Task { stop, wake, handle });
    }

    async fn source_cleanup_task(self: Arc<Self>, user: String, id: i64, stop: Arc<AtomicBool>, wake: Arc<Notify>) {
        let mut failures = 0u32;
        loop {
            if self.db.gate().is_closed(&user) || stop.load(Ordering::Relaxed) {
                return;
            }
            match run_once(&self, &user, id, &stop, &mut failures).await {
                Outcome::Wait(until) => {
                    let secs = (until - now()).clamp(1, 24 * 3600) as u64;
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_secs(secs)) => {}
                        _ = wake.notified() => {}
                    }
                }
                _ => return,
            }
        }
    }
}
