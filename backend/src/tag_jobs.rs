//! Background jobs that change tags on many messages, started from Settings →
//! Tags and the folder menu:
//!
//! - **Merge** a tag into another: per selectable folder, `UID SEARCH
//!   KEYWORD` for the source, the target's keyword added and the source's
//!   removed in batches (tags kept in Rave only, where a server refuses new
//!   keywords, move along); then the source tag is deleted.
//! - **Archive a folder as tags**: per folder of the plan (the folder and
//!   its subfolders), every message gets the plan's keywords in batches of
//!   [`BATCH`] (`UID STORE +FLAGS.SILENT`), then is moved to the archive
//!   folder (`UID MOVE`, batches). A message whose keywords the server
//!   refuses (no `\*` in PERMANENTFLAGS, a keyword limit, a NO for that
//!   message) stays where it is and is listed as a failure; it is never moved
//!   without its tags. When every folder is done, the emptied folders are
//!   deleted, deepest first; a folder with messages or subfolders left stays.
//! - **Restore a tag as a folder** (the undo of the above): archived messages
//!   with the tag's keyword move back into a folder of the tag's name (made
//!   when missing). The tag stays on them.
//!
//! A job is a row in `tag_jobs` (V078) with its plan; the plan marks what is
//! done, and every step works from what the server has now (messages that
//! already carry the keywords are not stored again, moved ones are gone from
//! the folder), so running a step twice does nothing more: a restart, a lost
//! connection or a timeout leaves the job `failed` or `running`, and it
//! resumes where it stopped (`resume_pending`, from the sync worker and when
//! the client polls). Cancel stops after the current batch. One job runs per
//! user at a time. Progress is pushed over the WebSocket (`JobProgress`, after
//! every batch and when the job ends) and can be polled (`GET /api/tag-jobs`);
//! `FolderUpdated` events tell the client when folders changed.
//!
//! The same machinery runs the bulk actions of "Select all N matching"
//! (`crate::bulk_jobs`, kind `bulk:<action>`).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use dashmap::DashMap;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::db;
use crate::db::filters::{FilterAction, FilterRule};
use crate::db::tag_jobs::{self as store, state, JobFailure};
use crate::db::tags::MessageTag;
use crate::imap::client::{ImapClient, ImapCredentials, ImapError};
use crate::realtime::events::{EventBus, MailEvent};
use crate::search::engine::SearchEngine;

/// Messages per `UID STORE` / `UID MOVE`.
pub const BATCH: usize = 500;

/// Longest wait for one IMAP command of a job (a batch on a slow server);
/// past it the job stops and can be resumed.
const IMAP_TIMEOUT: Duration = Duration::from_secs(300);

pub mod kind {
    pub const ARCHIVE_FOLDER: &str = "archive_folder";
    pub const MERGE: &str = "merge";
    pub const RESTORE: &str = "restore";
}

/// What a job does, kept as JSON in `tag_jobs.plan`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum JobPlan {
    ArchiveFolder {
        archive: String,
        steps: Vec<ArchiveStep>,
    },
    Merge {
        source_id: String,
        target_id: String,
        #[serde(default)]
        folders_done: Vec<String>,
    },
    Restore {
        tag_id: String,
        archive: String,
        folder: String,
    },
    /// One action over every message of a folder list or a search
    /// (`crate::bulk_jobs`).
    Bulk(crate::bulk_jobs::BulkPlan),
}

/// One folder of an archive job.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ArchiveStep {
    pub folder: String,
    /// Tags its messages get (ids; their keywords are read when the step runs).
    pub tag_ids: Vec<String>,
    /// Messages in it when the job was planned (from the cache).
    pub estimate: u32,
    /// Hierarchy depth (number of delimiters): emptied folders are deleted deepest first.
    pub depth: usize,
    /// The estimate was replaced by the server's count (a resumed step counts nothing twice).
    #[serde(default)]
    pub counted: bool,
    #[serde(default)]
    pub done: bool,
    /// Messages were left in it: it is not deleted.
    #[serde(default)]
    pub kept: bool,
}

/// What a job needs to run.
#[derive(Clone)]
pub struct JobCtx {
    pub imap: Arc<dyn ImapClient>,
    pub creds: ImapCredentials,
    pub db: Arc<db::pool::DbPoolManager>,
    pub user_hash: String,
    pub events: Option<Arc<EventBus>>,
    pub search: Option<Arc<SearchEngine>>,
}

/// Users with a job running in this process → its id.
static RUNNING: LazyLock<DashMap<String, String>> = LazyLock::new(DashMap::new);

struct Running(String);

impl Drop for Running {
    fn drop(&mut self) {
        RUNNING.remove(&self.0);
    }
}

/// The job running for the user in this process, if any.
pub fn running(user_hash: &str) -> Option<String> {
    RUNNING.get(user_hash).map(|j| j.clone())
}

/// Run the job in the background. False when one runs for the user already.
pub fn spawn(ctx: JobCtx, job_id: String) -> bool {
    use dashmap::mapref::entry::Entry;
    match RUNNING.entry(ctx.user_hash.clone()) {
        Entry::Occupied(_) => return false,
        Entry::Vacant(e) => {
            e.insert(job_id.clone());
        }
    }
    tokio::spawn(async move {
        let _guard = Running(ctx.user_hash.clone());
        run(&ctx, &job_id).await;
    });
    true
}

/// Start the job a restart left `running` (if none runs here already).
pub async fn resume_pending(ctx: JobCtx) {
    if RUNNING.contains_key(&ctx.user_hash) {
        return;
    }
    match db::pool::with_user_db(&ctx.db, &ctx.user_hash, store::running_job).await {
        Ok(Some(id)) => {
            tracing::info!(job = %id, "Resuming a tag job");
            spawn(ctx, id);
        }
        Ok(None) => {}
        Err(e) => tracing::debug!(error = %e, "Could not look for tag jobs to resume"),
    }
}

pub(crate) enum Ended {
    Done,
    Cancelled,
}

/// Run a job to its end and record how it ended.
pub async fn run(ctx: &JobCtx, job_id: &str) {
    let result = run_plan(ctx, job_id).await;
    let (new_state, error) = match result {
        Ok(Ended::Done) => (state::DONE, None),
        Ok(Ended::Cancelled) => (state::CANCELLED, None),
        Err(e) => {
            tracing::warn!(job = %job_id, error = %e, "Tag job stopped");
            (state::FAILED, Some(e))
        }
    };
    let id = job_id.to_string();
    if let Err(e) = db_call(ctx, move |c| store::set_state(c, &id, new_state, error.as_deref())).await {
        tracing::warn!(error = %e, "Could not record how a tag job ended");
    }
    announce(ctx, job_id).await;
    folders_changed(ctx).await;
}

async fn run_plan(ctx: &JobCtx, job_id: &str) -> Result<Ended, String> {
    let id = job_id.to_string();
    let row = db_call(ctx, move |c| store::get_job(c, &id)).await?.ok_or("The job is gone")?;
    let plan: JobPlan = serde_json::from_str(&row.plan).map_err(|e| format!("Unreadable job plan: {e}"))?;
    match plan {
        JobPlan::ArchiveFolder { archive, steps } => archive_folder(ctx, job_id, archive, steps).await,
        JobPlan::Merge { source_id, target_id, folders_done } => merge(ctx, job_id, &source_id, &target_id, folders_done).await,
        JobPlan::Restore { tag_id, archive, folder } => restore(ctx, job_id, &tag_id, &archive, &folder).await,
        JobPlan::Bulk(plan) => crate::bulk_jobs::run(ctx, job_id, plan).await,
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

pub(crate) async fn db_call<T, F>(ctx: &JobCtx, f: F) -> Result<T, String>
where
    F: FnOnce(&Connection) -> Result<T, String> + Send + 'static,
    T: Send + 'static,
{
    db::pool::with_user_db(&ctx.db, &ctx.user_hash, f).await
}

/// An IMAP command with [`IMAP_TIMEOUT`].
pub(crate) async fn timed<T>(fut: impl std::future::Future<Output = Result<T, ImapError>>) -> Result<T, ImapError> {
    tokio::time::timeout(IMAP_TIMEOUT, fut)
        .await
        .unwrap_or(Err(ImapError::ConnectionFailed(crate::error::ConnectError::Timeout)))
}

/// Errors that stop the job (it is resumed later) rather than one message.
pub(crate) fn stops_job(e: &ImapError) -> bool {
    matches!(e, ImapError::ConnectionFailed(_) | ImapError::AuthenticationFailed)
}

pub(crate) async fn cancelled(ctx: &JobCtx, job_id: &str) -> Result<bool, String> {
    let id = job_id.to_string();
    db_call(ctx, move |c| store::cancel_requested(c, &id)).await
}

pub(crate) async fn save_plan(ctx: &JobCtx, job_id: &str, plan: &JobPlan) -> Result<(), String> {
    let (id, json) = (job_id.to_string(), serde_json::to_string(plan).map_err(|e| e.to_string())?);
    db_call(ctx, move |c| store::save_plan(c, &id, &json)).await
}

pub(crate) async fn progress(ctx: &JobCtx, job_id: &str, done: u32, total_delta: i64, current: Option<&str>, failures: Vec<JobFailure>) -> Result<(), String> {
    let (id, current) = (job_id.to_string(), current.map(str::to_string));
    db_call(ctx, move |c| store::add_progress(c, &id, done, total_delta, current.as_deref(), &failures)).await?;
    announce(ctx, job_id).await;
    Ok(())
}

/// Push the job as it is now to the user's open pages (`JobProgress`).
pub(crate) async fn announce(ctx: &JobCtx, job_id: &str) {
    let Some(bus) = &ctx.events else { return };
    let id = job_id.to_string();
    if let Ok(Some(row)) = db_call(ctx, move |c| store::get_job(c, &id)).await {
        bus.publish(&ctx.user_hash, MailEvent::JobProgress { job: row.job }).await;
    }
}

pub(crate) async fn folders_changed(ctx: &JobCtx) {
    if let Some(bus) = &ctx.events {
        bus.publish(&ctx.user_hash, MailEvent::FolderUpdated { folder: None }).await;
    }
}

async fn load_tag(ctx: &JobCtx, id: &str) -> Result<Option<MessageTag>, String> {
    let id = id.to_string();
    db_call(ctx, move |c| db::tags::get_tag(c, &id)).await
}

/// Selectable folders on the server.
async fn server_folders(ctx: &JobCtx) -> Result<Vec<crate::imap::client::ImapFolder>, String> {
    let folders = timed(ctx.imap.list_folders(&ctx.creds)).await.map_err(|e| format!("Listing folders failed: {e}"))?;
    Ok(folders
        .into_iter()
        .filter(|f| {
            !f.attributes.iter().any(|a| a.eq_ignore_ascii_case("\\Noselect") || a.eq_ignore_ascii_case("\\NonExistent"))
        })
        .collect())
}

/// After messages left `from` on the server (moved to `to`): their cache rows
/// go (the server gives them new UIDs there), counts are refreshed and `to`
/// is synced again.
pub(crate) async fn moved_in_cache(ctx: &JobCtx, from: &str, to: &str, uids: Vec<u32>) -> Result<(), String> {
    if let Some(search) = &ctx.search {
        crate::routes::messages::remove_from_search_index(search, &ctx.user_hash, from, uids.clone()).await;
    }
    let (from, to, user) = (from.to_string(), to.to_string(), ctx.user_hash.clone());
    db_call(ctx, move |conn| {
        crate::mute::note_move(conn, &user, &from, &uids, &to);
        let tx = crate::db::write_tx(conn).map_err(|e| format!("Transaction error: {e}"))?;
        db::snooze::cancel_for_uids(&tx, &from, &uids)?;
        for uid in &uids {
            db::messages::delete_message(&tx, &from, *uid)?;
        }
        db::folders::refresh_unread_count(&tx, &from)?;
        db::folders::invalidate_folder_freshness(&tx, &to)?;
        tx.commit().map_err(|e| format!("Transaction commit error: {e}"))
    })
    .await
}

/// Move `uids` from `from` to `to` in batches. Returns the UIDs moved and the
/// failures; a lost connection stops (Err) with what was moved recorded.
async fn move_in_batches(
    ctx: &JobCtx,
    job_id: &str,
    from: &str,
    to: &str,
    uids: &[u32],
) -> Result<(Vec<u32>, Vec<JobFailure>, bool), String> {
    let mut moved = Vec::new();
    let mut failures = Vec::new();
    for batch in uids.chunks(BATCH) {
        if cancelled(ctx, job_id).await? {
            return Ok((moved, failures, true));
        }
        let mut done_here: Vec<u32> = Vec::new();
        let mut failed_here: Vec<JobFailure> = Vec::new();
        match timed(ctx.imap.move_message_bulk(&ctx.creds, from, batch, to)).await {
            Ok(_) => done_here.extend_from_slice(batch),
            Err(e) if stops_job(&e) => return Err(format!("Moving from {from} failed: {e}")),
            Err(_) => {
                // One message the server will not move must not hold up the rest.
                for uid in batch {
                    match timed(ctx.imap.move_message_bulk(&ctx.creds, from, &[*uid], to)).await {
                        Ok(_) => done_here.push(*uid),
                        Err(e) if stops_job(&e) => return Err(format!("Moving from {from} failed: {e}")),
                        Err(e) => failed_here.push(JobFailure { folder: from.to_string(), uid: Some(*uid), error: e.to_string() }),
                    }
                }
            }
        }
        moved_in_cache(ctx, from, to, done_here.clone()).await?;
        progress(ctx, job_id, done_here.len() as u32, 0, Some(from), failed_here.clone()).await?;
        moved.extend(done_here);
        failures.extend(failed_here);
    }
    Ok((moved, failures, false))
}

// ---------------------------------------------------------------------------
// Archive a folder as tags
// ---------------------------------------------------------------------------

/// Add every keyword in `keywords` to the messages (UID, flags) that lack
/// it, in batches. Returns the UIDs that now carry all of them; the others
/// are failures (the server refused the keywords for them).
async fn tag_folder(
    ctx: &JobCtx,
    folder: &str,
    messages: &[(u32, Vec<String>)],
    keywords: &[String],
) -> Result<(Vec<u32>, Vec<JobFailure>), String> {
    let mut failed: HashMap<u32, String> = HashMap::new();
    for kw in keywords {
        let missing: Vec<u32> = messages
            .iter()
            .filter(|(uid, flags)| !failed.contains_key(uid) && !flags.iter().any(|f| f.eq_ignore_ascii_case(kw)))
            .map(|(uid, _)| *uid)
            .collect();
        for batch in missing.chunks(BATCH) {
            let stored = match timed(ctx.imap.store_keywords(&ctx.creds, folder, batch, &[kw.as_str()], true)).await {
                Ok(true) => batch.to_vec(),
                Ok(false) => {
                    for uid in batch {
                        failed.insert(*uid, "The mail server does not allow new keywords in this folder".into());
                    }
                    Vec::new()
                }
                Err(e) if stops_job(&e) => return Err(format!("Tagging in {folder} failed: {e}")),
                Err(_) => {
                    let mut ok = Vec::new();
                    for uid in batch {
                        match timed(ctx.imap.store_keywords(&ctx.creds, folder, &[*uid], &[kw.as_str()], true)).await {
                            Ok(true) => ok.push(*uid),
                            Ok(false) => {
                                failed.insert(*uid, "The mail server does not allow new keywords in this folder".into());
                            }
                            Err(e) if stops_job(&e) => return Err(format!("Tagging in {folder} failed: {e}")),
                            Err(e) => {
                                failed.insert(*uid, e.to_string());
                            }
                        }
                    }
                    ok
                }
            };
            if !stored.is_empty() {
                let (f, k) = (folder.to_string(), kw.clone());
                db_call(ctx, move |c| db::tags::set_keyword_in_cache(c, &f, &stored, &k, true)).await?;
            }
        }
    }
    let tagged = messages.iter().map(|(uid, _)| *uid).filter(|uid| !failed.contains_key(uid)).collect();
    let mut failures: Vec<JobFailure> =
        failed.into_iter().map(|(uid, error)| JobFailure { folder: folder.to_string(), uid: Some(uid), error }).collect();
    failures.sort_by_key(|f| f.uid);
    Ok((tagged, failures))
}

async fn archive_folder(ctx: &JobCtx, job_id: &str, archive: String, mut steps: Vec<ArchiveStep>) -> Result<Ended, String> {
    let on_server: HashSet<String> = server_folders(ctx).await?.into_iter().map(|f| f.name).collect();
    if !on_server.contains(&archive) {
        return Err(format!("The archive folder {archive} is missing"));
    }
    for i in 0..steps.len() {
        if steps[i].done {
            continue;
        }
        let folder = steps[i].folder.clone();
        if !on_server.contains(&folder) {
            // Gone already (deleted by an earlier run of this job, or by hand).
            steps[i].done = true;
            save_plan(ctx, job_id, &JobPlan::ArchiveFolder { archive: archive.clone(), steps: steps.clone() }).await?;
            continue;
        }
        if cancelled(ctx, job_id).await? {
            return Ok(Ended::Cancelled);
        }
        let mut keywords = Vec::new();
        for id in &steps[i].tag_ids {
            match load_tag(ctx, id).await? {
                Some(t) => keywords.push(t.keyword),
                None => return Err(format!("A tag of this job was deleted ({id})")),
            }
        }
        let messages = timed(ctx.imap.fetch_uids_and_flags(&ctx.creds, &folder))
            .await
            .map_err(|e| format!("Reading {folder} failed: {e}"))?;
        // The estimate came from the cache; the server's count is what is done
        // (once: a resumed step finds fewer, the rest are counted as done).
        let delta = if steps[i].counted { 0 } else { messages.len() as i64 - i64::from(steps[i].estimate) };
        steps[i].estimate = messages.len() as u32;
        steps[i].counted = true;
        progress(ctx, job_id, 0, delta, Some(&folder), Vec::new()).await?;
        save_plan(ctx, job_id, &JobPlan::ArchiveFolder { archive: archive.clone(), steps: steps.clone() }).await?;

        let (tagged, tag_failures) = tag_folder(ctx, &folder, &messages, &keywords).await?;
        if !tag_failures.is_empty() {
            steps[i].kept = true;
            progress(ctx, job_id, 0, 0, Some(&folder), tag_failures).await?;
        }
        let (_, move_failures, stopped) = move_in_batches(ctx, job_id, &folder, &archive, &tagged).await?;
        if !move_failures.is_empty() {
            steps[i].kept = true;
        }
        if stopped {
            save_plan(ctx, job_id, &JobPlan::ArchiveFolder { archive: archive.clone(), steps: steps.clone() }).await?;
            return Ok(Ended::Cancelled);
        }
        steps[i].done = true;
        save_plan(ctx, job_id, &JobPlan::ArchiveFolder { archive: archive.clone(), steps: steps.clone() }).await?;
        folders_changed(ctx).await;
    }
    delete_emptied(ctx, job_id, &steps).await?;
    Ok(Ended::Done)
}

/// Delete the plan's folders that are empty now, deepest first. A folder with
/// messages or subfolders left stays (and is listed when it had failures).
async fn delete_emptied(ctx: &JobCtx, job_id: &str, steps: &[ArchiveStep]) -> Result<(), String> {
    let mut order: Vec<&ArchiveStep> = steps.iter().filter(|s| s.done && !s.kept).collect();
    order.sort_by_key(|s| std::cmp::Reverse(s.depth));
    let all = timed(ctx.imap.list_folders(&ctx.creds)).await.map_err(|e| format!("Listing folders failed: {e}"))?;
    let mut names: BTreeSet<String> = all.iter().map(|f| f.name.clone()).collect();
    for step in order {
        let folder = &step.folder;
        if !names.contains(folder) {
            continue;
        }
        let delim = all.iter().find(|f| &f.name == folder).and_then(|f| f.delimiter.clone()).unwrap_or_else(|| "/".into());
        let prefix = format!("{folder}{delim}");
        if names.iter().any(|n| n.starts_with(&prefix)) {
            continue;
        }
        let noselect = all
            .iter()
            .find(|f| &f.name == folder)
            .is_some_and(|f| f.attributes.iter().any(|a| a.eq_ignore_ascii_case("\\Noselect")));
        let left = if noselect {
            Vec::new()
        } else {
            timed(ctx.imap.fetch_uids_and_flags(&ctx.creds, folder)).await.map_err(|e| format!("Reading {folder} failed: {e}"))?
        };
        if !left.is_empty() {
            // New mail came in meanwhile: it stays, with its folder.
            continue;
        }
        match timed(ctx.imap.delete_folder(&ctx.creds, folder)).await {
            Ok(()) => {
                names.remove(folder);
                let f = folder.clone();
                db_call(ctx, move |c| db::folders::delete_folder_and_messages(c, &f)).await?;
            }
            Err(e) if stops_job(&e) => return Err(format!("Deleting {folder} failed: {e}")),
            Err(e) => {
                progress(ctx, job_id, 0, 0, None, vec![JobFailure { folder: folder.clone(), uid: None, error: e.to_string() }]).await?;
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Merge
// ---------------------------------------------------------------------------

/// UIDs in `folder` that carry the tag only in Rave (servers refusing keywords).
fn local_uids(conn: &Connection, tag_id: &str, folder: &str) -> Result<Vec<u32>, String> {
    let mut stmt = conn
        .prepare("SELECT message_uid FROM message_tags WHERE tag_id = ?1 AND message_folder = ?2 ORDER BY message_uid")
        .map_err(|e| format!("Failed to prepare local tags: {e}"))?;
    let rows = stmt
        .query_map(rusqlite::params![tag_id, folder], |r| r.get::<_, u32>(0))
        .map_err(|e| format!("Failed to read local tags: {e}"))?;
    rows.collect::<Result<_, _>>().map_err(|e| format!("Failed to read local tag: {e}"))
}

async fn merge(ctx: &JobCtx, job_id: &str, source_id: &str, target_id: &str, mut folders_done: Vec<String>) -> Result<Ended, String> {
    let Some(source) = load_tag(ctx, source_id).await? else {
        // Deleted when the last run finished (or by hand): nothing left to do.
        return Ok(Ended::Done);
    };
    let target = load_tag(ctx, target_id).await?.ok_or("The tag to merge into was deleted")?;
    let tag_ctx = crate::routes::tags::TagCtx {
        imap_client: ctx.imap.as_ref(),
        creds: &ctx.creds,
        db_pool_manager: &ctx.db,
        user_hash: &ctx.user_hash,
    };
    for folder in server_folders(ctx).await? {
        let name = folder.name;
        if folders_done.contains(&name) {
            continue;
        }
        if cancelled(ctx, job_id).await? {
            return Ok(Ended::Cancelled);
        }
        let mut uids: BTreeSet<u32> = timed(ctx.imap.search_keyword(&ctx.creds, &name, &source.keyword))
            .await
            .map_err(|e| format!("Searching {name} failed: {e}"))?
            .into_iter()
            .collect();
        let (sid, f) = (source.id.clone(), name.clone());
        uids.extend(db_call(ctx, move |c| local_uids(c, &sid, &f)).await?);
        let uids: Vec<u32> = uids.into_iter().collect();
        for batch in uids.chunks(BATCH) {
            if cancelled(ctx, job_id).await? {
                return Ok(Ended::Cancelled);
            }
            crate::routes::tags::set_tag_on_messages(tag_ctx, &target, &name, batch.to_vec(), true).await?;
            crate::routes::tags::set_tag_on_messages(tag_ctx, &source, &name, batch.to_vec(), false).await?;
            progress(ctx, job_id, batch.len() as u32, 0, Some(&name), Vec::new()).await?;
        }
        folders_done.push(name);
        save_plan(
            ctx,
            job_id,
            &JobPlan::Merge { source_id: source_id.into(), target_id: target_id.into(), folders_done: folders_done.clone() },
        )
        .await?;
    }
    // Every message has the target now: the source tag goes (its keyword is
    // off every folder already).
    let (sid, tid) = (source.id.clone(), target.id.clone());
    db_call(ctx, move |c| {
        // Files with the tag get the other one too (Files share mail's tags).
        crate::files::db::merge_tag(c, &sid, &tid)?;
        // And notes.
        crate::notebook::db::merge_tag(c, &sid, &tid)?;
        if let Some(kw) = db::tags::start_tag_removal(c, &sid)? {
            db::tags::finish_tag_removal(c, &kw)?;
        }
        Ok(())
    })
    .await?;
    Ok(Ended::Done)
}

// ---------------------------------------------------------------------------
// Restore a tag as a folder
// ---------------------------------------------------------------------------

async fn restore(ctx: &JobCtx, job_id: &str, tag_id: &str, archive: &str, folder: &str) -> Result<Ended, String> {
    let tag = load_tag(ctx, tag_id).await?.ok_or("The tag was deleted")?;
    let names: HashSet<String> = timed(ctx.imap.list_folders(&ctx.creds))
        .await
        .map_err(|e| format!("Listing folders failed: {e}"))?
        .into_iter()
        .map(|f| f.name)
        .collect();
    if !names.contains(folder) {
        timed(ctx.imap.create_folder(&ctx.creds, folder)).await.map_err(|e| format!("Creating {folder} failed: {e}"))?;
        let f = folder.to_string();
        db_call(ctx, move |c| db::folders::insert_folder_if_new(c, &f, None, "")).await?;
        folders_changed(ctx).await;
    }
    let uids = timed(ctx.imap.search_keyword(&ctx.creds, archive, &tag.keyword))
        .await
        .map_err(|e| format!("Searching {archive} failed: {e}"))?;
    // The total is what is left to move now (a resumed job counted the rest).
    let id = job_id.to_string();
    let done_before = db_call(ctx, move |c| store::get_job(c, &id)).await?.map(|r| r.job.done).unwrap_or(0);
    let id = job_id.to_string();
    let total = done_before + uids.len() as u32;
    db_call(ctx, move |c| {
        c.execute("UPDATE tag_jobs SET total = ?1 WHERE id = ?2", rusqlite::params![total, id])
            .map(|_| ())
            .map_err(|e| e.to_string())
    })
    .await?;
    let (_, _, stopped) = move_in_batches(ctx, job_id, archive, folder, &uids).await?;
    Ok(if stopped { Ended::Cancelled } else { Ended::Done })
}

// ---------------------------------------------------------------------------
// Planning (used by the routes)
// ---------------------------------------------------------------------------

/// The archive folder: the plain `Archive` first (as the client does), then
/// the special-use `\Archive`, then other common names.
pub fn find_archive(folders: &[db::folders::CachedFolder]) -> Option<String> {
    if let Some(f) = folders.iter().find(|f| f.name == "Archive") {
        return Some(f.name.clone());
    }
    if let Some(f) = folders.iter().find(|f| f.flags.split([',', ' ']).any(|a| a.eq_ignore_ascii_case("\\Archive"))) {
        return Some(f.name.clone());
    }
    folders.iter().find(|f| matches!(f.name.to_lowercase().as_str(), "archive" | "archives")).map(|f| f.name.clone())
}

/// Folder names that are never archived as tags (case-insensitive).
const SPECIAL_NAMES: &[&str] = &["inbox", "sent", "drafts", "trash", "junk", "spam", "archive", "archives", "outbox"];

/// Special-use flags of folders that are never archived as tags.
const SPECIAL_USE: &[&str] = &["\\Sent", "\\Drafts", "\\Trash", "\\Junk", "\\Archive", "\\All", "\\Flagged", "\\Important"];

/// Whether a folder is one of the standard ones (Inbox, Sent, Drafts, Trash,
/// Junk, Archive, Rave's Snoozed, Gmail's) that cannot be archived as tags.
pub fn is_special_folder(name: &str, flags: &str, archive: Option<&str>) -> bool {
    let lower = name.to_lowercase();
    SPECIAL_NAMES.contains(&lower.as_str())
        || lower.starts_with("[gmail]")
        || name == crate::snooze::FOLDER
        || Some(name) == archive
        || flags.split([',', ' ']).any(|f| SPECIAL_USE.iter().any(|s| s.eq_ignore_ascii_case(f)))
        || crate::folder_kind::is_junk_or_trash_name(name)
}

/// `folder` and the folders below it (by the delimiter), in name order.
pub fn subtree<'a>(folders: &'a [db::folders::CachedFolder], root: &str, delimiter: &str) -> Vec<&'a db::folders::CachedFolder> {
    let prefix = format!("{root}{delimiter}");
    let mut out: Vec<&db::folders::CachedFolder> =
        folders.iter().filter(|f| f.name == root || f.name.starts_with(&prefix)).collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// A folder's path for tag names: decoded segments from the root's own name
/// down (`Projects/Car/Service` under root `Projects/Car` → `[Car, Service]`).
pub fn relative_path(root: &str, folder: &str, delimiter: &str) -> Vec<String> {
    let leaf = root.rsplit(delimiter).next().unwrap_or(root);
    let rest = folder.strip_prefix(root).unwrap_or("");
    std::iter::once(leaf)
        .chain(rest.split(delimiter).filter(|s| !s.is_empty()))
        .map(crate::imap_utf7::decode)
        .collect()
}

/// A Sieve/Rave rule's actions with every `fileinto` (move) into one of
/// `targets` (folder → tag values: keywords or tag ids) turned into the tags
/// and a move into `archive`. `None` when the rule moves into none of them.
pub fn rewrite_actions(actions: &[FilterAction], targets: &HashMap<String, Vec<String>>, archive: &str) -> Option<Vec<FilterAction>> {
    if !actions.iter().any(|a| a.action_type == "move" && a.action_value.as_ref().is_some_and(|v| targets.contains_key(v))) {
        return None;
    }
    let mut have: HashSet<String> = actions
        .iter()
        .filter(|a| a.action_type == "tag")
        .filter_map(|a| a.action_value.as_ref().map(|v| v.to_ascii_lowercase()))
        .collect();
    let mut out = Vec::new();
    let mut moved = false;
    for a in actions {
        match (a.action_type.as_str(), a.action_value.as_ref().and_then(|v| targets.get(v))) {
            ("move", Some(tags)) => {
                for t in tags {
                    if have.insert(t.to_ascii_lowercase()) {
                        out.push(FilterAction { action_type: "tag".into(), action_value: Some(t.clone()) });
                    }
                }
                if !moved {
                    out.push(FilterAction { action_type: "move".into(), action_value: Some(archive.to_string()) });
                    moved = true;
                }
            }
            _ => out.push(a.clone()),
        }
    }
    Some(out)
}

/// The folders of `folders` a rule files into (`fileinto` / move), also in
/// raw Sieve text the editor cannot show (`fileinto "<folder>"`).
pub fn rule_targets(rule: &FilterRule, folders: &HashSet<String>) -> Vec<String> {
    let mut out: Vec<String> = rule
        .actions
        .iter()
        .filter(|a| a.action_type == "move")
        .filter_map(|a| a.action_value.clone())
        .filter(|v| folders.contains(v))
        .collect();
    if let Some(raw) = &rule.raw {
        for f in folders {
            if raw.contains("fileinto") && raw.contains(&format!("\"{f}\"")) && !out.contains(f) {
                out.push(f.clone());
            }
        }
    }
    out.sort();
    out
}

#[cfg(test)]
#[path = "tag_jobs_tests.rs"]
mod tests;
