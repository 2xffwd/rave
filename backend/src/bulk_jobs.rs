//! "Select all N matching": one action over every message of a folder list or
//! a search, run as a background job (a `tag_jobs` row of kind `bulk:<action>`,
//! see `crate::tag_jobs`), so it survives a restart, reports its progress over
//! the WebSocket and can be stopped after any batch.
//!
//! The set is fixed when the job starts (`crate::routes::bulk_jobs`): per
//! folder, the UIDs to act on, kept compactly as an IMAP sequence set. Each
//! step works through its UIDs in batches of [`BATCH`]; the plan records how
//! far it got, so a resumed job goes on from there. Running a batch twice is
//! harmless: flags and keywords are set to the same value, and a message that
//! was moved or deleted already is no longer there (IMAP skips unknown UIDs).
//!
//! Moves (archive, move, trash, spam) note where each message went (the
//! server's COPYUID, UIDPLUS): the job can be undone by moving them back,
//! as a single move can. What the server did not report cannot be moved
//! back: the job then says how many of the moved messages its undo takes
//! ([`UndoInfo`]). Flags, tags and deleting for good have no undo, as the
//! single actions have none.
//!
//! UIDs only mean something while the folder's UIDVALIDITY stays: each step
//! keeps the value its UIDs belong to, and the job checks it before every
//! batch (and Undo before it starts). When the server renumbered a folder
//! the job stops with an error instead of acting on other messages.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::db;
use crate::db::tag_jobs::JobFailure;
use crate::imap::client::ImapError;
use crate::tag_jobs::{cancelled, db_call, folders_changed, moved_in_cache, progress, save_plan, stops_job, timed, Ended, JobCtx, JobPlan};

/// Messages per IMAP command.
pub const BATCH: usize = crate::tag_jobs::BATCH;

/// Most messages one job acts on.
pub const MAX_MESSAGES: usize = 100_000;

/// The `tag_jobs.kind` of a bulk job: `bulk:` and the action's name.
pub const KIND_PREFIX: &str = "bulk:";

/// The kind of a job that undoes a bulk move (it has no undo of its own).
pub const KIND_UNDO: &str = "bulk:undo";

/// What a bulk job does to each message.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BulkAction {
    /// Add or remove a system flag (`\Seen`, `\Flagged`).
    Flag { flag: String, add: bool },
    /// Move into each step's `to` folder.
    Move,
    /// Delete for good (only ever planned for the trash, or an account
    /// without one, and after the user confirmed).
    Delete,
    /// Add or remove a tag.
    Tag { tag_id: String, add: bool },
    /// A filter rule over mail already there: set these system flags, add
    /// these tags (ids), then move into each step's `to` (when it has one).
    Filter { flags: Vec<String>, tags: Vec<String> },
}

impl BulkAction {
    /// Whether the job moves messages (and so can be undone).
    fn moves(&self) -> bool {
        matches!(self, BulkAction::Move | BulkAction::Filter { .. })
    }
}

/// One folder of a bulk job.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BulkStep {
    pub folder: String,
    /// The UIDs, as an IMAP sequence set (`1:400,402`), in ascending order.
    pub uids: String,
    /// UIDs done so far (the first `done` of `uids`).
    #[serde(default)]
    pub done: u32,
    /// Where a move goes.
    #[serde(default)]
    pub to: Option<String>,
    /// The folder's UIDVALIDITY the UIDs belong to (0: not known, not checked).
    #[serde(default)]
    pub uid_validity: u32,
}

/// A bulk job's plan (`JobPlan::Bulk`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BulkPlan {
    pub action: BulkAction,
    pub steps: Vec<BulkStep>,
    /// Moves: where the messages went, as steps that move them back.
    #[serde(default)]
    pub undo: Vec<BulkStep>,
    /// The undo was started (it is offered once).
    #[serde(default)]
    pub undone: bool,
    /// Moves: messages moved so far (the undo may take fewer).
    #[serde(default)]
    pub moved: u32,
}

impl BulkPlan {
    /// A plan of these steps, nothing done yet.
    pub fn new(action: BulkAction, steps: Vec<BulkStep>) -> Self {
        BulkPlan { action, steps, undo: Vec::new(), undone: false, moved: 0 }
    }

    /// Whether the job can be undone now (moves only, once).
    pub fn undoable(&self) -> bool {
        self.action.moves() && !self.undone && self.undo.iter().any(|s| !s.uids.is_empty())
    }

    /// The plan that moves the messages back.
    pub fn undo_plan(&self) -> BulkPlan {
        BulkPlan::new(BulkAction::Move, self.undo.clone())
    }
}

/// What the undo of a bulk move takes back.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct UndoInfo {
    /// It can be started now.
    pub undoable: bool,
    /// Messages it would move back.
    pub count: u32,
    /// Messages the job moved (some may have no known place to come back
    /// from: the server did not report their new UIDs).
    pub moved: u32,
}

/// What a `tag_jobs` row's plan (JSON) offers to undo: only a bulk move (or
/// a filter's).
pub fn plan_undo(kind: &str, plan: &str) -> UndoInfo {
    if !kind.starts_with(KIND_PREFIX) || kind == KIND_UNDO {
        return UndoInfo::default();
    }
    match serde_json::from_str::<JobPlan>(plan) {
        Ok(JobPlan::Bulk(p)) if p.action.moves() => {
            let count = count(&p.undo);
            UndoInfo { undoable: p.undoable(), count, moved: p.moved.max(count) }
        }
        _ => UndoInfo::default(),
    }
}

// ---------------------------------------------------------------------------
// UID sets
// ---------------------------------------------------------------------------

/// UIDs as an IMAP sequence set, sorted and without duplicates: `1:3,7`.
pub fn compress(uids: &[u32]) -> String {
    let mut sorted = uids.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    let mut out = String::new();
    let mut i = 0;
    while i < sorted.len() {
        let start = sorted[i];
        let mut end = start;
        while i + 1 < sorted.len() && sorted[i + 1] == end + 1 {
            i += 1;
            end = sorted[i];
        }
        if !out.is_empty() {
            out.push(',');
        }
        if start == end {
            out.push_str(&start.to_string());
        } else {
            out.push_str(&format!("{start}:{end}"));
        }
        i += 1;
    }
    out
}

/// The UIDs of a set [`compress`] made, in ascending order. Anything else in
/// it is skipped.
pub fn expand(set: &str) -> Vec<u32> {
    let mut out = Vec::new();
    for part in set.split(',').filter(|p| !p.is_empty()) {
        match part.split_once(':') {
            Some((a, b)) => {
                if let (Ok(a), Ok(b)) = (a.parse::<u32>(), b.parse::<u32>()) {
                    out.extend(a.min(b)..=a.max(b));
                }
            }
            None => {
                if let Ok(u) = part.parse() {
                    out.push(u);
                }
            }
        }
    }
    out
}

/// Steps for `messages` (folder, UID), one per folder in name order; `to`
/// gives a move's destination per folder (a folder that is its own
/// destination is left out).
pub fn plan_steps(messages: &[(String, u32)], to: Option<&str>) -> Vec<BulkStep> {
    let mut by_folder: std::collections::BTreeMap<&str, Vec<u32>> = std::collections::BTreeMap::new();
    for (folder, uid) in messages {
        by_folder.entry(folder.as_str()).or_default().push(*uid);
    }
    by_folder
        .into_iter()
        .filter(|(folder, _)| to != Some(*folder))
        .map(|(folder, uids)| BulkStep { folder: folder.to_string(), uids: compress(&uids), done: 0, to: to.map(str::to_string), uid_validity: 0 })
        .collect()
}

/// Messages in the steps.
pub fn count(steps: &[BulkStep]) -> u32 {
    steps.iter().map(|s| expand(&s.uids).len() as u32).sum()
}

// ---------------------------------------------------------------------------
// Running
// ---------------------------------------------------------------------------

/// What one batch did.
struct BatchResult {
    done: u32,
    failures: Vec<JobFailure>,
    /// Moves: (source UID, destination UID).
    moved_to: Vec<(u32, u32)>,
    /// Moves: the source UIDs that left the folder.
    moved: Vec<u32>,
}

/// The error a job stops with when a folder's UIDs were renumbered.
pub fn renumbered(folder: &str) -> String {
    format!(
        "The mail server renumbered the messages in {} (UIDVALIDITY changed): the job stopped so that no other messages are touched. Select the messages again.",
        crate::imap_utf7::decode(folder)
    )
}

/// The folder's UIDVALIDITY on the server now.
async fn uid_validity(ctx: &JobCtx, folder: &str) -> Result<u32, ImapError> {
    timed(ctx.imap.folder_status_extended(&ctx.creds, folder)).await.map(|s| s.uid_validity)
}

/// Before a batch: the step's UIDs still name the same messages.
async fn check_validity(ctx: &JobCtx, step: &BulkStep) -> Result<(), String> {
    if step.uid_validity == 0 {
        return Ok(());
    }
    match uid_validity(ctx, &step.folder).await {
        Ok(v) if v == step.uid_validity => Ok(()),
        Ok(_) => Err(renumbered(&step.folder)),
        Err(e) => Err(format!("Could not open {}: {e}", crate::imap_utf7::decode(&step.folder))),
    }
}

pub(crate) async fn run(ctx: &JobCtx, job_id: &str, mut plan: BulkPlan) -> Result<Ended, String> {
    let tag_ids: Vec<String> = match &plan.action {
        BulkAction::Tag { tag_id, .. } => vec![tag_id.clone()],
        BulkAction::Filter { tags, .. } => tags.clone(),
        _ => Vec::new(),
    };
    let mut tags = Vec::new();
    for id in tag_ids {
        tags.push(db_call(ctx, move |c| db::tags::get_tag(c, &id)).await?.ok_or("The tag was deleted")?);
    }
    // Each destination's UIDVALIDITY, for the undo (the COPYUID UIDs are in it).
    let mut dest_validity: HashMap<String, u32> = HashMap::new();
    for i in 0..plan.steps.len() {
        let uids = expand(&plan.steps[i].uids);
        let folder = plan.steps[i].folder.clone();
        while (plan.steps[i].done as usize) < uids.len() {
            if cancelled(ctx, job_id).await? {
                return Ok(Ended::Cancelled);
            }
            check_validity(ctx, &plan.steps[i]).await?;
            if let Some(to) = plan.steps[i].to.clone()
                && !dest_validity.contains_key(&to)
            {
                let v = match uid_validity(ctx, &to).await {
                    Ok(v) => v,
                    Err(e) if stops_job(&e) => return Err(format!("Moving from {folder} failed: {e}")),
                    Err(_) => 0,
                };
                dest_validity.insert(to, v);
            }
            let start = plan.steps[i].done as usize;
            let batch = &uids[start..(start + BATCH).min(uids.len())];
            let result = apply(ctx, &plan.action, &tags, &plan.steps[i], batch).await?;
            plan.steps[i].done += batch.len() as u32;
            let to = plan.steps[i].to.clone();
            if let Some(to) = &to {
                plan.moved += result.moved.len() as u32;
                if !result.moved_to.is_empty() {
                    note_undo(&mut plan.undo, to, &folder, &result.moved_to, dest_validity.get(to).copied().unwrap_or(0));
                }
            }
            // Where the messages went is kept before the cache and the
            // progress say the batch is done.
            save_plan(ctx, job_id, &JobPlan::Bulk(plan.clone())).await?;
            if let Some(to) = &to {
                moved_in_cache(ctx, &folder, to, result.moved).await?;
            }
            progress(ctx, job_id, result.done, 0, Some(&folder), result.failures).await?;
            if let Some(bus) = &ctx.events {
                bus.publish(&ctx.user_hash, crate::realtime::events::MailEvent::FolderUpdated { folder: Some(folder.clone()) }).await;
            }
        }
    }
    folders_changed(ctx).await;
    Ok(Ended::Done)
}

/// Add moved messages to the undo: from `to` back into `from`. `validity`
/// is `to`'s UIDVALIDITY the new UIDs belong to.
fn note_undo(undo: &mut Vec<BulkStep>, to: &str, from: &str, moved: &[(u32, u32)], validity: u32) {
    let new_uids: Vec<u32> = moved.iter().map(|(_, d)| *d).collect();
    match undo.iter_mut().find(|s| s.folder == to && s.to.as_deref() == Some(from)) {
        Some(step) => {
            let mut all = expand(&step.uids);
            all.extend(new_uids);
            step.uids = compress(&all);
        }
        None => undo.push(BulkStep { folder: to.to_string(), uids: compress(&new_uids), done: 0, to: Some(from.to_string()), uid_validity: validity }),
    }
}

async fn apply(
    ctx: &JobCtx,
    action: &BulkAction,
    tags: &[db::tags::MessageTag],
    step: &BulkStep,
    batch: &[u32],
) -> Result<BatchResult, String> {
    let folder = step.folder.as_str();
    match action {
        BulkAction::Flag { flag, add } => {
            if let Some(failed) = set_flags(ctx, folder, batch, std::slice::from_ref(flag), *add).await? {
                return Ok(failed);
            }
            Ok(BatchResult { done: batch.len() as u32, failures: Vec::new(), moved_to: Vec::new(), moved: Vec::new() })
        }
        BulkAction::Tag { add, .. } => {
            let tag = tags.first().ok_or("The tag was deleted")?;
            set_tag(ctx, tag, folder, batch, *add).await?;
            Ok(BatchResult { done: batch.len() as u32, failures: Vec::new(), moved_to: Vec::new(), moved: Vec::new() })
        }
        BulkAction::Move => {
            let to = step.to.as_deref().ok_or("A move without a destination")?;
            move_batch(ctx, folder, to, batch).await
        }
        BulkAction::Filter { flags, .. } => {
            // Flags and tags first: after the move the messages are elsewhere.
            if !flags.is_empty()
                && let Some(failed) = set_flags(ctx, folder, batch, flags, true).await?
            {
                return Ok(failed);
            }
            for tag in tags {
                set_tag(ctx, tag, folder, batch, true).await?;
            }
            match step.to.as_deref() {
                Some(to) => move_batch(ctx, folder, to, batch).await,
                None => Ok(BatchResult { done: batch.len() as u32, failures: Vec::new(), moved_to: Vec::new(), moved: Vec::new() }),
            }
        }
        BulkAction::Delete => {
            match timed(ctx.imap.expunge_message_bulk(&ctx.creds, folder, batch)).await {
                Ok(()) => {}
                Err(e) if stops_job(&e) => return Err(format!("Deleting in {folder} failed: {e}")),
                Err(e) => return Ok(all_failed(folder, batch, &e)),
            }
            if let Some(search) = &ctx.search {
                crate::routes::messages::remove_from_search_index(search, &ctx.user_hash, folder, batch.to_vec()).await;
            }
            let (f, uids) = (folder.to_string(), batch.to_vec());
            db_call(ctx, move |conn| {
                let tx = crate::db::write_tx(conn).map_err(|e| format!("Transaction error: {e}"))?;
                db::snooze::cancel_for_uids(&tx, &f, &uids)?;
                let cached = db::messages::filter_existing_uids(&tx, &f, &uids)?;
                let deleted: Vec<u32> = uids.iter().copied().filter(|u| cached.contains(u)).collect();
                db::fetch_accounts::record_deleted(&tx, &f, Some(&deleted), db::fetch_accounts::origin::USER, crate::body_cache::now())?;
                for uid in &deleted {
                    db::messages::delete_message(&tx, &f, *uid)?;
                }
                db::folders::refresh_unread_count(&tx, &f)?;
                tx.commit().map_err(|e| format!("Transaction commit error: {e}"))
            })
            .await?;
            Ok(BatchResult { done: batch.len() as u32, failures: Vec::new(), moved_to: Vec::new(), moved: Vec::new() })
        }
    }
}

/// Add or remove system flags on a batch, on the server and in the cache.
/// `Some`: the server refused the batch (every message stays as it was).
async fn set_flags(ctx: &JobCtx, folder: &str, batch: &[u32], flags: &[String], add: bool) -> Result<Option<BatchResult>, String> {
    let names: Vec<&str> = flags.iter().map(String::as_str).collect();
    let r = if add {
        timed(ctx.imap.add_flags_bulk(&ctx.creds, folder, batch, &names)).await
    } else {
        timed(ctx.imap.remove_flags_bulk(&ctx.creds, folder, batch, &names)).await
    };
    match r {
        Ok(()) => {}
        Err(e) if stops_job(&e) => return Err(format!("Changing flags in {folder} failed: {e}")),
        Err(e) => return Ok(Some(all_failed(folder, batch, &e))),
    }
    for flag in flags {
        let (f, uids, flag) = (folder.to_string(), batch.to_vec(), flag.clone());
        db_call(ctx, move |conn| flags_in_cache(conn, &f, &uids, &flag, add)).await?;
    }
    Ok(None)
}

/// Add or remove a tag on a batch.
async fn set_tag(ctx: &JobCtx, tag: &db::tags::MessageTag, folder: &str, batch: &[u32], add: bool) -> Result<(), String> {
    let tag_ctx = crate::routes::tags::TagCtx {
        imap_client: ctx.imap.as_ref(),
        creds: &ctx.creds,
        db_pool_manager: &ctx.db,
        user_hash: &ctx.user_hash,
    };
    crate::routes::tags::set_tag_on_messages(tag_ctx, tag, folder, batch.to_vec(), add)
        .await
        .map(|_| ())
        .map_err(|e| format!("Tagging in {folder} failed: {e}"))
}

/// Move a batch to `to`, one by one when the server refuses the batch.
async fn move_batch(ctx: &JobCtx, folder: &str, to: &str, batch: &[u32]) -> Result<BatchResult, String> {
    let mut done: Vec<u32> = Vec::new();
    let mut failures = Vec::new();
    let mut moved_to = Vec::new();
    match timed(ctx.imap.move_message_bulk(&ctx.creds, folder, batch, to)).await {
        Ok(pairs) => {
            done.extend_from_slice(batch);
            moved_to = pairs;
        }
        Err(e) if stops_job(&e) => return Err(format!("Moving from {folder} failed: {e}")),
        // Copied but still here: moving them again would copy them twice.
        Err(e) if crate::imap::client::is_copied_not_removed(&e) => return Ok(all_failed(folder, batch, &e)),
        Err(_) => {
            // One message the server will not move must not hold up the rest.
            for uid in batch {
                match timed(ctx.imap.move_message_bulk(&ctx.creds, folder, &[*uid], to)).await {
                    Ok(pairs) => {
                        done.push(*uid);
                        moved_to.extend(pairs);
                    }
                    Err(e) if stops_job(&e) => return Err(format!("Moving from {folder} failed: {e}")),
                    Err(e) => failures.push(JobFailure { folder: folder.to_string(), uid: Some(*uid), error: e.to_string() }),
                }
            }
        }
    }
    Ok(BatchResult { done: done.len() as u32, failures, moved_to, moved: done })
}

/// A batch the server refused (not a lost connection): every message stays as it was.
fn all_failed(folder: &str, batch: &[u32], e: &ImapError) -> BatchResult {
    BatchResult {
        done: 0,
        failures: batch.iter().map(|uid| JobFailure { folder: folder.to_string(), uid: Some(*uid), error: e.to_string() }).collect(),
        moved_to: Vec::new(),
        moved: Vec::new(),
    }
}

/// Set or clear `flag` on the cached messages, and recount the folder's unread.
fn flags_in_cache(conn: &rusqlite::Connection, folder: &str, uids: &[u32], flag: &str, add: bool) -> Result<(), String> {
    let tx = crate::db::write_tx(conn).map_err(|e| format!("Transaction error: {e}"))?;
    let found = db::messages::filter_existing_uids(&tx, folder, uids)?;
    let mut current: HashMap<u32, String> = HashMap::new();
    for uid in uids.iter().filter(|u| found.contains(u)) {
        let flags: String = tx
            .query_row("SELECT flags FROM messages WHERE folder = ?1 AND uid = ?2", rusqlite::params![folder, uid], |r| r.get(0))
            .unwrap_or_default();
        current.insert(*uid, flags);
    }
    for (uid, csv) in current {
        let mut flags: Vec<&str> = csv.split(',').filter(|f| !f.is_empty()).collect();
        let has = flags.contains(&flag);
        if add && !has {
            flags.push(flag);
        } else if !add && has {
            flags.retain(|f| *f != flag);
        } else {
            continue;
        }
        db::messages::update_message_flags(&tx, folder, uid, &flags.join(","))?;
    }
    db::folders::refresh_unread_count(&tx, folder)?;
    tx.commit().map_err(|e| format!("Transaction commit error: {e}"))
}

#[cfg(test)]
#[path = "bulk_jobs_tests.rs"]
mod tests;
