use std::collections::{HashMap, HashSet};

use crate::db;
#[cfg(test)]
use crate::db::folders::UpsertFolderParams;
use crate::db::messages::{CacheMessageBodyParams, UpsertMessageParams};
use crate::imap::client::{ImapClient, ImapCredentials};
use crate::imap::types::ImapMessageHeader;
use crate::realtime::events::{EventBus, MailEvent};
use crate::search::attachments::{self, Outcome};
use crate::search::engine::{AttachmentFields, IndexableMessage, SearchEngine};
use crate::search::engine::UserIndex;
use crate::search::extract::Extractor;

/// How often to run a sync check (seconds).
/// STATUS checks are cheap (no SELECT), so 30s is a tight safety net
/// for non-INBOX folders that don't have IDLE.
/// How often `SyncWorkerManager`'s keepalive loop pokes a connected user's
/// worker, reused here so both sides agree on one cadence.
pub(crate) const SYNC_INTERVAL_SECS: u64 = 30;

/// The app-wide services a sync cycle needs, bundled so `run_sync` and its
/// helpers take one param instead of threading the same 6 dependencies
/// through every call.
#[derive(Clone, Copy)]
pub(crate) struct SyncCtx<'a> {
    pub user_hash: &'a str,
    pub creds: &'a ImapCredentials,
    pub imap_client: &'a dyn ImapClient,
    pub event_bus: &'a EventBus,
    pub search_engine: &'a SearchEngine,
    pub db_pool_manager: &'a db::pool::DbPoolManager,
}

/// Reconcile all of a user's folders using a 3-tier strategy per folder:
/// 1. STATUS pre-check (cheap, no SELECT)
/// 2. CONDSTORE incremental fetch (only changed flags)
/// 3. Full fetch fallback (when CONDSTORE unavailable)
///
/// Called by `SyncWorkerManager`'s worker loop in response to a wake-up
/// (IDLE new data, the periodic keepalive, or a stale-folder request) —
/// this is the single place that owns writing the per-user cache.
pub(crate) async fn run_sync(ctx: SyncCtx<'_>) -> Result<(), String> {
    let SyncCtx { user_hash, creds, imap_client, event_bus, search_engine, db_pool_manager } = ctx;
    // Collect folder metadata via a pooled connection.
    let folder_snapshots: Vec<FolderSnapshot> = db::pool::with_user_db(db_pool_manager, user_hash, |conn| {
        let cached_folders = db::folders::get_all_folders(conn)?;
        Ok(cached_folders
            .into_iter()
            .map(|f| FolderSnapshot {
                name: f.name,
                uid_validity: f.uid_validity,
                highest_modseq: f.highest_modseq,
            })
            .collect::<Vec<_>>())
    })
    .await
    .map_err(|e| format!("DB error: {e}"))?;

    let mut any_changes = false;

    for folder in &folder_snapshots {
        let folder_name = &folder.name;

        // ── Tier 1: STATUS pre-check (no SELECT needed) ──────────────
        let status = match imap_client.folder_status_extended(creds, folder_name).await {
            Ok(s) => s,
            Err(e) => {
                tracing::debug!(
                    folder = %folder_name,
                    error = %e,
                    "Skipping folder sync (STATUS failed)"
                );
                continue;
            }
        };

        // Check UIDVALIDITY — if changed, the folder was rebuilt.
        if folder.uid_validity != 0 && status.uid_validity != folder.uid_validity {
            tracing::info!(
                folder = %folder_name,
                old_validity = folder.uid_validity,
                new_validity = status.uid_validity,
                "UIDVALIDITY changed, invalidating folder"
            );
            let _ = db::pool::with_user_db(db_pool_manager, user_hash, {
                let folder_name = folder_name.clone();
                move |conn| db::folders::invalidate_folder_freshness(conn, &folder_name)
            })
            .await;
            any_changes = true;
            event_bus
                .publish(user_hash, MailEvent::FolderUpdated { folder: Some(folder_name.to_string()) })
                .await;
            continue;
        }

        // If CONDSTORE is supported (highest_modseq > 0) and matches cached → skip.
        let cached_modseq = folder.highest_modseq;
        if status.highest_modseq > 0 && cached_modseq > 0 && status.highest_modseq == cached_modseq {
            let cached_count = db::pool::with_user_db(db_pool_manager, user_hash, {
                let folder_name = folder_name.clone();
                move |conn| Ok(db::messages::count_messages(conn, &folder_name).unwrap_or(0))
            })
            .await
            .map_err(|e| format!("DB error: {e}"))?;
            if status.exists == cached_count {
                tracing::debug!(
                    folder = %folder_name,
                    modseq = status.highest_modseq,
                    "Skipping unchanged folder"
                );
                continue;
            }
        }

        // ── Tier 2: CONDSTORE incremental fetch ──────────────────────
        // ── Tier 3: Full fetch fallback ──────────────────────────────
        let folder_changed = if status.highest_modseq > 0 && cached_modseq > 0 {
            sync_condstore(ctx, folder_name, cached_modseq, &status).await?
        } else {
            sync_full(ctx, folder_name, &status).await?
        };
        if folder_changed {
            any_changes = true;
        }

        // ── Gap fill: older messages missing from the cache ──────────
        // Tiers 2/3 only fetch mail newer than the cache, so an interrupted
        // first load would otherwise leave the folder incomplete for good.
        // This also loads folders the user never opened (nothing cached),
        // newest first and in bounded batches, so search covers every folder
        // without one large download per folder.
        let cached_count = db::pool::with_user_db(db_pool_manager, user_hash, {
            let folder_name = folder_name.clone();
            move |conn| Ok(db::messages::count_messages(conn, &folder_name).unwrap_or(0))
        })
        .await
        .map_err(|e| format!("DB error: {e}"))?;
        if status.exists > cached_count && backfill_missing(ctx, folder_name).await? {
            any_changes = true;
        }
    }

    // ── Dates cached before arrival times counted (V109) ─────────────
    if recheck_dates(ctx).await {
        any_changes = true;
    }

    // ── Tags: keywords from before, keywords from other clients ──────
    if push_pending_tag_keywords(ctx).await {
        any_changes = true;
    }
    if any_changes {
        // Keywords other mail programs set become tags (one pass over the
        // distinct flag lists); the FolderUpdated below reloads the tag list.
        let discovered = db::pool::with_user_db(db_pool_manager, user_hash, db::tags::discover_keyword_tags).await;
        if let Err(e) = discovered {
            tracing::debug!(error = %e, "Tag keyword scan failed");
        }
        event_bus.publish(user_hash, MailEvent::FolderUpdated { folder: None }).await;
    }

    // ── Which account mail belongs to, for mail cached before V085 ─
    if let Some(folder) = backfill_sources(ctx).await {
        event_bus.publish(user_hash, MailEvent::FolderUpdated { folder: Some(folder) }).await;
    }

    // ── Deep index phase: fetch & index bodies if enabled ────────────
    let tika = crate::search::extract::global().map(|t| t.as_ref());
    match index_message_bodies(user_hash, creds, imap_client, search_engine, db_pool_manager, tika).await {
        Ok(true) => event_bus.publish(user_hash, MailEvent::FolderUpdated { folder: None }).await,
        Ok(false) => {}
        Err(e) => tracing::debug!(error = %e, "Deep index phase skipped or failed"),
    }

    Ok(())
}

/// Tags given before tags were IMAP keywords live in `message_tags`. Push
/// them to the server as keywords once (V052 sets the marker); where the
/// server refuses new keywords they stay local. Returns whether any cached
/// flags changed. A connection error leaves the marker for the next cycle.
async fn push_pending_tag_keywords(ctx: SyncCtx<'_>) -> bool {
    let SyncCtx { user_hash, creds, imap_client, db_pool_manager, .. } = ctx;
    let pending = match db::pool::with_user_db(db_pool_manager, user_hash, db::tags::pending_keyword_pushes).await {
        Ok(p) => p,
        Err(e) => {
            tracing::debug!(error = %e, "Reading local tags to push failed");
            return false;
        }
    };
    if pending.is_empty() {
        return false;
    }
    let mut changed = false;
    for db::tags::PendingPush { tag_id, keyword, folder, uids } in pending {
        let stored = match imap_client.store_keywords(creds, &folder, &uids, &[keyword.as_str()], true).await {
            Ok(stored) => stored,
            // No connection: try again next cycle.
            Err(e @ (crate::imap::client::ImapError::ConnectionFailed(_)
            | crate::imap::client::ImapError::AuthenticationFailed)) => {
                tracing::debug!(error = %e, folder = %folder, "Pushing tag keywords failed; retrying next sync");
                return changed;
            }
            // The folder is gone or refuses the command: those tags stay local.
            Err(e) => {
                tracing::info!(error = %e, folder = %folder, "Could not push tag keywords; tags there stay in Rav only");
                continue;
            }
        };
        if !stored {
            tracing::info!(folder = %folder, "Server refuses new keywords; tags there stay in Rav only");
            continue;
        }
        let result = db::pool::with_user_db(db_pool_manager, user_hash, move |conn| {
            db::tags::set_keyword_in_cache(conn, &folder, &uids, &keyword, true)?;
            for uid in &uids {
                db::tags::remove_tag_from_message(conn, &tag_id, *uid, &folder)?;
            }
            Ok(())
        })
        .await;
        if let Err(e) = result {
            tracing::warn!(error = %e, "Recording pushed tag keywords failed");
            return changed;
        }
        changed = true;
    }
    let _ = db::pool::with_user_db(db_pool_manager, user_hash, db::tags::finish_keyword_pushes).await;
    tracing::info!("Local tags pushed to the server as IMAP keywords");
    changed
}

/// Batch size for one deep-index query.
const DEEP_INDEX_BATCH: u32 = 50;

/// How long one sync cycle may spend on deep indexing. Batches are fetched
/// until this runs out, so a large mailbox is indexed in hours rather than
/// days, while the cycle still finishes well inside `SYNC_CYCLE_TIMEOUT_SECS`
/// and before the next 30 s poke.
const DEEP_INDEX_BUDGET: std::time::Duration = std::time::Duration::from_secs(20);

/// Extra time the attachments of the last message may take past
/// `DEEP_INDEX_BUDGET`; what is not read by then is left to the backfill.
const ATTACHMENT_GRACE: std::time::Duration = std::time::Duration::from_secs(10);

/// What to record about a message's attachments once its document is committed.
struct AttachmentUpdate {
    folder: String,
    uid: u32,
    outcome: Outcome,
}

/// Commit `pending` to the index (off the runtime: it can take seconds and
/// waits for other writers), then record the attachment outcomes and mark
/// `indexed` messages as indexed (the deep indexer's cursor). A failed commit
/// records nothing, so those messages are done again.
async fn flush_index(
    ix: &UserIndex,
    pending: &mut Vec<IndexableMessage>,
    updates: &mut Vec<AttachmentUpdate>,
    indexed: &mut Vec<(String, u32)>,
    user_hash: &str,
    db_pool_manager: &db::pool::DbPoolManager,
) {
    let batch = std::mem::take(pending);
    let updates = std::mem::take(updates);
    let indexed = std::mem::take(indexed);
    if !batch.is_empty() {
        let ix = ix.clone();
        match tokio::task::spawn_blocking(move || ix.index_messages_batch(&batch)).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return tracing::warn!(error = %e, "Deep index: batch commit failed"),
            Err(e) => return tracing::warn!(error = %e, "Deep index: batch commit task failed"),
        }
    }
    if indexed.is_empty() && updates.iter().all(|u| matches!(u.outcome, Outcome::Deferred | Outcome::Waiting)) {
        return;
    }
    let now = now_epoch();
    let result = db::pool::with_user_db(db_pool_manager, user_hash, move |conn| {
        db::messages::mark_indexed(conn, &indexed)?;
        for u in &updates {
            match u.outcome {
                Outcome::Done { count } => db::attachment_index::mark_done(conn, &u.folder, u.uid, count)?,
                Outcome::Retry { count } => db::attachment_index::mark_failed(conn, &u.folder, u.uid, count, now)?,
                Outcome::Deferred | Outcome::Waiting => {}
            }
        }
        Ok(())
    })
    .await;
    if let Err(e) = result {
        tracing::warn!(error = %e, "Recording indexed attachments failed");
    }
}

fn now_epoch() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// If the `deep_index` preference is enabled, fetch bodies for messages that
/// don't have a cached body yet, cache them, and re-index with body text and,
/// with Tika, attachment text. When no body is left, attachments of messages
/// cached before (or that failed) are filled in (`index_attachments`).
/// True when list previews of recent mail changed (open lists should refresh).
async fn index_message_bodies(
    user_hash: &str,
    creds: &ImapCredentials,
    imap_client: &dyn ImapClient,
    search_engine: &SearchEngine,
    db_pool_manager: &db::pool::DbPoolManager,
    tika: Option<&Extractor>,
) -> Result<bool, String> {
    let enabled = db::pool::with_user_db(db_pool_manager, user_hash, |conn| {
        Ok(db::display_preferences::get_preferences(conn)?.deep_index)
    })
    .await
    .map_err(|e| format!("DB error: {e}"))?;
    // A search index rebuild first indexes what the cache has; the bodies it
    // leaves to fetch are done here once it is through.
    if !enabled || crate::search::rebuild::progress(user_hash).is_some() {
        return Ok(false);
    }

    let started = std::time::Instant::now();
    // Messages whose body could not be fetched in this run stay uncached; skip
    // past them with an offset so they don't block everything behind them.
    let mut failed: u32 = 0;
    let mut indexed: usize = 0;
    let mut user_index: Option<UserIndex> = None;
    // New mail gets its list preview here, seconds after it arrived; open lists
    // are told to refresh so it shows up. Not for the old archive being worked
    // through, which would refresh every list on every cycle.
    let recent_since = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
        - RECENT_PREVIEW_SECS;
    let mut recent_previews = false;
    // Bodies are added to the search index in one commit per batch: a commit
    // per message took seconds on a large index (about 8 messages per cycle).
    let mut pending: Vec<IndexableMessage> = Vec::new();
    let mut updates: Vec<AttachmentUpdate> = Vec::new();
    let mut done: Vec<(String, u32)> = Vec::new();
    let attachment_deadline = started + DEEP_INDEX_BUDGET + ATTACHMENT_GRACE;
    // No body left to fetch: time for the attachment backfill.
    let mut drained = false;

    while started.elapsed() < DEEP_INDEX_BUDGET {
        let uh = user_hash.to_string();
        let unindexed = db::pool::with_user_db(db_pool_manager, user_hash, move |conn| {
            crate::folder_kind::load_flags(&uh, conn);
            db::messages::get_unindexed_messages(conn, DEEP_INDEX_BATCH, failed)
        })
        .await
        .map_err(|e| format!("DB error: {e}"))?;
        if unindexed.is_empty() {
            drained = true;
            break;
        }
        if user_index.is_none() {
            user_index = Some(
                search_engine
                    .open_user_index(user_hash)
                    .map_err(|e| format!("Search index error: {e}"))?,
            );
        }
        let user_index = user_index.as_ref().expect("opened above");

        for (folder, uid) in &unindexed {
            if started.elapsed() >= DEEP_INDEX_BUDGET {
                break;
            }
            // New mail is waiting (IDLE/NOTIFY rang the worker): stop here so
            // the next cycle fetches it now; indexing resumes after that.
            if crate::realtime::worker::wake_pending(user_hash) {
                tracing::debug!("Deep index: yielding to new mail");
                flush_index(user_index, &mut pending, &mut updates, &mut done, user_hash, db_pool_manager).await;
                return Ok(recent_previews);
            }
            let fetched = BodyFetch { user_hash, creds, imap_client, db_pool_manager, tika, attachment_deadline };
            match index_one_body(fetched, folder, *uid, &mut pending, &mut updates).await? {
                Some(date_epoch) => {
                    done.push((folder.clone(), *uid));
                    indexed += 1;
                    if date_epoch >= recent_since {
                        recent_previews = true;
                    }
                }
                None => failed += 1,
            }
        }
        flush_index(user_index, &mut pending, &mut updates, &mut done, user_hash, db_pool_manager).await;
    }

    if indexed > 0 || failed > 0 {
        tracing::info!(indexed, failed, elapsed_ms = started.elapsed().as_millis() as u64, "Deep index cycle");
    }

    // At low priority: only once every body is in, and not while new mail waits.
    if drained
        && let Some(tika) = tika
        && !crate::realtime::worker::wake_pending(user_hash)
    {
        index_attachments(BodyFetch { user_hash, creds, imap_client, db_pool_manager, tika: Some(tika), attachment_deadline }, search_engine, tika).await;
    }

    let backfilled = backfill_snippets(user_hash, db_pool_manager).await?;
    Ok(recent_previews || backfilled)
}

/// Mail at most this old gets its preview pushed to open lists at once.
const RECENT_PREVIEW_SECS: i64 = 2 * 24 * 3600;

/// Where each user's preview backfill has got to (rowid). In memory: after a
/// restart it starts over, which only rereads rows that still have no preview.
static SNIPPET_BACKFILL: std::sync::LazyLock<std::sync::Mutex<HashMap<String, i64>>> =
    std::sync::LazyLock::new(Default::default);

/// Give bodies cached before previews existed a preview, a batch per cycle.
/// True when any were set.
async fn backfill_snippets(user_hash: &str, db_pool_manager: &db::pool::DbPoolManager) -> Result<bool, String> {
    let after = SNIPPET_BACKFILL.lock().map_or(0, |m| m.get(user_hash).copied().unwrap_or(0));
    if after == i64::MAX {
        return Ok(false);
    }
    let (last, updated) = db::pool::with_user_db(db_pool_manager, user_hash, move |conn| {
        db::messages::backfill_snippets(conn, after, 2000)
    })
    .await
    .map_err(|e| format!("DB error: {e}"))?;
    if let Ok(mut m) = SNIPPET_BACKFILL.lock() {
        // Nothing past `after`: done until the next restart.
        m.insert(user_hash.to_string(), if last == after { i64::MAX } else { last });
    }
    if updated > 0 {
        tracing::info!(updated, "List previews filled in");
    }
    Ok(updated > 0)
}

/// How far each user's source backfill has got: a generation (bumped by
/// `restart_source_backfill`), the folder it is in (an index into
/// `fetch::source::source_folders`, `usize::MAX` when done) and the lowest
/// uid done there. In memory: after a restart it starts over from the top,
/// which only rereads messages whose source is still unknown.
static SOURCE_BACKFILL: std::sync::LazyLock<std::sync::Mutex<HashMap<String, SourceBackfill>>> =
    std::sync::LazyLock::new(Default::default);

#[derive(Clone, Copy)]
struct SourceBackfill {
    generation: u64,
    folder: usize,
    before: u32,
}

impl Default for SourceBackfill {
    fn default() -> Self {
        SourceBackfill { generation: 0, folder: 0, before: u32::MAX }
    }
}

/// Inbox messages the source backfill looks at per cycle.
const SOURCE_BACKFILL_PER_CYCLE: u32 = 2000;

/// Messages' sources were reset (`fetch::source::reclassify`): the backfill
/// starts over from the top on its next cycle. A cycle running meanwhile
/// does not record its progress.
pub fn restart_source_backfill(user_hash: &str) {
    if let Ok(mut m) = SOURCE_BACKFILL.lock() {
        let entry = m.entry(user_hash.to_string()).or_default();
        *entry = SourceBackfill { generation: entry.generation.wrapping_add(1), ..Default::default() };
    }
}

/// Record the backfill's progress, unless it was restarted meanwhile.
fn note_source_backfill(user_hash: &str, progress: SourceBackfill) {
    if let Ok(mut m) = SOURCE_BACKFILL.lock() {
        let entry = m.entry(user_hash.to_string()).or_default();
        if entry.generation == progress.generation {
            *entry = progress;
        }
    }
}

/// Fill in which connected account mail whose source is unknown belongs to
/// (`messages.fetched_from`; cached before V085, or reset by V087, V107 or an
/// account change), in the inbox and then each folder an account delivers
/// into (`fetch::source::source_folders`): see `fetch::source` for the rules.
/// The facts come from the cached raw headers (where the body was opened) and
/// the To/Cc columns, else from the server (the small header fetch the sync
/// uses), a bounded batch per cycle, newest first, so a large folder is done
/// over a few cycles without holding up the sync. The folder whose sources
/// were stored, if any.
async fn backfill_sources(ctx: SyncCtx<'_>) -> Option<String> {
    use crate::fetch::source::{SourceFacts, SourceMatcher};
    let SyncCtx { user_hash, creds, imap_client, db_pool_manager, .. } = ctx;
    let mut progress = SOURCE_BACKFILL.lock().map_or_else(|_| SourceBackfill::default(), |m| m.get(user_hash).copied().unwrap_or_default());
    if progress.folder == usize::MAX {
        return None;
    }
    let folders = db::pool::with_user_db(db_pool_manager, user_hash, crate::fetch::source::source_folders).await.unwrap_or_default();
    // The first folder from where it got to with unknown sources left.
    let (folder, batch) = loop {
        let Some(folder) = folders.get(progress.folder).cloned() else {
            note_source_backfill(user_hash, SourceBackfill { folder: usize::MAX, ..progress });
            return None;
        };
        let (name, before) = (folder.clone(), progress.before);
        let batch = db::pool::with_user_db(db_pool_manager, user_hash, move |conn| {
            db::messages::unknown_source_batch(conn, &name, before, SOURCE_BACKFILL_PER_CYCLE)
        })
        .await
        .unwrap_or_default();
        if before > 0 && !batch.is_empty() {
            break (folder, batch);
        }
        progress = SourceBackfill { folder: progress.folder + 1, before: u32::MAX, ..progress };
    };
    let lowest = batch.iter().map(|m| m.uid).min()?;

    let mut facts: Vec<(u32, SourceFacts)> = Vec::with_capacity(batch.len());
    let mut remote: Vec<u32> = Vec::new();
    for m in batch {
        match m.raw_headers.as_deref() {
            Some(raw) if !raw.is_empty() => facts.push((m.uid, SourceFacts::from_cache(Some(raw), &m.to_json, &m.cc_json))),
            _ => remote.push(m.uid),
        }
    }
    remote.sort_unstable();
    let mut consecutive_failures = 0u32;
    // The next batch: below this one.
    let mut next_before = lowest;
    for chunk in remote.rchunks(BACKFILL_CHUNK) {
        let (headers, gave_up) = fetch_headers_resilient(imap_client, creds, &folder, chunk, &mut consecutive_failures).await;
        // A header without the field list (an odd server) is classified by
        // its recipients rather than being asked for again every cycle.
        facts.extend(headers.iter().map(|h| (h.uid, SourceFacts::from_header(h).unwrap_or_else(|| SourceFacts { to: h.to.clone(), cc: h.cc.clone(), ..Default::default() }))));
        if gave_up {
            // The server is not answering: this chunk again next cycle.
            next_before = chunk[chunk.len() - 1].saturating_add(1);
            break;
        }
    }
    note_source_backfill(user_hash, SourceBackfill { before: next_before, ..progress });
    if facts.is_empty() {
        return None;
    }
    // The accounts are read where the sources are written, so an account
    // change that resets rows meanwhile is not undone by a stale view.
    let name = folder.clone();
    let stored = db::pool::with_user_db(db_pool_manager, user_hash, move |conn| {
        let matcher = SourceMatcher::load(conn, &name)?;
        let sources: Vec<(u32, String)> = facts.iter().map(|(uid, f)| (*uid, matcher.classify(f))).collect();
        db::messages::set_fetched_from_batch(conn, &name, &sources)
    })
    .await
    .unwrap_or(0);
    if stored > 0 {
        tracing::info!(stored, folder = %folder, "Mail sources filled in");
        Some(folder)
    } else {
        None
    }
}

/// What fetching and indexing a body (or its attachments) needs.
#[derive(Clone, Copy)]
struct BodyFetch<'a> {
    user_hash: &'a str,
    creds: &'a ImapCredentials,
    imap_client: &'a dyn ImapClient,
    db_pool_manager: &'a db::pool::DbPoolManager,
    tika: Option<&'a Extractor>,
    /// Attachments are not read past this (left to the backfill).
    attachment_deadline: std::time::Instant,
}

/// Fetch, cache and index one message body (with its attachments when Tika
/// is configured). Returns the message date, or `Ok(None)` when the body
/// could not be fetched (the message stays uncached and is retried in a
/// later cycle).
/// Whether the user's remote image setting lets the sync prefetch the images
/// of mail from `from` (see `crate::remote_images`). A failure says no.
async fn prefetch_allowed(db_pool_manager: &db::pool::DbPoolManager, user_hash: &str, from: &str) -> bool {
    let from = from.to_string();
    db::pool::with_user_db(db_pool_manager, user_hash, move |conn| crate::remote_images::may_prefetch(conn, &from))
        .await
        .unwrap_or(false)
}

async fn index_one_body(
    ctx: BodyFetch<'_>,
    folder: &String,
    uid: u32,
    pending: &mut Vec<IndexableMessage>,
    updates: &mut Vec<AttachmentUpdate>,
) -> Result<Option<i64>, String> {
    let BodyFetch { user_hash, creds, imap_client, db_pool_manager, tika, attachment_deadline } = ctx;
    let uid = &uid;
    let date_epoch = {
        let body = match imap_client.fetch_body(creds, folder, *uid).await {
            Ok(b) => b,
            Err(e) => {
                tracing::debug!(folder = %folder, uid = uid, error = %e, "Deep index: failed to fetch body");
                let (f, u) = (folder.clone(), *uid);
                let _ = db::pool::with_user_db(db_pool_manager, user_hash, move |conn| {
                    db::messages::mark_index_failure(conn, &f, u)
                })
                .await;
                return Ok(None);
            }
        };

        // Cache the body in the DB, in the same form as when a message is
        // opened, if the cache policy keeps it (recent mail); of older mail
        // only the preview and the attachment list (`crate::body_cache`).
        {
            let prepared = crate::routes::messages::prepare_body_for_cache(&body);
            let att_json = prepared.attachments_json;
            let detected_theme = prepared.email_theme;
            let invite_uid = prepared.invite_uid;
            let inline_key = prepared.inline_key;
            let inline_parts = prepared.inline_parts;

            let folder = folder.clone();
            let text_html = prepared.html;
            let text_plain = body.text_plain.clone();
            let raw_headers = body.raw_headers.clone();
            let uid = *uid;
            let policy = crate::body_cache::policy();
            db::pool::with_user_db(db_pool_manager, user_hash, move |conn| {
                // Imported mail is old mail: not taken for an invitation.
                if let Some(ref ical) = invite_uid
                    && !db::fetch_import::is_quiet(conn, &folder, uid, None)
                {
                    let _ = crate::calendar::invite::record_invite_message(conn, &folder, uid, ical);
                }
                let (date_epoch, opened_at): (i64, i64) = conn
                    .query_row("SELECT date_epoch, body_opened_at FROM messages WHERE folder = ?1 AND uid = ?2", rusqlite::params![folder, uid], |r| Ok((r.get(0)?, r.get(1)?)))
                    .unwrap_or((0, 0));
                if policy.keeps(date_epoch, opened_at, crate::body_cache::now()) {
                    db::messages::cache_message_body(conn, &folder, uid, CacheMessageBodyParams { html: text_html.as_deref(), text: text_plain.as_deref(), attachments_json: att_json.as_deref(), raw_headers: Some(&raw_headers), email_theme: detected_theme, inline_key: Some(&inline_key), inline_parts: &inline_parts, opened_at: None })
                } else {
                    db::messages::record_uncached_body(conn, &folder, uid, text_plain.as_deref(), text_html.as_deref(), att_json.as_deref())
                }
            })
            .await
            .map_err(|e| format!("DB error: {e}"))?;
        }

        let msg = db::pool::with_user_db(db_pool_manager, user_hash, {
            let folder = folder.clone();
            let uid = *uid;
            move |conn| db::messages::get_single_message(conn, &folder, uid)
        })
        .await
        .map_err(|e| format!("DB error: {e}"))?;

        // Prefetch remote images of recent mail through the image proxy, so that
        // opening the message later sends nothing to the sender. Only mail
        // whose images would be shown by themselves (Settings → Reading →
        // Remote images): otherwise no server hears of it before "Show images".
        if let (Some(proxy), Some(html), Some(m)) = (crate::image_proxy::global(), body.text_html.as_deref(), msg.as_ref()) {
            let max_age = i64::from(proxy.prefetch_days) * 24 * 3600;
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            // Never for junk or deleted mail, whatever the setting.
            let junk = crate::folder_kind::is_excluded(user_hash, folder);
            if !junk && m.date_epoch > 0 && now - m.date_epoch <= max_age && prefetch_allowed(db_pool_manager, user_hash, &m.from_address).await {
                proxy.prefetch(user_hash, html);
            }
        }

        let date_epoch = msg.as_ref().map_or(0, |m| m.date_epoch);

        // Attachments: names always, text when they are read (Tika, when
        // only it reads one, must be up).
        let (attachments, outcome) = match tika {
            Some(t) if body.attachments.iter().any(|a| attachments::wanted(t, &a.content_type, a.filename.as_deref(), a.data.len() as u64)) => {
                attachments::extract(t, &body.attachments, attachment_deadline).await
            }
            Some(_) => (AttachmentFields { names: attachments::attachment_names(&body.attachments), texts: Some(Vec::new()) }, Outcome::Done { count: 0 }),
            None => (AttachmentFields { names: attachments::attachment_names(&body.attachments), texts: None }, Outcome::Deferred),
        };

        // Re-index with body text (HTML-only mail made plain).
        let text = crate::snippet::body_text(body.text_plain.as_deref(), body.text_html.as_deref());
        let has_content = !text.is_empty() || !attachments.names.is_empty() || attachments.texts.as_ref().is_some_and(|t| !t.is_empty());
        if let (true, Some(msg)) = (has_content, msg) {
            updates.push(AttachmentUpdate { folder: msg.folder.clone(), uid: msg.uid, outcome });
            let indexable = IndexableMessage {
                uid: msg.uid,
                folder: msg.folder,
                subject: msg.subject,
                from_address: msg.from_address,
                from_name: msg.from_name,
                to_addresses: msg.to_addresses,
                body_text: text,
                date_epoch: msg.date_epoch,
                has_attachments: msg.has_attachments,
                attachments: Some(attachments),
            };
            pending.push(indexable);
        }
        date_epoch
    };

    Ok(Some(date_epoch))
}

/// Messages per attachment backfill query.
const ATTACHMENT_BATCH: u32 = 20;
/// How long one cycle may spend on the attachment backfill.
const ATTACHMENT_BUDGET: std::time::Duration = std::time::Duration::from_secs(20);

/// The attachment backfill: messages whose body is indexed but whose
/// attachments are not in the index yet (indexed before Tika was set up, or
/// failed before and due again) get their attachment text added, newest
/// first, a few per cycle. Progress is in the database (V068), so it resumes
/// after a restart. Only the parts Tika reads are fetched from the server,
/// with the body when it is no longer cached (the index document is written
/// anew, body text included). Returns how many messages were done.
async fn index_attachments(ctx: BodyFetch<'_>, search_engine: &SearchEngine, tika: &Extractor) -> usize {
    let BodyFetch { user_hash, creds, imap_client, db_pool_manager, .. } = ctx;
    // A rebuild starts the backfill over when it is done.
    if tika.paused() || crate::search::rebuild::progress(user_hash).is_some() {
        return 0;
    }
    let Ok(user_index) = search_engine.open_user_index(user_hash) else { return 0 };
    let started = std::time::Instant::now();
    recheck_attachments(user_hash, db_pool_manager, tika).await;
    let budget_end = started + ATTACHMENT_BUDGET;
    let mut first = true;
    let mut done = 0usize;
    let mut stop = false;
    while !stop && started.elapsed() < ATTACHMENT_BUDGET {
        let uh = user_hash.to_string();
        let now = now_epoch();
        let batch = match db::pool::with_user_db(db_pool_manager, user_hash, move |conn| {
            crate::folder_kind::load_flags(&uh, conn);
            db::attachment_index::pending(conn, ATTACHMENT_BATCH, now)
        })
        .await
        {
            Ok(b) if !b.is_empty() => b,
            Ok(_) => break,
            Err(e) => {
                tracing::debug!(error = %e, "Attachment backfill: reading the backlog failed");
                break;
            }
        };
        let mut pending: Vec<IndexableMessage> = Vec::new();
        let mut updates: Vec<AttachmentUpdate> = Vec::new();
        for (folder, uid) in batch {
            if std::time::Instant::now() >= budget_end || tika.paused() || crate::realtime::worker::wake_pending(user_hash) {
                stop = true;
                break;
            }
            // The first message gets Tika's full timeout, so that a slow one
            // at the head of the queue fails (and backs off) instead of being
            // put off for ever; the rest share what is left of the budget.
            let deadline = if first { std::time::Instant::now() + tika.timeout() + std::time::Duration::from_secs(5) } else { budget_end };
            // Read before (queued again after the Tika setup changed): what
            // gave text is kept and not sent again.
            let kept = {
                let (ix, f) = (user_index.clone(), folder.clone());
                tokio::task::spawn_blocking(move || ix.attachment_texts(uid, &f)).await.unwrap_or_default()
            };
            let skip = attachments::names_with_text(&kept);
            let fresh = |name: Option<&str>| name.is_none_or(|n| !skip.contains(n));
            let want = |ct: &str, name: Option<&str>, size: u64| fresh(name) && attachments::wanted(tika, ct, name, size);
            let (f, u) = (folder.clone(), uid);
            let row = match db::pool::with_user_db(db_pool_manager, user_hash, move |conn| db::messages::index_row_of(conn, &f, u)).await {
                Ok(Some(row)) => row,
                Ok(None) => continue,
                Err(e) => {
                    tracing::debug!(error = %e, "Attachment backfill: reading the message failed");
                    continue;
                }
            };
            let mut row = row;
            let fetched = if row.body_cached {
                imap_client.fetch_attachments(creds, &folder, uid, &want).await
            } else {
                // The body is not cached (body cache policy): the new index
                // document needs its text too.
                imap_client.fetch_body(creds, &folder, uid).await.map(|body| {
                    row.body_text = body.text_plain;
                    row.body_html = body.text_html;
                    body.attachments
                        .into_iter()
                        .filter(|a| want(&a.content_type, a.filename.as_deref(), a.data.len() as u64))
                        .collect()
                })
            };
            let parts = match fetched {
                Ok(parts) => parts,
                Err(e @ (crate::imap::client::ImapError::ConnectionFailed(_) | crate::imap::client::ImapError::AuthenticationFailed)) => {
                    tracing::debug!(error = %e, "Attachment backfill: no connection; next cycle");
                    stop = true;
                    break;
                }
                Err(e) => {
                    tracing::debug!(folder = %folder, uid, error = %e, "Attachment backfill: fetching the parts failed");
                    updates.push(AttachmentUpdate { folder, uid, outcome: Outcome::Retry { count: 0 } });
                    first = false;
                    continue;
                }
            };
            let (mut fields, mut outcome) = attachments::extract(tika, &parts, deadline).await;
            if !kept.is_empty()
                && let Some(new) = fields.texts.take()
            {
                let merged = attachments::merge_texts(kept, new);
                let count = merged.len() as u32;
                outcome = match outcome {
                    Outcome::Done { .. } => Outcome::Done { count },
                    Outcome::Retry { .. } => Outcome::Retry { count },
                    other => other,
                };
                fields.texts = Some(merged);
            }
            if outcome == Outcome::Waiting {
                // Queued behind other files for the OCR: not this message's
                // failure, even at the head of the backlog.
                stop = true;
                break;
            }
            if outcome == Outcome::Deferred {
                if tika.tika_paused() {
                    stop = true;
                    break;
                }
                if !first {
                    // Out of time: the rest waits for the next cycle.
                    stop = true;
                    break;
                }
                outcome = Outcome::Retry { count: 0 };
            }
            first = false;
            pending.push(crate::search::rebuild::indexable(row, Some(fields)));
            updates.push(AttachmentUpdate { folder, uid, outcome });
            done += 1;
        }
        flush_index(&user_index, &mut pending, &mut updates, &mut Vec::new(), user_hash, db_pool_manager).await;
    }
    if done > 0 {
        tracing::info!(messages = done, elapsed_ms = started.elapsed().as_millis() as u64, "Attachment backfill cycle");
    }
    done
}

/// After the setup changed (`Extractor::extractor_key`: OCR switched on or
/// built in, `OCR_LANGS` or `TIKA_GENERATION` changed, ...), queue the
/// messages whose attachments gave no text, or were not sent, for the
/// backfill again: one step per cycle, from the database alone (no IMAP, no
/// Tika), resumable after a restart.
async fn recheck_attachments(user_hash: &str, db_pool_manager: &db::pool::DbPoolManager, tika: &Extractor) {
    let (key, legacy) = (tika.extractor_key(), tika.legacy_extractor_key());
    let uh = user_hash.to_string();
    let ocr = tika.ocr.clone();
    let rows = db::pool::with_user_db(db_pool_manager, user_hash, move |conn| {
        // An upgrade to a build that reads HEIC/HEIF photos: only messages
        // with one are read again, not every attachment that gave no text.
        if let Some(ocr) = &ocr
            && let Some(known) = db::attachment_index::recorded_extractor(conn)?
            && crate::ocr::adds_only_heic(&known, &key)
        {
            crate::folder_kind::load_flags(&uh, conn);
            let queued = db::attachment_index::requeue_for_key(conn, &key, &attachments::HEIC_LIKE, |json| attachments::has_heic(ocr, json))?;
            if queued > 0 {
                tracing::info!(queued, "HEIC/HEIF attachments queued to be read by the OCR");
            }
        }
        // Fewer OCR languages than before read nothing new.
        let fewer = |known: &str| crate::ocr::drops_only_languages(known, &key);
        if !db::attachment_index::start_recheck_unless(conn, &key, &legacy, fewer)? {
            return Ok(None);
        }
        crate::folder_kind::load_flags(&uh, conn);
        db::attachment_index::recheck_batch(conn, db::attachment_index::RECHECK_BATCH).map(Some)
    })
    .await;
    let rows = match rows {
        Ok(Some(rows)) => rows,
        Ok(None) => return,
        Err(e) => return tracing::debug!(error = %e, "Attachment re-check failed"),
    };
    let requeue: Vec<i64> = rows
        .iter()
        .filter(|r| matches!(r.state, 1 | db::attachment_index::GAVE_UP))
        .filter(|r| attachments::worth_reading_again(tika, r.state == db::attachment_index::GAVE_UP, r.with_text, r.attachments_json.as_deref()))
        .map(|r| r.rowid)
        .collect();
    let (checked, queued) = (rows.len(), requeue.len());
    let result = db::pool::with_user_db(db_pool_manager, user_hash, move |conn| {
        db::attachment_index::recheck_record(conn, &rows, &requeue, db::attachment_index::RECHECK_BATCH)
    })
    .await;
    match result {
        Ok(()) if queued > 0 => tracing::info!(checked, queued, "Attachments queued to be read again after the attachment reading setup changed"),
        Ok(()) => {}
        Err(e) => tracing::debug!(error = %e, "Recording the attachment re-check failed"),
    }
}

/// Fetch headers for UIDs >= `from_uid`, upsert them into the cache, and
/// index them for search. Returns (new_count, latest_sender, latest_subject)
/// for the highest-UID message fetched, for use in a `FolderStateChanged` event.
/// Store fetched headers in the cache. Best-effort per message: a row that
/// fails to write is skipped (a later sync or backfill picks it up again).
/// All rows go in one transaction (one commit instead of one per message and
/// per known address); a failing row only skips its own statement.
fn upsert_headers(conn: &rusqlite::Connection, folder_name: &str, headers: &[ImapMessageHeader]) {
    let direction = db::folders::mail_direction(conn, folder_name);
    // Without a transaction (another one open) each row commits on its own, as before.
    let tx = crate::db::write_tx(conn).ok();
    // Which connected account each message belongs to (`fetch::source`).
    let sources = crate::fetch::source::SourceMatcher::load(conn, folder_name).unwrap_or_default();
    for header in headers {
        let from_address = header.from.first().map(|a| a.address.as_str()).unwrap_or("");
        let from_name = header.from.first().and_then(|a| a.name.as_deref()).unwrap_or("");
        let to_json = serde_json::to_string(&header.to).unwrap_or_else(|_| "[]".to_string());
        let cc_json = serde_json::to_string(&header.cc).unwrap_or_else(|_| "[]".to_string());
        let subject = header.subject.as_deref().unwrap_or("");
        let date = header.date.as_deref().unwrap_or("");
        let flags_csv = header.flags.join(",");

        if db::messages::upsert_message(conn, folder_name, header.uid, UpsertMessageParams { message_id: header.message_id.as_deref(), in_reply_to: header.in_reply_to.as_deref(), references_header: header.references.as_deref(), subject, from_address, from_name, to_json: &to_json, cc_json: &cc_json, date, date_epoch: header.date_epoch, flags_csv: &flags_csv, size: header.size, has_attachments: header.has_attachments, snippet: "", reaction: header.reaction.as_deref() }).is_err() {
            continue;
        }
        let source = crate::fetch::source::SourceFacts::from_header(header).map(|f| sources.classify(&f));
        let _ = db::messages::set_fetched_from(conn, folder_name, header.uid, source.as_deref());
        let _ = db::messages::set_arrived(conn, folder_name, header.uid, header.arrived);

        let _ = db::contacts::populate_known_addresses(conn, from_address, from_name, &to_json, &cc_json, header.date_epoch, direction);
    }
    if let Some(tx) = tx
        && let Err(e) = tx.commit()
    {
        tracing::warn!(folder = %folder_name, error = %e, "Committing fetched headers failed");
    }
}

/// Add fetched headers to the user's search index (skips Spam/Junk/Trash). The
/// commit runs off the async runtime (it can wait for another writer).
async fn index_headers(search_engine: &SearchEngine, user_hash: &str, folder_name: &str, headers: &[ImapMessageHeader]) {
    if crate::folder_kind::is_excluded(user_hash, folder_name) {
        return;
    }
    let Ok(user_index) = search_engine.open_user_index(user_hash) else {
        return;
    };
    let indexable: Vec<IndexableMessage> = headers
        .iter()
        .map(|h| {
            let from_address = h.from.first().map(|a| a.address.as_str()).unwrap_or("");
            let from_name = h.from.first().and_then(|a| a.name.as_deref()).unwrap_or("");
            let subject = h.subject.as_deref().unwrap_or("");
            let to_json = serde_json::to_string(&h.to).unwrap_or_else(|_| "[]".to_string());
            IndexableMessage {
                uid: h.uid,
                folder: folder_name.to_string(),
                subject: subject.to_string(),
                from_address: from_address.to_string(),
                from_name: from_name.to_string(),
                to_addresses: to_json,
                body_text: String::new(),
                date_epoch: h.date_epoch,
                has_attachments: h.has_attachments,
                attachments: None,
            }
        })
        .collect();
    let _ = tokio::task::spawn_blocking(move || user_index.index_messages_batch(&indexable)).await;
}

/// New messages a sync stored: how many, how many of them are new mail (not
/// imported, see `crate::fetch::import`), and the latest of those.
#[derive(Debug, Default)]
struct NewMessages {
    count: u32,
    loud: u32,
    /// UIDs announced to webhooks as new mail in a folder other than the
    /// inbox (`crate::webhooks::folders`).
    #[cfg_attr(not(test), allow(dead_code))]
    arrivals: Vec<u32>,
    latest_sender: Option<String>,
    latest_subject: Option<String>,
    latest_uid: Option<u32>,
}

/// Last event about a folder that only got imported mail, per (user, folder).
static QUIET_EVENTS: std::sync::LazyLock<dashmap::DashMap<(String, String), std::time::Instant>> =
    std::sync::LazyLock::new(dashmap::DashMap::new);

/// Events about imported mail at most this often per folder (the list refreshes).
const QUIET_EVENT_EVERY: std::time::Duration = std::time::Duration::from_secs(30);

impl NewMessages {
    /// The event for this: new mail as before; only imported mail gives a
    /// countless one (no notification) at most every 30 s; `always` keeps
    /// the countless event for nothing new.
    fn event(self, user_hash: &str, folder: &str, always: bool) -> Option<MailEvent> {
        let quiet_only = self.count > 0 && self.loud == 0;
        if quiet_only {
            let key = (user_hash.to_string(), folder.to_string());
            let due = QUIET_EVENTS.get(&key).is_none_or(|at| at.elapsed() >= QUIET_EVENT_EVERY);
            if !due {
                return None;
            }
            QUIET_EVENTS.insert(key, std::time::Instant::now());
        } else if self.count == 0 && !always {
            return None;
        }
        Some(MailEvent::FolderStateChanged {
            folder: folder.to_string(),
            count: self.loud,
            latest_sender: self.latest_sender,
            latest_subject: self.latest_subject,
            latest_uid: self.latest_uid,
        })
    }
}

async fn fetch_and_store_new(
    user_hash: &str,
    creds: &ImapCredentials,
    imap_client: &dyn ImapClient,
    folder_name: &str,
    from_uid: u32,
    search_engine: &SearchEngine,
    db_pool_manager: &db::pool::DbPoolManager,
) -> NewMessages {
    let uid_range = format!("{from_uid}:*");
    let headers = match imap_client.fetch_headers(creds, folder_name, &uid_range).await {
        Ok(h) => h,
        Err(e) => {
            tracing::warn!(folder = %folder_name, error = %e, "Failed to fetch new message headers");
            return NewMessages::default();
        }
    };

    // "UID:*" can return the last message in the folder even if it's below
    // from_uid (per RFC 3501 when the range's upper bound doesn't exist).
    let headers: Vec<_> = headers.into_iter().filter(|h| h.uid >= from_uid).collect();
    if headers.is_empty() {
        return NewMessages::default();
    }

    let upsert_result = db::pool::with_user_db(db_pool_manager, user_hash, {
        let folder_name = folder_name.to_string();
        let headers = headers.clone();
        let login = creds.email.clone();
        let user = user_hash.to_string();
        move |conn| {
            // Before the new rows are stored: a copy cached in another
            // folder tells a message moved here from a new one.
            let leaving: HashSet<u32> = if db::mute::has_any(conn) && crate::mute::leaves(conn, &folder_name) {
                headers.iter().filter(|h| crate::mute::archives_new(conn, &user, &folder_name, h)).map(|h| h.uid).collect()
            } else {
                HashSet::new()
            };
            upsert_headers(conn, &folder_name, &headers);
            // Imported mail is stored like any, but is no new mail.
            let mut quiet = headers
                .iter()
                .filter(|h| db::fetch_import::is_quiet(conn, &folder_name, h.uid, h.message_id.as_deref()))
                .map(|h| h.uid)
                .collect::<HashSet<u32>>();
            // Nor is mail of a muted conversation (crate::mute), also what
            // stays because it was there before or moved back.
            if db::mute::has_any(conn) {
                quiet.extend(
                    headers
                        .iter()
                        .filter(|h| db::mute::is_muted(conn, h.message_id.as_deref(), h.in_reply_to.as_deref(), h.references.as_deref(), None))
                        .map(|h| h.uid),
                );
            }
            // Follow-up reminders: a reply ends one; a message brought
            // back sorts at the top of the inbox (crate::follow_up).
            if db::follow_up::has_any(conn) {
                let own = db::follow_up::own_addresses(conn, &login);
                if let Err(e) = db::follow_up::cancel_replied(conn, &own) {
                    tracing::warn!(error = %e, "Follow-up: could not check for replies");
                }
                let _ = db::follow_up::bump_returned(conn, &folder_name);
            }
            // New mail in another folder than the inbox, for webhooks that
            // cover it (the inbox's go after Rave's filter rules, realtime::idle).
            let arrivals = crate::webhooks::folders::arrivals(conn, &user, &folder_name, &headers, &quiet);
            Ok((quiet, leaving, arrivals))
        }
    })
    .await;

    let (quiet, leaving, arrivals) = match upsert_result {
        Ok(q) => q,
        Err(e) => {
            tracing::warn!(error = %e, "Failed to open DB for new message upsert");
            return NewMessages::default();
        }
    };

    // Muted mail leaves the inbox before anyone sees it.
    let headers: Vec<_> = if leaving.is_empty() {
        headers
    } else {
        let mut messages: Vec<(u32, Option<String>)> =
            headers.iter().filter(|h| leaving.contains(&h.uid)).map(|h| (h.uid, h.message_id.clone())).collect();
        messages.sort_unstable();
        if crate::mute::archive(user_hash, creds, imap_client, db_pool_manager, folder_name, messages).await > 0 {
            headers.into_iter().filter(|h| !leaving.contains(&h.uid)).collect()
        } else {
            headers
        }
    };
    if headers.is_empty() {
        return NewMessages::default();
    }

    index_headers(search_engine, user_hash, folder_name, &headers).await;

    // Sender images of new mail are looked up now, as it arrives, so showing
    // the rows later asks no one (`crate::avatars`).
    let senders: Vec<(String, i64)> = headers
        .iter()
        .filter(|h| !quiet.contains(&h.uid))
        .filter_map(|h| h.from.first().map(|a| (a.address.clone(), h.date_epoch)))
        .collect();
    crate::avatars::prefetch_senders(db_pool_manager, user_hash, senders).await;

    let arrivals: Vec<crate::webhooks::MailMeta> = arrivals.into_iter().filter(|m| !leaving.contains(&m.uid)).collect();
    let arrival_uids: Vec<u32> = arrivals.iter().map(|m| m.uid).collect();
    if let Some(hooks) = crate::webhooks::global() {
        hooks.folder_mail_received(user_hash, &creds.email, folder_name, arrivals).await;
    }

    let loud = headers.iter().filter(|h| !quiet.contains(&h.uid)).count();
    let mut new = NewMessages { count: headers.len() as u32, loud: loud as u32, arrivals: arrival_uids, ..Default::default() };
    if let Some(latest) = headers.iter().filter(|h| !quiet.contains(&h.uid)).max_by_key(|h| h.uid) {
        new.latest_sender = latest.from.first().map(|a| a.name.clone().unwrap_or_else(|| a.address.clone()));
        new.latest_subject = latest.subject.clone();
        new.latest_uid = Some(latest.uid);
    }
    new
}

/// UIDs requested per FETCH while backfilling.
const BACKFILL_CHUNK: usize = 500;

/// Missing messages backfilled per folder per sync cycle, so a large first
/// load doesn't hold up new mail in other folders. The rest follows on the
/// next cycles.
const BACKFILL_MAX_PER_CYCLE: usize = 5000;

/// Consecutive failed fetches after which a backfill stops until the next
/// cycle: by then the server is likely unreachable rather than one message
/// being unparseable. Must exceed log2(BACKFILL_CHUNK) + 2, the most failures
/// in a row that bisecting a chunk with one bad message can produce.
const BACKFILL_MAX_CONSECUTIVE_FAILURES: u32 = 20;

/// Format ascending UIDs as a compact IMAP UID set, e.g. `1:5,9,12:14`.
fn to_uid_set(uids: &[u32]) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut i = 0;
    while i < uids.len() {
        let start = uids[i];
        let mut end = start;
        while i + 1 < uids.len() && uids[i + 1] == end + 1 {
            i += 1;
            end = uids[i];
        }
        parts.push(if start == end { start.to_string() } else { format!("{start}:{end}") });
        i += 1;
    }
    parts.join(",")
}

/// Fetch headers for `uids` (ascending) without letting one bad message
/// block the rest: a failed fetch is split in halves and retried, and a
/// single UID that still fails is fetched without BODYSTRUCTURE, or skipped
/// if that fails too. Returns the headers fetched and whether it gave up
/// after too many consecutive failures.
async fn fetch_headers_resilient(
    imap_client: &dyn ImapClient,
    creds: &ImapCredentials,
    folder_name: &str,
    uids: &[u32],
    consecutive_failures: &mut u32,
) -> (Vec<ImapMessageHeader>, bool) {
    let mut headers = Vec::new();
    let mut pending: Vec<&[u32]> = vec![uids];

    while let Some(set) = pending.pop() {
        match imap_client.fetch_headers(creds, folder_name, &to_uid_set(set)).await {
            Ok(fetched) => {
                *consecutive_failures = 0;
                headers.extend(fetched);
                continue;
            }
            Err(e) => {
                *consecutive_failures += 1;
                if *consecutive_failures >= BACKFILL_MAX_CONSECUTIVE_FAILURES {
                    tracing::warn!(folder = %folder_name, error = %e, "Backfill: too many failed fetches, retrying next cycle");
                    return (headers, true);
                }
                if set.len() > 1 {
                    let (first, second) = set.split_at(set.len() / 2);
                    pending.push(first);
                    pending.push(second);
                    continue;
                }
            }
        }

        let uid = set[0];
        match imap_client.fetch_headers_basic(creds, folder_name, &uid.to_string()).await {
            Ok(fetched) => {
                *consecutive_failures = 0;
                tracing::warn!(folder = %folder_name, uid = uid, "Backfill: fetched header without BODYSTRUCTURE (unparseable), attachment flag unavailable");
                headers.extend(fetched);
            }
            Err(e) => {
                tracing::warn!(folder = %folder_name, uid = uid, error = %e, "Backfill: skipping message that cannot be fetched");
            }
        }
    }

    (headers, false)
}

/// Fetch headers for messages that exist on the server but not in the cache,
/// newest first, in batches stored as they arrive. Returns whether anything
/// was stored.
async fn backfill_missing(ctx: SyncCtx<'_>, folder_name: &str) -> Result<bool, String> {
    let SyncCtx { user_hash, creds, imap_client, event_bus, search_engine, db_pool_manager } = ctx;

    let server_uids = match imap_client.fetch_uids_and_flags(creds, folder_name).await {
        Ok(state) => state,
        Err(e) => {
            tracing::debug!(folder = %folder_name, error = %e, "Backfill skipped (UID list fetch failed)");
            return Ok(false);
        }
    };

    let cached: HashSet<u32> = db::pool::with_user_db(db_pool_manager, user_hash, {
        let folder_name = folder_name.to_string();
        move |conn| db::messages::get_all_uids_and_flags(conn, &folder_name)
    })
    .await
    .map_err(|e| format!("DB error: {e}"))?
    .into_iter()
    .map(|(uid, _)| uid)
    .collect();

    let mut missing: Vec<u32> = server_uids
        .into_iter()
        .map(|(uid, _)| uid)
        .filter(|uid| !cached.contains(uid))
        .collect();
    if missing.is_empty() {
        return Ok(false);
    }
    let total_missing = missing.len();
    missing.sort_unstable_by(|a, b| b.cmp(a));
    missing.truncate(BACKFILL_MAX_PER_CYCLE);

    tracing::info!(folder = %folder_name, missing = total_missing, this_cycle = missing.len(), "Backfill: fetching missing message headers");

    let mut stored = 0usize;
    let mut consecutive_failures = 0u32;
    for chunk in missing.chunks(BACKFILL_CHUNK) {
        let mut chunk = chunk.to_vec();
        chunk.sort_unstable();
        let (headers, gave_up) =
            fetch_headers_resilient(imap_client, creds, folder_name, &chunk, &mut consecutive_failures).await;

        if !headers.is_empty() {
            let upsert_result = db::pool::with_user_db(db_pool_manager, user_hash, {
                let folder_name = folder_name.to_string();
                let headers = headers.clone();
                move |conn| {
                    upsert_headers(conn, &folder_name, &headers);
                    Ok(())
                }
            })
            .await;
            if let Err(e) = upsert_result {
                tracing::warn!(folder = %folder_name, error = %e, "Backfill: failed to open DB, retrying next cycle");
                break;
            }
            index_headers(search_engine, user_hash, folder_name, &headers).await;
            stored += headers.len();
        }

        if gave_up {
            break;
        }
    }

    if stored > 0 {
        let _ = db::pool::with_user_db(db_pool_manager, user_hash, {
            let folder_name = folder_name.to_string();
            move |conn| db::folders::refresh_unread_count(conn, &folder_name)
        })
        .await;
        event_bus
            .publish(user_hash, MailEvent::FolderUpdated { folder: Some(folder_name.to_string()) })
            .await;
    }

    tracing::info!(folder = %folder_name, stored = stored, remaining = total_missing - stored, "Backfill: stored message headers");
    Ok(stored > 0)
}

/// Rows the V109 migration noted (dated in the future when it ran): fetch
/// their headers again, which applies `effective_date_epoch` with the
/// arrival time, and correct their date in place. Returns whether any
/// changed. Rows stay for the next cycle when the server cannot be reached.
async fn recheck_dates(ctx: SyncCtx<'_>) -> bool {
    let SyncCtx { user_hash, creds, imap_client, event_bus, search_engine, db_pool_manager } = ctx;
    let Ok(pending) = db::pool::with_user_db(db_pool_manager, user_hash, |conn| db::messages::date_rechecks(conn, BACKFILL_MAX_PER_CYCLE as u32)).await else {
        return false;
    };
    let mut any = false;
    let mut consecutive_failures = 0u32;
    for (folder_name, uids) in pending {
        let mut changed_here = false;
        for chunk in uids.chunks(BACKFILL_CHUNK) {
            let (headers, gave_up) = fetch_headers_resilient(imap_client, creds, &folder_name, chunk, &mut consecutive_failures).await;
            if gave_up {
                return any;
            }
            let changed = db::pool::with_user_db(db_pool_manager, user_hash, {
                let folder_name = folder_name.clone();
                let chunk = chunk.to_vec();
                let dates: Vec<(u32, String, i64)> =
                    headers.iter().map(|h| (h.uid, h.date.clone().unwrap_or_default(), h.date_epoch)).collect();
                move |conn| {
                    let dates: Vec<(u32, &str, i64)> = dates.iter().map(|(u, d, e)| (*u, d.as_str(), *e)).collect();
                    db::messages::correct_dates(conn, &folder_name, &chunk, &dates)
                }
            })
            .await;
            let changed = match changed {
                Ok(changed) => changed,
                Err(e) => {
                    tracing::warn!(folder = %folder_name, error = %e, "Correcting cached dates failed, retrying next cycle");
                    return any;
                }
            };
            if !changed.is_empty() {
                tracing::info!(folder = %folder_name, corrected = changed.len(), "Corrected the dates of mail dated in the future");
                let corrected: Vec<ImapMessageHeader> = headers.into_iter().filter(|h| changed.contains(&h.uid)).collect();
                index_headers(search_engine, user_hash, &folder_name, &corrected).await;
                changed_here = true;
            }
        }
        if changed_here {
            any = true;
            event_bus.publish(user_hash, MailEvent::FolderUpdated { folder: Some(folder_name.clone()) }).await;
        }
    }
    any
}

/// Lightweight snapshot of a cached folder for the sync loop.
struct FolderSnapshot {
    name: String,
    uid_validity: u32,
    highest_modseq: u64,
}

/// CONDSTORE path: fetch only changed flags, detect deletions via count comparison.
async fn sync_condstore(
    ctx: SyncCtx<'_>,
    folder_name: &str,
    cached_modseq: u64,
    status: &crate::imap::types::FolderStatusExtended,
) -> Result<bool, String> {
    let SyncCtx { user_hash, creds, imap_client, event_bus, search_engine, db_pool_manager } = ctx;
    let mut folder_changed = false;

    // Fetch only messages whose flags changed since our cached modseq.
    let (changed, new_modseq) = match imap_client.fetch_changed_flags(creds, folder_name, cached_modseq).await {
        Ok(result) => result,
        Err(e) => {
            tracing::debug!(
                folder = %folder_name,
                error = %e,
                "CONDSTORE fetch failed, falling back to full sync"
            );
            return sync_full(ctx, folder_name, status).await;
        }
    };

    // Apply changed flags.
    db::pool::with_user_db(db_pool_manager, user_hash, {
        let folder_name = folder_name.to_string();
        let changed = changed.clone();
        move |conn| {
            for (uid, flags) in &changed {
                let mut sorted = flags.clone();
                sorted.sort();
                let flags_csv = sorted.join(",");
                let _ = db::messages::update_message_flags(conn, &folder_name, *uid, &flags_csv);
            }
            Ok(())
        }
    })
    .await
    .map_err(|e| format!("DB error: {e}"))?;
    if !changed.is_empty() {
        folder_changed = true;
    }

    // Detect deletions: if server count < cached count, some messages were removed.
    let cached_count = db::pool::with_user_db(db_pool_manager, user_hash, {
        let folder_name = folder_name.to_string();
        move |conn| Ok(db::messages::count_messages(conn, &folder_name).unwrap_or(0))
    })
    .await
    .map_err(|e| format!("DB error: {e}"))?;

    if status.exists < cached_count {
        // Need to fetch all UIDs to find which ones were deleted.
        if let Ok(imap_state) = imap_client.fetch_uids_and_flags(creds, folder_name).await {
            db::pool::with_user_db(db_pool_manager, user_hash, {
                let folder_name = folder_name.to_string();
                let user = user_hash.to_string();
                move |conn| {
                    let imap_uids: HashSet<u32> = imap_state.iter().map(|(uid, _)| *uid).collect();
                    let cached = db::messages::get_all_uids_and_flags(conn, &folder_name)
                        .unwrap_or_default();
                    let mut any_deleted = false;
                    let vanished: Vec<u32> = cached.iter().map(|(u, _)| *u).filter(|u| !imap_uids.contains(u)).collect();
                    // Moved by another mail program: no new mail where it went.
                    crate::webhooks::note_left(conn, &user, &folder_name, &vanished);
                    // Fetched mail deleted by another mail program (see fetch::cleanup).
                    if let Err(e) = db::fetch_accounts::record_vanished(conn, &folder_name, &vanished, crate::body_cache::now()) {
                        tracing::debug!(error = %e, "Recording deleted mail failed");
                    }
                    for (uid, _) in &cached {
                        if !imap_uids.contains(uid) {
                            let _ = db::messages::delete_message(conn, &folder_name, *uid);
                            any_deleted = true;
                            tracing::debug!(
                                folder = %folder_name,
                                uid = uid,
                                "Removed deleted message from cache (CONDSTORE path)"
                            );
                        }
                    }
                    Ok(any_deleted)
                }
            })
            .await
            .map_err(|e| format!("DB error: {e}"))
            .map(|any_deleted| {
                if any_deleted {
                    folder_changed = true;
                }
            })?;
        }
    }

    // Detect new messages.
    let max_cached_uid = db::pool::with_user_db(db_pool_manager, user_hash, {
        let folder_name = folder_name.to_string();
        move |conn| Ok(db::messages::max_uid(conn, &folder_name).unwrap_or(0))
    })
    .await
    .map_err(|e| format!("DB error: {e}"))?;

    if status.uid_next > max_cached_uid + 1 {
        let new = fetch_and_store_new(
            user_hash, creds, imap_client, folder_name, max_cached_uid + 1, search_engine, db_pool_manager,
        ).await;

        let _ = db::pool::with_user_db(db_pool_manager, user_hash, {
            let folder_name = folder_name.to_string();
            move |conn| db::folders::refresh_unread_count(conn, &folder_name)
        })
        .await;
        folder_changed = true;
        if let Some(event) = new.event(user_hash, folder_name, true) {
            event_bus.publish(user_hash, event).await;
        }
    }

    // Update stored modseq.
    let final_modseq = if new_modseq > 0 { new_modseq } else { status.highest_modseq };
    let _ = db::pool::with_user_db(db_pool_manager, user_hash, {
        let folder_name = folder_name.to_string();
        let uid_validity = status.uid_validity;
        let exists = status.exists;
        move |conn| db::folders::update_folder_sync_status(conn, &folder_name, uid_validity, exists, final_modseq)
    })
    .await;

    if folder_changed {
        event_bus
            .publish(
                user_hash,
                MailEvent::FlagsChanged {
                    folder: folder_name.to_string(),
                },
            )
            .await;
    }

    Ok(folder_changed)
}

/// Full fetch fallback: fetch all UIDs+FLAGS and reconcile (original behavior).
async fn sync_full(
    ctx: SyncCtx<'_>,
    folder_name: &str,
    status: &crate::imap::types::FolderStatusExtended,
) -> Result<bool, String> {
    let SyncCtx { user_hash, creds, imap_client, event_bus, search_engine, db_pool_manager } = ctx;
    let cached = db::pool::with_user_db(db_pool_manager, user_hash, {
        let folder_name = folder_name.to_string();
        move |conn| db::messages::get_all_uids_and_flags(conn, &folder_name)
    })
    .await
    .map_err(|e| format!("DB error: {e}"))?;

    // Nothing cached (a folder the user never opened): there is nothing to
    // reconcile; the gap fill in `run_sync` loads it in batches. Only record
    // the server's counts. Marking the empty cache fresh made the next open
    // show an empty folder and the folder list recount its unread messages
    // from the empty cache; storing the modseq sent the next sync down the
    // CONDSTORE path, which downloaded the whole folder in one fetch.
    if cached.is_empty() {
        let _ = db::pool::with_user_db(db_pool_manager, user_hash, {
            let folder_name = folder_name.to_string();
            let uid_validity = status.uid_validity;
            let exists = status.exists;
            move |conn| db::folders::update_folder_server_counts(conn, &folder_name, uid_validity, exists)
        })
        .await;
        return Ok(false);
    }

    let max_cached_uid = cached.iter().map(|(uid, _)| *uid).max().unwrap_or(0);

    let imap_state = match imap_client.fetch_uids_and_flags(creds, folder_name).await {
        Ok(state) => state,
        Err(e) => {
            tracing::debug!(
                folder = %folder_name,
                error = %e,
                "Skipping folder sync (full fetch failed)"
            );
            return Ok(false);
        }
    };

    let imap_map: HashMap<u32, String> = imap_state
        .into_iter()
        .map(|(uid, flags)| {
            let mut sorted = flags;
            sorted.sort();
            (uid, sorted.join(","))
        })
        .collect();

    let mut folder_changed = db::pool::with_user_db(db_pool_manager, user_hash, {
        let folder_name = folder_name.to_string();
        let cached = cached.clone();
        let imap_map = imap_map.clone();
        let uid_validity = status.uid_validity;
        let exists = status.exists;
        let highest_modseq = status.highest_modseq;
        let user = user_hash.to_string();
        move |conn| {
            let mut folder_changed = false;
            let vanished: Vec<u32> = cached.iter().map(|(u, _)| *u).filter(|u| !imap_map.contains_key(u)).collect();
            // Moved by another mail program: no new mail where it went.
            crate::webhooks::note_left(conn, &user, &folder_name, &vanished);
            // Fetched mail deleted by another mail program (see fetch::cleanup).
            if let Err(e) = db::fetch_accounts::record_vanished(conn, &folder_name, &vanished, crate::body_cache::now()) {
                tracing::debug!(error = %e, "Recording deleted mail failed");
            }
            for (uid, cached_flags_csv) in &cached {
                match imap_map.get(uid) {
                    None => {
                        let _ = db::messages::delete_message(conn, &folder_name, *uid);
                        folder_changed = true;
                        tracing::debug!(
                            folder = %folder_name,
                            uid = uid,
                            "Removed deleted message from cache"
                        );
                    }
                    Some(imap_flags_csv) => {
                        let mut cached_sorted: Vec<&str> = cached_flags_csv.split(',').collect();
                        cached_sorted.sort();
                        let cached_normalized = cached_sorted.join(",");

                        if cached_normalized != *imap_flags_csv {
                            let _ = db::messages::update_message_flags(
                                conn,
                                &folder_name,
                                *uid,
                                imap_flags_csv,
                            );
                            folder_changed = true;
                        }
                    }
                }
            }

            let _ = db::folders::update_folder_sync_status(
                conn, &folder_name, uid_validity, exists, highest_modseq,
            );
            Ok(folder_changed)
        }
    })
    .await
    .map_err(|e| format!("DB error: {e}"))?;

    // Detect new messages (present on server, absent from cache).
    let has_new = imap_map.keys().any(|uid| *uid > max_cached_uid);
    if has_new {
        let new = fetch_and_store_new(
            user_hash, creds, imap_client, folder_name, max_cached_uid + 1, search_engine, db_pool_manager,
        ).await;

        if new.count > 0 {
            let _ = db::pool::with_user_db(db_pool_manager, user_hash, {
                let folder_name = folder_name.to_string();
                move |conn| db::folders::refresh_unread_count(conn, &folder_name)
            })
            .await;
            folder_changed = true;
            if let Some(event) = new.event(user_hash, folder_name, false) {
                event_bus.publish(user_hash, event).await;
            }
        }
    }

    if folder_changed {
        event_bus
            .publish(
                user_hash,
                MailEvent::FlagsChanged {
                    folder: folder_name.to_string(),
                },
            )
            .await;
    }

    Ok(folder_changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use crate::imap::client::mock::MockImapClient;
    use crate::imap::client::{EmailAddress, ImapMessageHeader};
    use crate::imap::types::FolderStatusExtended;
    use tempfile::TempDir;

    fn test_db_pool_manager(data_dir: &std::path::Path) -> Arc<db::pool::DbPoolManager> {
        Arc::new(db::pool::DbPoolManager::new(
            data_dir.to_str().unwrap().to_string(),
            4,
            std::time::Duration::from_secs(600),
            500,
        ))
    }

    fn test_creds() -> ImapCredentials {
        ImapCredentials {
            host: "imap.example.com".to_string(),
            port: 993,
            tls: true,
            email: "alice@example.com".to_string(),
            password: crate::test_support::FAKE_PASSWORD.to_string(),
        }
    }

    fn new_header(uid: u32, subject: &str, sender: &str) -> ImapMessageHeader {
        ImapMessageHeader {
            uid,
            subject: Some(subject.to_string()),
            from: vec![EmailAddress {
                name: Some(sender.to_string()),
                address: format!("{sender}@example.com"),
            }],
            to: vec![],
            date: Some("2024-01-01T10:00:00Z".to_string()),
            date_epoch: uid as i64,
            flags: vec![],
            has_attachments: false,
            size: 1024,
            message_id: None,
            in_reply_to: None,
            references: None,
            cc: vec![],
            reaction: None,
            fetched_from: None,
            delivered_to: vec![], arrived: None,
        }
    }

    /// Seed a fresh user DB with an INBOX folder containing one cached
    /// message (uid 1), and return the user_hash used.
    async fn seed_user_with_one_message(data_dir: &std::path::Path, highest_modseq: u64) -> String {
        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        crate::auth::user_data::provision_user_data(data_dir.to_str().unwrap(), &user_hash).unwrap();

        let db_pool_manager = test_db_pool_manager(data_dir);
        db::pool::with_user_db(&db_pool_manager, &user_hash, move |conn| {
            db::folders::upsert_folder(conn, UpsertFolderParams { name: "INBOX", delimiter: None, parent: None, flags_csv: "", is_subscribed: true, total_count: 1, unread_count: 0, uid_validity: 1, highest_modseq })?;
            db::messages::upsert_message(conn, "INBOX", 1, UpsertMessageParams { message_id: None, in_reply_to: None, references_header: None, subject: "Existing", from_address: "carol@example.com", from_name: "Carol", to_json: "[]", cc_json: "[]", date: "2024-01-01T00:00:00Z", date_epoch: 1, flags_csv: "", size: 512, has_attachments: false, snippet: "", reaction: None })?;
            Ok(())
        })
        .await
        .unwrap();

        user_hash
    }

    /// A reply in a muted conversation skips the inbox: read, in the archive,
    /// no new mail; other new mail stays (crate::mute).
    #[tokio::test]
    async fn muted_replies_leave_the_inbox_as_they_arrive() {
        let data_dir = TempDir::new().unwrap();
        let user_hash = seed_user_with_one_message(data_dir.path(), 0).await;
        let db_pool_manager = test_db_pool_manager(data_dir.path());
        db::pool::with_user_db(&db_pool_manager, &user_hash, |conn| {
            db::folders::upsert_folder(conn, UpsertFolderParams { name: "Archive", delimiter: None, parent: None, flags_csv: "", is_subscribed: true, total_count: 0, unread_count: 0, uid_validity: 1, highest_modseq: 0 })?;
            db::mute::mute(conn, "<root@example.com>", "Plans", 1)
        })
        .await
        .unwrap();
        let muted = ImapMessageHeader {
            message_id: Some("<re@example.org>".into()),
            in_reply_to: Some("<root@example.com>".into()),
            references: Some("<root@example.com>".into()),
            ..new_header(2, "Re: Plans", "Bob")
        };
        let other = ImapMessageHeader { message_id: Some("<new@example.org>".into()), ..new_header(3, "Hello", "Carol") };
        let mock = MockImapClient::new().with_headers(vec![muted, other]).with_mailbox(&[("INBOX", 3), ("Archive", 0)]);
        let search_engine = crate::search::engine::SearchEngine::new(data_dir.path().to_path_buf());

        let new = fetch_and_store_new(&user_hash, &test_creds(), &mock, "INBOX", 2, &search_engine, &db_pool_manager).await;
        assert_eq!((new.count, new.loud, new.latest_uid), (1, 1, Some(3)), "only the other mail is new");
        assert_eq!(*mock.moves.lock().unwrap(), [("INBOX".to_string(), vec![2], "Archive".to_string())]);
        let inbox: Vec<u32> = db::pool::with_user_db(&db_pool_manager, &user_hash, |conn| {
            Ok(db::messages::get_messages(conn, "INBOX", 0, 10)?.into_iter().map(|m| m.uid).collect())
        })
        .await
        .unwrap();
        assert_eq!(inbox, vec![3, 1]);
    }

    /// A webhook covering other folders hears of mail filed or delivered
    /// there, not of mail the user moved there in Rave or that another mail
    /// program moved out of a folder the sync saw it leave
    /// (crate::webhooks::folders).
    #[tokio::test]
    async fn mail_filed_into_another_folder_is_new_for_webhooks_moves_are_not() {
        let data_dir = TempDir::new().unwrap();
        let user_hash = seed_user_with_one_message(data_dir.path(), 0).await;
        let db_pool_manager = test_db_pool_manager(data_dir.path());
        let user = user_hash.clone();
        db::pool::with_user_db(&db_pool_manager, &user_hash, move |conn| {
            db::folders::upsert_folder(conn, UpsertFolderParams { name: "Receipts", delimiter: None, parent: None, flags_csv: "", is_subscribed: true, total_count: 0, unread_count: 0, uid_validity: 3, highest_modseq: 0 })?;
            db::messages::upsert_message(conn, "INBOX", 2, UpsertMessageParams { message_id: Some("<wh-moved@example.org>"), in_reply_to: None, references_header: None, subject: "Moved", from_address: "bob@example.org", from_name: "Bob", to_json: "[]", cc_json: "[]", date: "", date_epoch: 2, flags_csv: "", size: 1, has_attachments: false, snippet: "", reaction: None })?;
            let options = serde_json::json!({ "mail_folders": "all" }).to_string();
            let hook = db::webhooks::Hook {
                id: "wh_folders01".into(), name: "Agent".into(), url_sealed: vec![1], url_display: "https://hooks.example.com".into(),
                secret_sealed: vec![1], prev_secret_sealed: None, prev_secret_until: None, scopes: "mail.read".into(),
                events: "message.received".into(), options, token_id: None, enabled: true, disabled_reason: None, fail_streak: 0,
                first_fail_at: None, last_success_at: None, last_error: None, last_attempt_at: None, created_at: 1, updated_at: 1,
            };
            db::webhooks::insert(conn, &hook, 5)?;
            // The user moves INBOX 2 to Receipts in Rave.
            crate::mute::note_move(conn, &user, "INBOX", &[2], "Receipts");
            Ok(())
        })
        .await
        .unwrap();
        let header = |uid: u32, mid: &str| ImapMessageHeader { message_id: Some(mid.into()), arrived: Some(1_900_000_000), ..new_header(uid, "Receipt", "Shop") };
        let mock = MockImapClient::new()
            .with_headers(vec![header(1, "<wh-filed@example.org>"), header(2, "<wh-moved@example.org>")])
            .with_mailbox(&[("INBOX", 1), ("Receipts", 2)]);
        let search_engine = crate::search::engine::SearchEngine::new(data_dir.path().to_path_buf());
        let new = fetch_and_store_new(&user_hash, &test_creds(), &mock, "Receipts", 1, &search_engine, &db_pool_manager).await;
        assert_eq!(new.count, 2);
        assert_eq!(new.arrivals, vec![1], "the filed one only");
        // Gone from a folder in a sync (moved by another mail program), then found here.
        crate::webhooks::folders::note_left_ids(&user_hash, ["<wh-other-app@example.org>".to_string()]);
        let mock = MockImapClient::new().with_headers(vec![header(3, "<wh-other-app@example.org>")]).with_mailbox(&[("Receipts", 3)]);
        let new = fetch_and_store_new(&user_hash, &test_creds(), &mock, "Receipts", 3, &search_engine, &db_pool_manager).await;
        assert_eq!((new.count, new.arrivals.len()), (1, 0));
        // The inbox has its own path (after Rave's filter rules).
        let mock = MockImapClient::new().with_headers(vec![header(5, "<wh-inbox@example.org>")]).with_mailbox(&[("INBOX", 5)]);
        let new = fetch_and_store_new(&user_hash, &test_creds(), &mock, "INBOX", 5, &search_engine, &db_pool_manager).await;
        assert_eq!((new.count, new.arrivals.len()), (1, 0));
    }

    /// Mail of a muted conversation that comes into the inbox again stays
    /// there: moved back in Rave or another app, back from snooze or a
    /// follow-up, or there before the mute. Only a new reply leaves, and is
    /// marked read in the archive after the move.
    #[tokio::test]
    async fn mail_that_comes_back_into_a_muted_inbox_stays() {
        let data_dir = TempDir::new().unwrap();
        let user_hash = seed_user_with_one_message(data_dir.path(), 0).await;
        let db_pool_manager = test_db_pool_manager(data_dir.path());
        db::pool::with_user_db(&db_pool_manager, &user_hash, |conn| {
            db::folders::upsert_folder(conn, UpsertFolderParams { name: "Archive", delimiter: None, parent: None, flags_csv: "", is_subscribed: true, total_count: 1, unread_count: 0, uid_validity: 1, highest_modseq: 0 })?;
            // Another mail app moved this one to the inbox; the cache still has it here.
            db::messages::upsert_message(conn, "Archive", 1, UpsertMessageParams { message_id: Some("<cb-other-app@example.org>"), in_reply_to: Some("<cb-root@example.com>"), references_header: Some("<cb-root@example.com>"), subject: "Re: Plans", from_address: "bob@example.org", from_name: "Bob", to_json: "[]", cc_json: "[]", date: "", date_epoch: 15_000, flags_csv: "\\Seen", size: 1, has_attachments: false, snippet: "", reaction: None })?;
            db::mute::mute(conn, "<cb-root@example.com>", "Plans", 10_000)
        })
        .await
        .unwrap();
        let reply = |uid: u32, mid: &str, arrived: i64| ImapMessageHeader {
            message_id: Some(mid.into()),
            in_reply_to: Some("<cb-root@example.com>".into()),
            references: Some("<cb-root@example.com>".into()),
            arrived: Some(arrived),
            ..new_header(uid, "Re: Plans", "Bob")
        };
        crate::mute::note_moved_in(&user_hash, ["<cb-moved@example.org>".to_string()]);
        crate::snooze::mark_returned(&user_hash, ["<cb-woken@example.org>".to_string()]);
        let mock = MockImapClient::new()
            .with_headers(vec![
                reply(2, "<cb-before@example.org>", 5_000),
                reply(3, "<cb-moved@example.org>", 20_000),
                reply(4, "<cb-woken@example.org>", 20_000),
                reply(5, "<cb-other-app@example.org>", 15_000),
                reply(6, "<cb-new@example.org>", 20_000),
            ])
            .with_mailbox(&[("INBOX", 6), ("Archive", 1)]);
        let search_engine = crate::search::engine::SearchEngine::new(data_dir.path().to_path_buf());

        let new = fetch_and_store_new(&user_hash, &test_creds(), &mock, "INBOX", 2, &search_engine, &db_pool_manager).await;
        assert_eq!((new.count, new.loud), (4, 0), "what stays is still no new mail");
        assert_eq!(*mock.moves.lock().unwrap(), [("INBOX".to_string(), vec![6], "Archive".to_string())]);
        // Read only after the move, in the archive, under its new UID.
        assert_eq!(*mock.flag_changes.lock().unwrap(), [("Archive".to_string(), vec![2], vec!["\\Seen".to_string()], true)]);
        let inbox: Vec<u32> = db::pool::with_user_db(&db_pool_manager, &user_hash, |conn| {
            Ok(db::messages::get_messages(conn, "INBOX", 0, 10)?.into_iter().map(|m| m.uid).collect())
        })
        .await
        .unwrap();
        assert_eq!(inbox, vec![5, 4, 3, 2, 1]);
    }

    /// When the archive move fails, muted mail is left as it came: unread.
    #[tokio::test]
    async fn muted_mail_that_cannot_be_archived_stays_unread() {
        let data_dir = TempDir::new().unwrap();
        let user_hash = seed_user_with_one_message(data_dir.path(), 0).await;
        let db_pool_manager = test_db_pool_manager(data_dir.path());
        db::pool::with_user_db(&db_pool_manager, &user_hash, |conn| {
            db::folders::upsert_folder(conn, UpsertFolderParams { name: "Archive", delimiter: None, parent: None, flags_csv: "", is_subscribed: true, total_count: 0, unread_count: 0, uid_validity: 1, highest_modseq: 0 })?;
            db::mute::mute(conn, "<uf-root@example.com>", "Plans", 1)
        })
        .await
        .unwrap();
        let muted = ImapMessageHeader {
            message_id: Some("<uf-re@example.org>".into()),
            in_reply_to: Some("<uf-root@example.com>".into()),
            ..new_header(2, "Re: Plans", "Bob")
        };
        let mock = MockImapClient::new().with_headers(vec![muted]).with_mailbox(&[("INBOX", 2), ("Archive", 0)]);
        mock.moves_until_failure(Some(0));
        let search_engine = crate::search::engine::SearchEngine::new(data_dir.path().to_path_buf());

        let new = fetch_and_store_new(&user_hash, &test_creds(), &mock, "INBOX", 2, &search_engine, &db_pool_manager).await;
        assert_eq!((new.count, new.loud), (1, 0));
        assert!(mock.flag_changes.lock().unwrap().is_empty(), "not marked read");
    }

    #[tokio::test]
    async fn local_tags_are_pushed_as_keywords_once() {
        let data_dir = TempDir::new().unwrap();
        let user_hash = seed_user_with_one_message(data_dir.path(), 0).await;
        let db_pool_manager = test_db_pool_manager(data_dir.path());
        db::pool::with_user_db(&db_pool_manager, &user_hash, |conn| {
            db::folders::upsert_folder(conn, UpsertFolderParams { name: "Archive", delimiter: None, parent: None, flags_csv: "", is_subscribed: true, total_count: 1, unread_count: 0, uid_validity: 1, highest_modseq: 0 })?;
            db::messages::upsert_message(conn, "Archive", 7, UpsertMessageParams { message_id: None, in_reply_to: None, references_header: None, subject: "Old", from_address: "carol@example.com", from_name: "Carol", to_json: "[]", cc_json: "[]", date: "2024-01-01T00:00:00Z", date_epoch: 1, flags_csv: "\\Seen", size: 512, has_attachments: false, snippet: "", reaction: None })?;
            db::tags::create_tag(conn, "t1", "Urgent", "#000")?;
            db::tags::add_tag_to_message(conn, "t1", 1, "INBOX")?;
            db::tags::add_tag_to_message(conn, "t1", 7, "Archive")?;
            conn.execute("INSERT INTO user_meta (key, value) VALUES ('tags_to_push', '1')", []).map_err(|e| e.to_string())?;
            Ok(())
        })
        .await
        .unwrap();

        let mock = Arc::new(MockImapClient::new().with_keywordless_folders(&["Archive"]));
        let creds = test_creds();
        let event_bus = EventBus::new();
        let search_engine = crate::search::engine::SearchEngine::new(data_dir.path().to_path_buf());
        let ctx = SyncCtx { user_hash: &user_hash, creds: &creds, imap_client: mock.as_ref(), event_bus: &event_bus, search_engine: &search_engine, db_pool_manager: &db_pool_manager };
        assert!(push_pending_tag_keywords(ctx).await);
        // A second cycle has nothing left to push.
        assert!(!push_pending_tag_keywords(ctx).await);
        assert_eq!(
            *mock.keyword_stores.lock().unwrap(),
            [("INBOX".to_string(), vec![1], vec!["urgent".to_string()], true)]
        );

        let (inbox_flags, local) = db::pool::with_user_db(&db_pool_manager, &user_hash, |conn| {
            let flags = db::messages::get_single_message(conn, "INBOX", 1)?.unwrap().flags;
            let local: Vec<(String, u32)> = conn
                .prepare("SELECT message_folder, message_uid FROM message_tags").unwrap()
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap()
                .collect::<Result<_, _>>().unwrap();
            Ok((flags, local))
        })
        .await
        .unwrap();
        assert_eq!(inbox_flags, "urgent");
        // The folder that refuses keywords keeps its tag locally.
        assert_eq!(local, [("Archive".to_string(), 7)]);
    }

    #[tokio::test]
    async fn source_backfill_reads_cached_headers_then_the_server() {
        let data_dir = TempDir::new().unwrap();
        // Its own user: the backfill's progress is kept per user in memory.
        let user_hash = crate::auth::user_data::hash_email("sources-backfill@example.com");
        crate::auth::user_data::provision_user_data(data_dir.path().to_str().unwrap(), &user_hash).unwrap();
        let db_pool_manager = test_db_pool_manager(data_dir.path());
        db::pool::with_user_db(&db_pool_manager, &user_hash, |conn| {
            db::folders::upsert_folder(conn, UpsertFolderParams { name: "INBOX", delimiter: None, parent: None, flags_csv: "", is_subscribed: true, total_count: 5, unread_count: 5, uid_validity: 1, highest_modseq: 0 })?;
            for uid in 1..=5u32 {
                db::messages::upsert_message(conn, "INBOX", uid, UpsertMessageParams { message_id: None, in_reply_to: None, references_header: None, subject: "Old", from_address: "carol@example.com", from_name: "Carol", to_json: "[]", cc_json: "[]", date: "", date_epoch: i64::from(uid), flags_csv: "", size: 1, has_attachments: false, snippet: "", reaction: None })?;
            }
            db::messages::set_fetched_from(conn, "INBOX", 4, Some("Known"))?;
            // The accounts the headers name (a header naming none would not count).
            for name in ["Work", "Gmail"] {
                db::fetch_accounts::insert_account(conn, &test_account(name, None), b"x", 1)?;
            }
            // Opened before: its headers are cached (below Dovecot's own).
            conn.execute("UPDATE messages SET raw_headers = 'Return-Path: <a@example.com>\r\nX-Rave-Fetched-From: Gmail\r\nFrom: a@example.com\r\n' WHERE uid = 5", [])
                .map_err(|e| e.to_string())?;
            Ok(())
        })
        .await
        .unwrap();
        // The server: 3 came from Work, 2 directly, 1 without the field list.
        let mock = Arc::new(MockImapClient::new().with_headers(vec![
            ImapMessageHeader { fetched_from: Some("Work".into()), ..new_header(3, "Old", "Carol") },
            ImapMessageHeader { fetched_from: Some(String::new()), ..new_header(2, "Old", "Carol") },
            new_header(1, "Old", "Carol"),
        ]));
        let creds = test_creds();
        let event_bus = EventBus::new();
        let search_engine = crate::search::engine::SearchEngine::new(data_dir.path().to_path_buf());
        let ctx = SyncCtx { user_hash: &user_hash, creds: &creds, imap_client: mock.as_ref(), event_bus: &event_bus, search_engine: &search_engine, db_pool_manager: &db_pool_manager };
        assert!(backfill_sources(ctx).await.is_some());
        // Done: nothing is asked again.
        assert!(backfill_sources(ctx).await.is_none());

        let sources: Vec<(u32, Option<String>)> = db::pool::with_user_db(&db_pool_manager, &user_hash, |conn| {
            let mut stmt = conn.prepare("SELECT uid, fetched_from FROM messages ORDER BY uid").map_err(|e| e.to_string())?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map_err(|e| e.to_string())?;
            rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
        })
        .await
        .unwrap();
        let s = |v: &str| Some(v.to_string());
        assert_eq!(sources, vec![(1, s("")), (2, s("")), (3, s("Work")), (4, s("Known")), (5, s("Gmail"))]);
    }

    /// Mail addressed to a connected account is its mail, whichever way it
    /// came; a new account makes the direct mail be classified again.
    #[tokio::test]
    async fn source_backfill_classifies_by_recipient_and_again_after_an_account_is_added() {
        let data_dir = TempDir::new().unwrap();
        let user_hash = crate::auth::user_data::hash_email("sources-recipient@example.com");
        crate::auth::user_data::provision_user_data(data_dir.path().to_str().unwrap(), &user_hash).unwrap();
        let db_pool_manager = test_db_pool_manager(data_dir.path());
        let to = |a: &str| EmailAddress { name: None, address: a.to_string() };
        db::pool::with_user_db(&db_pool_manager, &user_hash, |conn| {
            db::folders::upsert_folder(conn, UpsertFolderParams { name: "INBOX", delimiter: None, parent: None, flags_csv: "", is_subscribed: true, total_count: 4, unread_count: 0, uid_validity: 1, highest_modseq: 0 })?;
            for uid in 1..=4u32 {
                db::messages::upsert_message(conn, "INBOX", uid, UpsertMessageParams { message_id: None, in_reply_to: None, references_header: None, subject: "S", from_address: "carol@example.com", from_name: "Carol", to_json: r#"[{"name":null,"address":"list@example.org"}]"#, cc_json: "[]", date: "", date_epoch: i64::from(uid), flags_csv: "", size: 1, has_attachments: false, snippet: "", reaction: None })?;
            }
            // Opened before: forwarded by the account's server, then delivered here.
            conn.execute("UPDATE messages SET raw_headers = 'Delivered-To: me@example.com\r\nDelivered-To: Work@Example.com\r\nTo: list@example.org\r\n' WHERE uid = 1", [])
                .map_err(|e| e.to_string())?;
            db::fetch_accounts::insert_account(conn, &test_account("Gmail", None), b"x", 1)?;
            Ok(())
        })
        .await
        .unwrap();
        let mock = Arc::new(MockImapClient::new().with_headers(vec![
            // Cc'd to the account.
            ImapMessageHeader { fetched_from: Some(String::new()), to: vec![to("me@example.com")], cc: vec![to("WORK@example.com")], ..new_header(2, "S", "Carol") },
            // Fetched by Rave from Gmail, addressed to the work account: Gmail
            // until that account exists, then the work account.
            ImapMessageHeader { fetched_from: Some("Gmail".into()), to: vec![to("work@example.com")], ..new_header(3, "S", "Carol") },
            // To nobody known.
            ImapMessageHeader { fetched_from: Some(String::new()), to: vec![to("me@example.com")], ..new_header(4, "S", "Carol") },
        ]));
        let creds = test_creds();
        let event_bus = EventBus::new();
        let search_engine = crate::search::engine::SearchEngine::new(data_dir.path().to_path_buf());
        let ctx = SyncCtx { user_hash: &user_hash, creds: &creds, imap_client: mock.as_ref(), event_bus: &event_bus, search_engine: &search_engine, db_pool_manager: &db_pool_manager };
        let sources = || async {
            db::pool::with_user_db(&db_pool_manager, &user_hash, |conn| {
                let mut stmt = conn.prepare("SELECT fetched_from FROM messages ORDER BY uid").map_err(|e| e.to_string())?;
                let rows = stmt.query_map([], |r| r.get::<_, Option<String>>(0)).map_err(|e| e.to_string())?;
                rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
            })
            .await
            .unwrap()
        };
        let s = |v: &str| Some(v.to_string());

        // No work account yet: only the Gmail header counts.
        assert!(backfill_sources(ctx).await.is_some());
        assert!(backfill_sources(ctx).await.is_none());
        assert_eq!(sources().await, vec![s(""), s(""), s("Gmail"), s("")]);

        // The account is added: its rows reset, the backfill starts over.
        let reset = db::pool::with_user_db(&db_pool_manager, &user_hash, |conn| {
            let fields = db::fetch_accounts::AccountFields { username: "work@example.com".into(), ..test_account("Work", None) };
            db::fetch_accounts::insert_account(conn, &fields, b"x", 1)?;
            crate::fetch::source::reclassify(conn, &["Work"])
        })
        .await
        .unwrap();
        assert_eq!(reset, 4);
        assert_eq!(sources().await, vec![None, None, None, None]);
        restart_source_backfill(&user_hash);
        assert!(backfill_sources(ctx).await.is_some());
        assert_eq!(sources().await, vec![s("Work"), s("Work"), s("Work"), s("")]);
    }

    /// An account with a login that is no address (it matches no recipient).
    fn test_account(name: &str, deliver_folder: Option<&str>) -> db::fetch_accounts::AccountFields {
        db::fetch_accounts::AccountFields {
            name: name.into(), host: "imap.example.com".into(), port: 993, security: "tls".into(), username: format!("{}-login", name.to_lowercase()),
            auth: "password".into(), fetch_spam: false, enabled: true, apply_filters: false, cleanup_days: None, backfill_days: None,
            local_login: "me@example.com".into(), deliver_folder: deliver_folder.map(str::to_string), mirror_deletes: None,
        }
    }

    /// A folder an account delivers into is that account's inbox: its old
    /// and imported mail (no `X-Rave-Fetched-From`) is the account's, by
    /// recipient or else because it is there; the backfill goes on to it
    /// after the inbox, and an account change resets it too.
    #[tokio::test]
    async fn source_backfill_covers_the_folders_accounts_deliver_into() {
        let data_dir = TempDir::new().unwrap();
        let user_hash = crate::auth::user_data::hash_email("sources-deliver-folder@example.com");
        crate::auth::user_data::provision_user_data(data_dir.path().to_str().unwrap(), &user_hash).unwrap();
        let db_pool_manager = test_db_pool_manager(data_dir.path());
        db::pool::with_user_db(&db_pool_manager, &user_hash, |conn| {
            let fields = db::fetch_accounts::AccountFields { username: "me@company.example".into(), ..test_account("Company", Some("Company")) };
            db::fetch_accounts::insert_account(conn, &fields, b"x", 1)?;
            for folder in ["INBOX", "Company"] {
                db::folders::upsert_folder(conn, UpsertFolderParams { name: folder, delimiter: None, parent: None, flags_csv: "", is_subscribed: true, total_count: 2, unread_count: 0, uid_validity: 1, highest_modseq: 0 })?;
            }
            let msg = |folder: &str, uid: u32, raw: &str| -> Result<(), String> {
                db::messages::upsert_message(conn, folder, uid, UpsertMessageParams { message_id: None, in_reply_to: None, references_header: None, subject: "S", from_address: "me@here.example", from_name: "Me", to_json: "[]", cc_json: "[]", date: "", date_epoch: i64::from(uid), flags_csv: "", size: 1, has_attachments: false, snippet: "", reaction: None })?;
                conn.execute("UPDATE messages SET raw_headers = ?1 WHERE folder = ?2 AND uid = ?3", rusqlite::params![raw, folder, uid]).map_err(|e| e.to_string())?;
                Ok(())
            };
            // Imported into the account's folder: addressed to it, without the header.
            msg("Company", 2329, "Delivered-To: me@company.example\r\nFrom: me@here.example\r\nTo: me@company.example\r\n")?;
            // There too, addressed to no account: still the account's.
            msg("Company", 2330, "From: news@example.org\r\nTo: list@example.org\r\n")?;
            // Direct inbox mail stays direct.
            msg("INBOX", 1, "From: news@example.org\r\nTo: me@here.example\r\n")?;
            Ok(())
        })
        .await
        .unwrap();
        let mock = Arc::new(MockImapClient::new());
        let creds = test_creds();
        let event_bus = EventBus::new();
        let search_engine = crate::search::engine::SearchEngine::new(data_dir.path().to_path_buf());
        let ctx = SyncCtx { user_hash: &user_hash, creds: &creds, imap_client: mock.as_ref(), event_bus: &event_bus, search_engine: &search_engine, db_pool_manager: &db_pool_manager };
        let sources = || async {
            db::pool::with_user_db(&db_pool_manager, &user_hash, |conn| {
                let mut stmt = conn.prepare("SELECT folder, uid, fetched_from FROM messages ORDER BY folder, uid").map_err(|e| e.to_string())?;
                let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, u32>(1)?, r.get::<_, Option<String>>(2)?))).map_err(|e| e.to_string())?;
                rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
            })
            .await
            .unwrap()
        };
        let row = |f: &str, uid: u32, v: Option<&str>| (f.to_string(), uid, v.map(str::to_string));
        let classified = vec![row("Company", 2329, Some("Company")), row("Company", 2330, Some("Company")), row("INBOX", 1, Some(""))];

        assert_eq!(backfill_sources(ctx).await.as_deref(), Some("INBOX"));
        assert_eq!(backfill_sources(ctx).await.as_deref(), Some("Company"));
        assert!(backfill_sources(ctx).await.is_none());
        assert_eq!(sources().await, classified);

        // An account change resets the account's folder as well as the inbox.
        let reset = db::pool::with_user_db(&db_pool_manager, &user_hash, |conn| crate::fetch::source::reclassify(conn, &["Company"])).await.unwrap();
        assert_eq!(reset, 3);
        restart_source_backfill(&user_hash);
        while backfill_sources(ctx).await.is_some() {}
        assert_eq!(sources().await, classified);
    }

    /// Two accounts fetched over LMTP with filters on, where a Sieve rule
    /// (not "deliver to folder") files one account's mail into a folder of
    /// its name, and an outside fetcher delivers there too. Until the folder
    /// is chosen as the account's, Rave cannot know it is the account's: the
    /// backfill does not visit it. Once chosen, its rows are the account's
    /// (whoever fetched them), and the inbox still knows the account, as mail
    /// no rule files stays there.
    #[tokio::test]
    async fn source_backfill_with_a_sieve_filed_account_folder() {
        let data_dir = TempDir::new().unwrap();
        let user_hash = crate::auth::user_data::hash_email("sources-sieve-folder@example.com");
        crate::auth::user_data::provision_user_data(data_dir.path().to_str().unwrap(), &user_hash).unwrap();
        let db_pool_manager = test_db_pool_manager(data_dir.path());
        let filtered = |name: &str, username: &str| db::fetch_accounts::AccountFields { username: username.into(), apply_filters: true, ..test_account(name, None) };
        let company = db::pool::with_user_db(&db_pool_manager, &user_hash, move |conn| {
            db::fetch_accounts::insert_account(conn, &filtered("Gmail", "first.last@gmail.com"), b"x", 1)?;
            let company = db::fetch_accounts::insert_account(conn, &filtered("Company", "me@company.example"), b"x", 2)?;
            for folder in ["INBOX", "Company"] {
                db::folders::upsert_folder(conn, UpsertFolderParams { name: folder, delimiter: None, parent: None, flags_csv: "", is_subscribed: true, total_count: 3, unread_count: 0, uid_validity: 1, highest_modseq: 0 })?;
            }
            let msg = |folder: &str, uid: u32, to: &str, raw: &str| -> Result<(), String> {
                let to_json = format!(r#"[{{"name":null,"address":"{to}"}}]"#);
                db::messages::upsert_message(conn, folder, uid, UpsertMessageParams { message_id: None, in_reply_to: None, references_header: None, subject: "S", from_address: "news@example.org", from_name: "News", to_json: &to_json, cc_json: "[]", date: "", date_epoch: i64::from(uid), flags_csv: "", size: 1, has_attachments: false, snippet: "", reaction: None })?;
                conn.execute("UPDATE messages SET raw_headers = ?1, fetched_from = '' WHERE folder = ?2 AND uid = ?3", rusqlite::params![raw, folder, uid]).map_err(|e| e.to_string())?;
                Ok(())
            };
            // Delivered by the outside fetcher: no header, addressed to the account.
            msg("Company", 10, "me@company.example", "Delivered-To: me@company.example\r\nTo: me@company.example\r\n")?;
            // Forwarded to Gmail, fetched by the Gmail account, filed by Sieve.
            msg("Company", 11, "me@company.example", "X-Rave-Fetched-From: Gmail\r\nDelivered-To: firstlast@gmail.com\r\nTo: me@company.example\r\n")?;
            // A list mail there that names no account.
            msg("Company", 12, "list@example.org", "Delivered-To: list@example.org\r\nTo: list@example.org\r\n")?;
            // Fetched by the Company account, filed by no rule.
            msg("INBOX", 1, "me@company.example", "X-Rave-Fetched-From: Company\r\nDelivered-To: me@company.example\r\nTo: me@company.example\r\n")?;
            // Direct mail.
            msg("INBOX", 2, "me@here.example", "To: me@here.example\r\n")?;
            Ok(company)
        })
        .await
        .unwrap();
        let mock = Arc::new(MockImapClient::new());
        let creds = test_creds();
        let event_bus = EventBus::new();
        let search_engine = crate::search::engine::SearchEngine::new(data_dir.path().to_path_buf());
        let ctx = SyncCtx { user_hash: &user_hash, creds: &creds, imap_client: mock.as_ref(), event_bus: &event_bus, search_engine: &search_engine, db_pool_manager: &db_pool_manager };
        let sources = || async {
            db::pool::with_user_db(&db_pool_manager, &user_hash, |conn| {
                let mut stmt = conn.prepare("SELECT folder, uid, fetched_from FROM messages ORDER BY folder, uid").map_err(|e| e.to_string())?;
                let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, u32>(1)?, r.get::<_, Option<String>>(2)?))).map_err(|e| e.to_string())?;
                rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
            })
            .await
            .unwrap()
        };
        let row = |f: &str, uid: u32, v: &str| (f.to_string(), uid, Some(v.to_string()));

        // No folder of its own: the Company folder is no source folder.
        let folders = db::pool::with_user_db(&db_pool_manager, &user_hash, crate::fetch::source::source_folders).await.unwrap();
        assert_eq!(folders, vec!["INBOX".to_string()]);

        // The folder chosen (Settings saves it and resets the sources).
        db::pool::with_user_db(&db_pool_manager, &user_hash, move |conn| {
            let fields = db::fetch_accounts::AccountFields { deliver_folder: Some("Company".into()), ..filtered("Company", "me@company.example") };
            db::fetch_accounts::update_account(conn, company, &fields, None, 3)?;
            crate::fetch::source::reclassify(conn, &["Company"])
        })
        .await
        .unwrap();
        restart_source_backfill(&user_hash);
        while backfill_sources(ctx).await.is_some() {}
        assert_eq!(
            sources().await,
            vec![row("Company", 10, "Company"), row("Company", 11, "Company"), row("Company", 12, "Company"), row("INBOX", 1, "Company"), row("INBOX", 2, "")]
        );
    }

    /// A row cached before arrival times counted, dated 16 days ahead, is
    /// noted by V109 and corrected by the next sync in place (the folder
    /// itself unchanged on the server): it then sorts at its arrival time,
    /// below newer mail, and keeps the rest of its row.
    #[tokio::test]
    async fn future_dated_rows_are_corrected_after_the_migration() {
        let data_dir = TempDir::new().unwrap();
        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        crate::auth::user_data::provision_user_data(data_dir.path().to_str().unwrap(), &user_hash).unwrap();
        let db_pool_manager = test_db_pool_manager(data_dir.path());
        let now = chrono::Utc::now().timestamp();
        let arrived = now - 3 * 3600;
        let claimed = chrono::DateTime::from_timestamp(now + 16 * 86_400, 0).unwrap().to_rfc2822();
        let arrived_text = chrono::DateTime::from_timestamp(arrived, 0).unwrap().to_rfc2822();
        db::pool::with_user_db(&db_pool_manager, &user_hash, {
            let claimed = claimed.clone();
            move |conn| {
                db::folders::upsert_folder(conn, UpsertFolderParams { name: "INBOX", delimiter: None, parent: None, flags_csv: "", is_subscribed: true, total_count: 3, unread_count: 0, uid_validity: 1, highest_modseq: 5 })?;
                for (uid, subject, date, epoch) in [(1, "Yesterday", "", now - 86_400), (2, "Spam", claimed.as_str(), now + 16 * 86_400), (3, "Newest", "", now - 3600)] {
                    db::messages::upsert_message(conn, "INBOX", uid, UpsertMessageParams { message_id: None, in_reply_to: None, references_header: None, subject, from_address: "carol@example.com", from_name: "Carol", to_json: "[]", cc_json: "[]", date, date_epoch: epoch, flags_csv: "\\Seen", size: 512, has_attachments: false, snippet: "kept", reaction: None })?;
                }
                conn.execute_batch(include_str!("../../migrations/V109__date_recheck.sql")).map_err(|e| e.to_string())
            }
        })
        .await
        .unwrap();

        // What the server gives now: the arrival time for the claimed Date.
        let spam = ImapMessageHeader { date: Some(arrived_text.clone()), date_epoch: arrived, ..new_header(2, "Spam", "Carol") };
        let mock = MockImapClient::new().with_headers(vec![spam]).with_folder_status_extended(FolderStatusExtended {
            uid_validity: 1,
            exists: 3,
            uid_next: 4,
            unseen: 0,
            highest_modseq: 5,
        });
        let creds = test_creds();
        let event_bus = Arc::new(EventBus::new());
        let search_engine = Arc::new(crate::search::engine::SearchEngine::new(data_dir.path().to_path_buf()));
        let ctx = SyncCtx { user_hash: &user_hash, creds: &creds, imap_client: &mock, event_bus: &event_bus, search_engine: &search_engine, db_pool_manager: &db_pool_manager };
        run_sync(ctx).await.unwrap();

        let (order, spam, pending) = db::pool::with_user_db(&db_pool_manager, &user_hash, |conn| {
            let order: Vec<u32> = db::messages::get_messages(conn, "INBOX", 0, 10)?.into_iter().map(|m| m.uid).collect();
            let spam = db::messages::get_single_message(conn, "INBOX", 2)?.unwrap();
            let pending: i64 = conn.query_row("SELECT COUNT(*) FROM date_recheck", [], |r| r.get(0)).map_err(|e| e.to_string())?;
            Ok((order, spam, pending))
        })
        .await
        .unwrap();
        assert_eq!(order, vec![3, 2, 1], "listed at its arrival time");
        assert_eq!((spam.date_epoch, spam.date.as_str()), (arrived, arrived_text.as_str()));
        assert_eq!((spam.snippet.as_str(), spam.flags.as_str()), ("kept", "\\Seen"), "the rest of the row stays");
        assert_eq!(pending, 0, "done");
    }

    #[test]
    fn to_uid_set_collapses_consecutive_runs() {
        assert_eq!(to_uid_set(&[1, 2, 3, 5, 7, 8]), "1:3,5,7:8");
        assert_eq!(to_uid_set(&[42]), "42");
        assert_eq!(to_uid_set(&[]), "");
    }

    /// Seed INBOX with only its newest message cached (uid `newest`), like a
    /// first load whose background fetch of older headers failed.
    async fn seed_user_with_newest_message(data_dir: &std::path::Path, newest: u32, highest_modseq: u64) -> String {
        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        crate::auth::user_data::provision_user_data(data_dir.to_str().unwrap(), &user_hash).unwrap();

        let db_pool_manager = test_db_pool_manager(data_dir);
        db::pool::with_user_db(&db_pool_manager, &user_hash, move |conn| {
            db::folders::upsert_folder(conn, UpsertFolderParams { name: "INBOX", delimiter: None, parent: None, flags_csv: "", is_subscribed: true, total_count: 1, unread_count: 0, uid_validity: 1, highest_modseq })?;
            db::messages::upsert_message(conn, "INBOX", newest, UpsertMessageParams { message_id: None, in_reply_to: None, references_header: None, subject: "Newest", from_address: "carol@example.com", from_name: "Carol", to_json: "[]", cc_json: "[]", date: "2024-01-01T00:00:00Z", date_epoch: newest as i64, flags_csv: "", size: 512, has_attachments: false, snippet: "", reaction: None })?;
            Ok(())
        })
        .await
        .unwrap();

        user_hash
    }

    /// A folder stuck with only its newest messages cached (unchanged
    /// MODSEQ, nothing newer on the server) must have its older messages
    /// backfilled, across several batches and despite one message whose
    /// full header fetch always fails.
    #[tokio::test]
    async fn sync_backfills_older_messages_missing_from_cache() {
        let data_dir = TempDir::new().unwrap();
        let user_hash = seed_user_with_newest_message(data_dir.path(), 1200, 5).await;
        let db_pool_manager = test_db_pool_manager(data_dir.path());
        let creds = test_creds();
        let event_bus = Arc::new(EventBus::new());
        let search_engine = Arc::new(crate::search::engine::SearchEngine::new(data_dir.path().to_path_buf()));

        let headers: Vec<ImapMessageHeader> = (1..=1200)
            .map(|uid| ImapMessageHeader { has_attachments: uid == 437, ..new_header(uid, "Old mail", "Dave") })
            .collect();
        let mock = MockImapClient::new()
            .with_headers(headers)
            .with_unparseable_uids(vec![437])
            .with_folder_status_extended(FolderStatusExtended {
                uid_validity: 1,
                exists: 1200,
                uid_next: 1201,
                unseen: 0,
                highest_modseq: 5,
            });
        let imap_client: Arc<dyn ImapClient> = Arc::new(mock);

        run_sync(SyncCtx { user_hash: &user_hash, creds: &creds, imap_client: imap_client.as_ref(), event_bus: &event_bus, search_engine: &search_engine, db_pool_manager: &db_pool_manager })
            .await
            .expect("sync should succeed");

        let (count, bad) = db::pool::with_user_db(&db_pool_manager, &user_hash, |conn| {
            Ok((db::messages::count_messages(conn, "INBOX")?, db::messages::get_single_message(conn, "INBOX", 437)?))
        })
        .await
        .unwrap();
        assert_eq!(count, 1200, "all older messages should have been backfilled");
        let bad = bad.expect("unparseable message should be stored via the basic fetch");
        assert!(!bad.has_attachments, "basic fetch has no BODYSTRUCTURE, so no attachment flag");
    }

    /// Folders the user never opened (nothing cached) are loaded in the
    /// background like any other gap: newest first, at most
    /// BACKFILL_MAX_PER_CYCLE per cycle, the rest on the next cycles.
    #[tokio::test]
    async fn sync_loads_never_opened_folders_in_batches() {
        let data_dir = TempDir::new().unwrap();
        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        crate::auth::user_data::provision_user_data(data_dir.path().to_str().unwrap(), &user_hash).unwrap();
        let db_pool_manager = test_db_pool_manager(data_dir.path());
        db::pool::with_user_db(&db_pool_manager, &user_hash, |conn| {
            db::folders::upsert_folder(conn, UpsertFolderParams { name: "INBOX", delimiter: None, parent: None, flags_csv: "", is_subscribed: true, total_count: 0, unread_count: 0, uid_validity: 1, highest_modseq: 0 })
        })
        .await
        .unwrap();
        let creds = test_creds();
        let event_bus = Arc::new(EventBus::new());
        let search_engine = Arc::new(crate::search::engine::SearchEngine::new(data_dir.path().to_path_buf()));

        let total = BACKFILL_MAX_PER_CYCLE as u32 + 200;
        let mock = MockImapClient::new().with_headers((1..=total).map(|uid| new_header(uid, "Mail", "Dave")).collect());
        let imap_client: Arc<dyn ImapClient> = Arc::new(mock);
        let cached = || async {
            db::pool::with_user_db(&db_pool_manager, &user_hash, |conn| {
                let uids: Vec<u32> = db::messages::get_all_uids_and_flags(conn, "INBOX")?.into_iter().map(|(uid, _)| uid).collect();
                Ok((uids.len() as u32, uids.iter().copied().min().unwrap_or(0)))
            })
            .await
            .unwrap()
        };

        run_sync(SyncCtx { user_hash: &user_hash, creds: &creds, imap_client: imap_client.as_ref(), event_bus: &event_bus, search_engine: &search_engine, db_pool_manager: &db_pool_manager })
            .await
            .expect("sync should succeed");
        assert_eq!(cached().await, (BACKFILL_MAX_PER_CYCLE as u32, 201), "first cycle: the newest messages, one bounded batch");

        run_sync(SyncCtx { user_hash: &user_hash, creds: &creds, imap_client: imap_client.as_ref(), event_bus: &event_bus, search_engine: &search_engine, db_pool_manager: &db_pool_manager })
            .await
            .expect("sync should succeed");
        assert_eq!(cached().await, (total, 1), "next cycle: the rest");
    }

    /// Full-scan tier (no CONDSTORE support cached): a genuinely new message
    /// on the server (uid 2, absent from cache) must be fetched, stored, and
    /// announced via a real FolderStateChanged event - not silently dropped.
    #[tokio::test]
    async fn sync_full_fetches_and_announces_new_messages() {
        let data_dir = TempDir::new().unwrap();
        let user_hash = seed_user_with_one_message(data_dir.path(), 0).await;
        let db_pool_manager = test_db_pool_manager(data_dir.path());
        let creds = test_creds();
        let event_bus = Arc::new(EventBus::new());
        let search_engine = Arc::new(crate::search::engine::SearchEngine::new(data_dir.path().to_path_buf()));

        let mut rx = event_bus.subscribe(&user_hash).await;

        let mock = MockImapClient::new().with_headers(vec![
            new_header(1, "Existing", "Carol"),
            new_header(2, "Fresh mail", "Dave"),
        ]);
        let imap_client: Arc<dyn ImapClient> = Arc::new(mock);

        run_sync(SyncCtx { user_hash: &user_hash, creds: &creds, imap_client: imap_client.as_ref(), event_bus: &event_bus, search_engine: &search_engine, db_pool_manager: &db_pool_manager })
            .await
            .expect("sync should succeed");

        // The new message must actually be in the cache now, not just flagged stale.
        let msg = db::pool::with_user_db(&db_pool_manager, &user_hash, |conn| {
            db::messages::get_single_message(conn, "INBOX", 2)
        })
        .await
        .unwrap();
        assert!(msg.is_some(), "new message should have been fetched and cached");
        assert_eq!(msg.unwrap().subject, "Fresh mail");

        // A real FolderStateChanged event must have been published, not a count:0 poke.
        let mut saw_real_new_messages = false;
        while let Ok(event) = rx.try_recv() {
            if let MailEvent::FolderStateChanged { count, latest_subject, .. } = event {
                assert!(count > 0, "FolderStateChanged event must carry a real count, not a phantom 0");
                assert_eq!(latest_subject.as_deref(), Some("Fresh mail"));
                saw_real_new_messages = true;
            }
        }
        assert!(saw_real_new_messages, "expected a FolderStateChanged event for the new message");
    }

    /// Sender images of new mail are looked up as it arrives (only recent
    /// mail), so the rows shown later ask no one.
    #[tokio::test]
    async fn new_mail_senders_get_their_images_looked_up() {
        use crate::avatars::tests::{service_with, FakeNet, LOGO};
        let data_dir = TempDir::new().unwrap();
        let user_hash = seed_user_with_one_message(data_dir.path(), 0).await;
        let db_pool_manager = test_db_pool_manager(data_dir.path());
        let net = Arc::new(
            FakeNet::default()
                .txt("_dmarc.shop.example", &["v=DMARC1; p=reject"])
                .txt("default._bimi.shop.example", &["v=BIMI1; l=https://cdn.shop.example/logo.svg"])
                .http("https://cdn.shop.example/logo.svg", LOGO.as_bytes(), "image/svg+xml"),
        );
        crate::avatars::install_for_this_thread(service_with(data_dir.path().to_str().unwrap(), net.clone(), Default::default()));

        let mut fresh = new_header(2, "Fresh", "Dave");
        fresh.from[0].address = "dave@shop.example".into();
        fresh.date_epoch = now_epoch();
        let mut old = new_header(3, "Old", "Eve");
        old.from[0].address = "eve@old.example".into();
        let mock = MockImapClient::new().with_headers(vec![new_header(1, "Existing", "Carol"), fresh, old]);
        let search_engine = Arc::new(crate::search::engine::SearchEngine::new(data_dir.path().to_path_buf()));
        run_sync(SyncCtx { user_hash: &user_hash, creds: &test_creds(), imap_client: &mock, event_bus: &EventBus::new(), search_engine: &search_engine, db_pool_manager: &db_pool_manager })
            .await
            .expect("sync should succeed");

        for _ in 0..100 {
            if net.asked().iter().any(|a| a.ends_with("logo.svg")) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let asked = net.asked();
        assert!(asked.contains(&"https://cdn.shop.example/logo.svg".to_string()), "{asked:?}");
        assert!(!asked.iter().any(|a| a.contains("old.example")), "old mail is not looked up: {asked:?}");
    }

    /// Mail an import put here (marked quiet, `crate::fetch::import`) is
    /// stored and indexed, but announced without a count (no notification,
    /// no push), and such events come at most every 30 s per folder.
    #[tokio::test]
    async fn imported_mail_is_announced_without_a_count() {
        let data_dir = TempDir::new().unwrap();
        let user_hash = seed_user_with_one_message(data_dir.path(), 0).await;
        let db_pool_manager = test_db_pool_manager(data_dir.path());
        let creds = test_creds();
        let event_bus = Arc::new(EventBus::new());
        let search_engine = Arc::new(crate::search::engine::SearchEngine::new(data_dir.path().to_path_buf()));
        db::pool::with_user_db(&db_pool_manager, &user_hash, |conn| {
            db::fetch_import::quiet_by_uid(conn, "INBOX", 2, 1)?;
            db::fetch_import::quiet_by_id(conn, "INBOX", "<imported@x.example>", 1)
        })
        .await
        .unwrap();
        let mut rx = event_bus.subscribe(&user_hash).await;
        let mut by_id = new_header(3, "Imported too", "Erin");
        by_id.message_id = Some("<imported@x.example>".into());
        let mock = MockImapClient::new().with_headers(vec![new_header(1, "Existing", "Carol"), new_header(2, "Imported", "Dave"), by_id.clone()]);
        let imap_client: Arc<dyn ImapClient> = Arc::new(mock);
        run_sync(SyncCtx { user_hash: &user_hash, creds: &creds, imap_client: imap_client.as_ref(), event_bus: &event_bus, search_engine: &search_engine, db_pool_manager: &db_pool_manager })
            .await
            .expect("sync should succeed");
        let cached = db::pool::with_user_db(&db_pool_manager, &user_hash, |conn| db::messages::get_single_message(conn, "INBOX", 3)).await.unwrap();
        assert!(cached.is_some(), "stored like any message");
        let mut events = Vec::new();
        while let Ok(event) = rx.try_recv() {
            if let MailEvent::FolderStateChanged { count, latest_uid, .. } = event {
                events.push((count, latest_uid));
            }
        }
        assert_eq!(events, vec![(0, None)], "one countless event, no new mail");

        // More imported mail right after: no event (throttled); real new mail: announced.
        let n = NewMessages { count: 2, loud: 0, ..Default::default() };
        assert!(n.event(&user_hash, "INBOX", false).is_none());
        let n = NewMessages { count: 2, loud: 1, latest_uid: Some(9), ..Default::default() };
        assert!(matches!(n.event(&user_hash, "INBOX", false), Some(MailEvent::FolderStateChanged { count: 1, latest_uid: Some(9), .. })));
    }

    /// CONDSTORE tier: uid_next advancing past the cached max must trigger a
    /// real header fetch, not the old count:0 "poke" that produced phantom
    /// notifications for already-moved/deleted messages.
    #[tokio::test]
    async fn sync_condstore_fetches_and_announces_new_messages() {
        let data_dir = TempDir::new().unwrap();
        let user_hash = seed_user_with_one_message(data_dir.path(), 5).await;
        let db_pool_manager = test_db_pool_manager(data_dir.path());
        let creds = test_creds();
        let event_bus = Arc::new(EventBus::new());
        let search_engine = Arc::new(crate::search::engine::SearchEngine::new(data_dir.path().to_path_buf()));

        let mut rx = event_bus.subscribe(&user_hash).await;

        let mock = MockImapClient::new()
            .with_headers(vec![new_header(1, "Existing", "Carol"), new_header(2, "Fresh mail", "Dave")])
            .with_folder_status_extended(FolderStatusExtended {
                uid_validity: 1,
                exists: 2,
                uid_next: 3,
                unseen: 1,
                highest_modseq: 6,
            });
        let imap_client: Arc<dyn ImapClient> = Arc::new(mock);

        run_sync(SyncCtx { user_hash: &user_hash, creds: &creds, imap_client: imap_client.as_ref(), event_bus: &event_bus, search_engine: &search_engine, db_pool_manager: &db_pool_manager })
            .await
            .expect("sync should succeed");

        let msg = db::pool::with_user_db(&db_pool_manager, &user_hash, |conn| {
            db::messages::get_single_message(conn, "INBOX", 2)
        })
        .await
        .unwrap();
        assert!(msg.is_some(), "new message should have been fetched and cached on the CONDSTORE path");

        let mut saw_real_new_messages = false;
        while let Ok(event) = rx.try_recv() {
            if let MailEvent::FolderStateChanged { count, .. } = event {
                assert!(count > 0, "CONDSTORE path must not publish a phantom count:0 FolderStateChanged event");
                saw_real_new_messages = true;
            }
        }
        assert!(saw_real_new_messages, "expected a FolderStateChanged event for the new message");
    }

    /// A full scan of a folder with nothing cached must not mark that empty
    /// cache fresh (the next open would show an empty folder and the folder
    /// list would recount unread from it), nor store the modseq (the next sync
    /// would take the CONDSTORE path and fetch the whole folder at once).
    #[tokio::test]
    async fn sync_full_leaves_an_empty_cache_unmarked() {
        let data_dir = TempDir::new().unwrap();
        let user_hash = seed_user_with_one_message(data_dir.path(), 5).await;
        let db_pool_manager = test_db_pool_manager(data_dir.path());
        db::pool::with_user_db(&db_pool_manager, &user_hash, |conn| {
            db::folders::upsert_folder(conn, UpsertFolderParams { name: "Archive", delimiter: None, parent: None, flags_csv: "", is_subscribed: true, total_count: 0, unread_count: 2, uid_validity: 1, highest_modseq: 0 })
        })
        .await
        .unwrap();
        let creds = test_creds();
        let event_bus = Arc::new(EventBus::new());
        let search_engine = Arc::new(crate::search::engine::SearchEngine::new(data_dir.path().to_path_buf()));
        let imap_client = MockImapClient::new();
        let status = FolderStatusExtended { uid_validity: 1, exists: 3, uid_next: 4, unseen: 2, highest_modseq: 9 };

        let changed = sync_full(SyncCtx { user_hash: &user_hash, creds: &creds, imap_client: &imap_client, event_bus: &event_bus, search_engine: &search_engine, db_pool_manager: &db_pool_manager }, "Archive", &status)
            .await
            .expect("sync should succeed");
        assert!(!changed);

        let (fresh, invalidated, folder) = db::pool::with_user_db(&db_pool_manager, &user_hash, |conn| {
            Ok((
                db::folders::is_folder_fresh(conn, "Archive", 30)?,
                db::folders::is_folder_messages_invalidated(conn, "Archive")?,
                db::folders::get_folder(conn, "Archive")?.unwrap(),
            ))
        })
        .await
        .unwrap();
        assert!(!fresh, "an empty cache must not be marked fresh");
        assert!(invalidated, "the folder list must keep the server's unread count");
        assert_eq!(folder.highest_modseq, 0, "storing the modseq would lead to a one-shot download");
        assert_eq!(folder.total_count, 3, "the server's count is still recorded");
    }

    // ── Attachments ──────────────────────────────────────────────────

    use crate::imap::types::{ImapAttachment, ImapMessageBody};
    use crate::search::tika::tests::{FakeTika, dead_url, fake_tika};

    fn body_with_pdf(uid: u32, word: &str) -> ImapMessageBody {
        ImapMessageBody {
            uid,
            text_plain: Some("Please see the attached quote.".into()),
            text_html: None,
            attachments: vec![
                ImapAttachment { filename: Some(format!("offert-{uid}.pdf")), content_type: "application/pdf".into(), size: 10, data: format!("quote {word}").into_bytes(), content_id: None },
                ImapAttachment { filename: Some("photo.jpg".into()), content_type: "image/jpeg".into(), size: 4, data: b"jpeg".to_vec(), content_id: None },
            ],
            raw_headers: String::new(),
            pgp_status: None,
        }
    }

    /// A user with `n` INBOX messages that have attachments, deep indexing
    /// on, and bodies cached when `cached`.
    async fn seed_attachments(data_dir: &std::path::Path, n: u32, cached: bool) -> (String, Arc<db::pool::DbPoolManager>) {
        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        crate::auth::user_data::provision_user_data(data_dir.to_str().unwrap(), &user_hash).unwrap();
        let db = test_db_pool_manager(data_dir);
        db::pool::with_user_db(&db, &user_hash, move |conn| {
            db::display_preferences::update_preferences(conn, &db::display_preferences::UpdateDisplayPreferences { deep_index: Some(true), ..Default::default() })?;
            db::folders::upsert_folder(conn, UpsertFolderParams { name: "INBOX", delimiter: None, parent: None, flags_csv: "", is_subscribed: true, total_count: n, unread_count: 0, uid_validity: 1, highest_modseq: 0 })?;
            for uid in 1..=n {
                db::messages::upsert_message(conn, "INBOX", uid, UpsertMessageParams { message_id: None, in_reply_to: None, references_header: None, subject: "Quote", from_address: "carol@example.com", from_name: "Carol", to_json: "[]", cc_json: "[]", date: "2024-01-01T00:00:00Z", date_epoch: i64::from(uid), flags_csv: "", size: 512, has_attachments: true, snippet: "", reaction: None })?;
                if cached {
                    db::messages::cache_message_body(conn, "INBOX", uid, CacheMessageBodyParams { html: None, text: Some("Please see the attached quote."), attachments_json: Some(r#"[{"id":"0","filename":"offert.pdf","content_type":"application/pdf","size":10,"content_id":null,"inline":false}]"#), raw_headers: None, email_theme: None, inline_key: Some(""), inline_parts: &[], opened_at: None })?;
                    db::messages::mark_indexed(conn, &[("INBOX".to_string(), uid)])?;
                }
            }
            Ok(())
        })
        .await
        .unwrap();
        (user_hash, db)
    }

    fn search(engine: &SearchEngine, user: &str, q: &str) -> Vec<crate::search::engine::SearchResult> {
        engine.open_user_index(user).unwrap().search(&crate::search::engine::SearchQuery { text: q.into(), limit: 50, ..Default::default() }).unwrap().0
    }

    async fn progress(db: &db::pool::DbPoolManager, user: &str) -> db::attachment_index::Progress {
        db::pool::with_user_db(db, user, db::attachment_index::progress).await.unwrap()
    }

    #[tokio::test]
    async fn deep_index_adds_attachment_text() {
        let data_dir = TempDir::new().unwrap();
        let (user, db) = seed_attachments(data_dir.path(), 1, false).await;
        let mock = MockImapClient::new().with_bodies(vec![body_with_pdf(1, "xylophone")]);
        let engine = SearchEngine::new(data_dir.path().to_path_buf());
        let (url, hits) = fake_tika(FakeTika::Echo).await;
        let tika = crate::search::extract::tests::tika_only(crate::search::tika::tests::tika(&url));

        index_message_bodies(&user, &test_creds(), &mock, &engine, &db, Some(&tika)).await.unwrap();

        let results = search(&engine, &user, "xylophone");
        assert_eq!(results.len(), 1);
        let hit = results[0].attachment.as_ref().expect("reported as an attachment match");
        assert_eq!(hit.name, "offert-1.pdf");
        assert!(hit.snippet.contains("xylophone"));
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1, "the photo is not sent");
        assert_eq!(search(&engine, &user, "photo").len(), 1, "names are searchable");
        assert_eq!(progress(&db, &user).await, db::attachment_index::Progress { messages: 1, done: 1, attachments: 1, ..Default::default() });
    }

    #[tokio::test]
    async fn switching_ocr_on_reads_again_only_what_gave_no_text() {
        let data_dir = TempDir::new().unwrap();
        let (user, db) = seed_attachments(data_dir.path(), 1, false).await;
        let mut body = body_with_pdf(1, "xylophone");
        let scan = format!("Kvitto räksmörgås 123 {}", " ".repeat(40)).into_bytes();
        body.attachments[1] = ImapAttachment { filename: Some("scan.jpg".into()), content_type: "image/jpeg".into(), size: scan.len(), data: scan, content_id: None };
        let mock = MockImapClient::new().with_bodies(vec![body]);
        let engine = SearchEngine::new(data_dir.path().to_path_buf());

        // Read without OCR: the PDF gives text, the scan is not sent.
        let (url, hits) = fake_tika(FakeTika::Echo).await;
        let plain = crate::search::extract::tests::tika_only(crate::search::tika::tests::tika(&url));
        index_message_bodies(&user, &test_creds(), &mock, &engine, &db, Some(&plain)).await.unwrap();
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(search(&engine, &user, "räksmörgås").is_empty());
        // Later cycles with the same setup send nothing more.
        index_message_bodies(&user, &test_creds(), &mock, &engine, &db, Some(&plain)).await.unwrap();
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);

        // OCR on: the message is queued again and only the scan goes to Tika.
        let (url, ocr_hits) = fake_tika(FakeTika::Echo).await;
        let ocr = crate::search::extract::tests::tika_only(crate::search::tika::tests::tika(&url).with_ocr(true, 10, 0));
        index_message_bodies(&user, &test_creds(), &mock, &engine, &db, Some(&ocr)).await.unwrap();
        assert_eq!(ocr_hits.load(std::sync::atomic::Ordering::SeqCst), 1, "the PDF that gave text is not sent again");
        let results = search(&engine, &user, "räksmörgås");
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].attachment.as_ref().unwrap().name, "scan.jpg");
        assert_eq!(search(&engine, &user, "xylophone").len(), 1, "the PDF's text is kept");
        assert_eq!(progress(&db, &user).await, db::attachment_index::Progress { messages: 1, done: 1, attachments: 2, ..Default::default() });
        let recheck = db::pool::with_user_db(&db, &user, db::attachment_index::recheck_progress).await.unwrap();
        assert!(recheck.is_none(), "the re-check is through");

        // Idempotent: another cycle reads nothing again.
        index_message_bodies(&user, &test_creds(), &mock, &engine, &db, Some(&ocr)).await.unwrap();
        assert_eq!(ocr_hits.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn tika_down_does_not_block_body_indexing() {
        let data_dir = TempDir::new().unwrap();
        let (user, db) = seed_attachments(data_dir.path(), 2, false).await;
        let mock = MockImapClient::new().with_bodies(vec![body_with_pdf(1, "xylophone"), body_with_pdf(2, "marimba")]);
        let engine = SearchEngine::new(data_dir.path().to_path_buf());
        let tika = crate::search::extract::tests::tika_only(crate::search::tika::tests::tika(&dead_url().await));

        index_message_bodies(&user, &test_creds(), &mock, &engine, &db, Some(&tika)).await.unwrap();

        assert_eq!(search(&engine, &user, "attached").len(), 2, "bodies are indexed");
        assert_eq!(search(&engine, &user, "offert").len(), 2, "and attachment names");
        assert!(search(&engine, &user, "xylophone").is_empty());
        assert!(tika.paused());
        // Nothing recorded: the backfill picks them up once Tika is back.
        let p = progress(&db, &user).await;
        assert_eq!((p.messages, p.done, p.retrying), (2, 0, 0));
        let pending = db::pool::with_user_db(&db, &user, |c| db::attachment_index::pending(c, 10, 0)).await.unwrap();
        assert_eq!(pending.len(), 2);
    }

    #[tokio::test]
    async fn backfill_fills_in_cached_messages_and_resumes() {
        let data_dir = TempDir::new().unwrap();
        let (user, db) = seed_attachments(data_dir.path(), 3, true).await;
        let mock = MockImapClient::new().with_bodies((1..=3).map(|u| body_with_pdf(u, &format!("word{u}"))).collect());
        let engine = SearchEngine::new(data_dir.path().to_path_buf());
        let (url, hits) = fake_tika(FakeTika::Echo).await;
        let tika = crate::search::extract::tests::tika_only(crate::search::tika::tests::tika(&url));
        // One done before a restart.
        db::pool::with_user_db(&db, &user, |c| db::attachment_index::mark_done(c, "INBOX", 3, 0)).await.unwrap();
        assert_eq!(progress(&db, &user).await.done, 1);

        // A cycle with nothing left for the body indexer runs the backfill.
        index_message_bodies(&user, &test_creds(), &mock, &engine, &db, Some(&tika)).await.unwrap();

        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 2, "only the two not done");
        let results = search(&engine, &user, "word2");
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].attachment.as_ref().unwrap().name, "offert-2.pdf");
        assert_eq!(search(&engine, &user, "attached").len(), 2, "the body is indexed from the cache");
        assert_eq!(progress(&db, &user).await, db::attachment_index::Progress { messages: 3, done: 3, attachments: 2, ..Default::default() });

        // Nothing left: the next cycle sends nothing.
        index_message_bodies(&user, &test_creds(), &mock, &engine, &db, Some(&tika)).await.unwrap();
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    async fn cached_and_indexed(db: &db::pool::DbPoolManager, user: &str, uid: u32) -> (bool, bool, String) {
        db::pool::with_user_db(db, user, move |c| {
            c.query_row("SELECT body_cached, indexed, snippet FROM messages WHERE uid = ?1", [uid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .map_err(|e| e.to_string())
        })
        .await
        .unwrap()
    }

    /// The deep indexer indexes every body, but caches only those the body
    /// cache policy keeps (recent mail); of old mail the preview stays.
    #[tokio::test]
    async fn deep_index_caches_only_recent_bodies() {
        let data_dir = TempDir::new().unwrap();
        let (user, db) = seed_attachments(data_dir.path(), 2, false).await;
        let recent = crate::body_cache::now() - 86400;
        db::pool::with_user_db(&db, &user, move |c| c.execute("UPDATE messages SET date_epoch = ?1 WHERE uid = 2", [recent]).map(|_| ()).map_err(|e| e.to_string()))
            .await
            .unwrap();
        let mock = MockImapClient::new().with_bodies(vec![body_with_pdf(1, "old"), body_with_pdf(2, "new")]);
        let engine = SearchEngine::new(data_dir.path().to_path_buf());

        index_message_bodies(&user, &test_creds(), &mock, &engine, &db, None).await.unwrap();

        assert_eq!(cached_and_indexed(&db, &user, 1).await, (false, true, "Please see the attached quote.".to_string()));
        assert_eq!(cached_and_indexed(&db, &user, 2).await, (true, true, "Please see the attached quote.".to_string()));
        assert_eq!(search(&engine, &user, "attached").len(), 2, "both bodies are in the index");
        // Nothing left for the cursor.
        let left = db::pool::with_user_db(&db, &user, |c| db::messages::get_unindexed_messages(c, 10, 0)).await.unwrap();
        assert!(left.is_empty());
    }

    /// The attachment backfill of a message whose body is no longer cached
    /// fetches the body too, so the new index document keeps the body text.
    #[tokio::test]
    async fn backfill_of_uncached_body_keeps_the_body_text() {
        let data_dir = TempDir::new().unwrap();
        let (user, db) = seed_attachments(data_dir.path(), 1, false).await;
        db::pool::with_user_db(&db, &user, |c| db::messages::mark_indexed(c, &[("INBOX".to_string(), 1)])).await.unwrap();
        let mock = MockImapClient::new().with_bodies(vec![body_with_pdf(1, "vibraphone")]);
        let engine = SearchEngine::new(data_dir.path().to_path_buf());
        let (url, _hits) = fake_tika(FakeTika::Echo).await;
        let tika = crate::search::extract::tests::tika_only(crate::search::tika::tests::tika(&url));

        index_message_bodies(&user, &test_creds(), &mock, &engine, &db, Some(&tika)).await.unwrap();

        assert_eq!(search(&engine, &user, "vibraphone").len(), 1);
        assert_eq!(search(&engine, &user, "attached").len(), 1, "the body text is indexed with it");
        assert!(!cached_and_indexed(&db, &user, 1).await.0, "and not cached for that");
    }

    /// A rebuild no longer needs the cached bodies: pass 1 indexes what the
    /// cache has, the deep indexer fetches the other bodies over IMAP.
    #[tokio::test]
    async fn rebuild_fetches_bodies_that_are_not_cached() {
        let data_dir = TempDir::new().unwrap();
        let (user, db) = seed_attachments(data_dir.path(), 3, false).await;
        let mock = MockImapClient::new().with_bodies((1..=3).map(|u| body_with_pdf(u, &format!("word{u}"))).collect());
        let engine = SearchEngine::new(data_dir.path().to_path_buf());
        // Indexed long ago; the old bodies are not cached (dropped by the policy).
        index_message_bodies(&user, &test_creds(), &mock, &engine, &db, None).await.unwrap();
        assert_eq!(search(&engine, &user, "attached").len(), 3);
        assert!(!cached_and_indexed(&db, &user, 1).await.0);

        let n = crate::search::rebuild::rebuild(&engine, &db, &user, true).await.unwrap();
        assert_eq!(n, 3);
        assert!(search(&engine, &user, "attached").is_empty(), "only the headers so far");
        assert_eq!(search(&engine, &user, "quote").len(), 3, "subjects are back at once");
        assert!(!cached_and_indexed(&db, &user, 2).await.1, "left to the deep indexer");

        index_message_bodies(&user, &test_creds(), &mock, &engine, &db, None).await.unwrap();
        assert_eq!(search(&engine, &user, "attached").len(), 3, "bodies fetched over IMAP");
        assert!((1..=3).all(|u| mock.fetch_body_calls().iter().filter(|c| c.1 == u).count() == 2));
    }

    /// A rebuild cut short by a restart resumes after the last batch indexed,
    /// without clearing the index again.
    #[tokio::test]
    async fn rebuild_resumes_after_a_restart() {
        let data_dir = TempDir::new().unwrap();
        let (user, db) = seed_attachments(data_dir.path(), 3, true).await;
        let engine = SearchEngine::new(data_dir.path().to_path_buf());
        // Pass 1 had done the first message (and cleared the index) when the server stopped.
        db::pool::with_user_db(&db, &user, |c| {
            c.execute_batch("INSERT INTO search_rebuild (id, cleared, after_rowid, started_at) VALUES (1, 1, 1, 0);").map_err(|e| e.to_string())
        })
        .await
        .unwrap();
        let ix = engine.open_user_index(&user).unwrap();
        ix.index_message(&IndexableMessage { uid: 1, folder: "INBOX".into(), subject: "Quote".into(), from_address: String::new(), from_name: String::new(), to_addresses: "[]".into(), body_text: "kept from before".into(), date_epoch: 1, has_attachments: false, attachments: None }).unwrap();

        let n = crate::search::rebuild::rebuild(&engine, &db, &user, false).await.unwrap();
        assert_eq!(n, 2, "only the rest");
        assert_eq!(search(&engine, &user, "kept").len(), 1, "not cleared again");
        assert_eq!(search(&engine, &user, "attached").len(), 2);
        let left = db::pool::with_user_db(&db, &user, |c| Ok(crate::search::rebuild::pending(c))).await.unwrap();
        assert!(!left);
    }

    #[tokio::test]
    async fn backfill_failures_back_off() {
        let data_dir = TempDir::new().unwrap();
        let (user, db) = seed_attachments(data_dir.path(), 1, true).await;
        let mock = MockImapClient::new().with_bodies(vec![body_with_pdf(1, "x")]);
        let engine = SearchEngine::new(data_dir.path().to_path_buf());
        let (url, hits) = fake_tika(FakeTika::Status(500)).await;
        let tika = crate::search::extract::tests::tika_only(crate::search::tika::tests::tika(&url));

        index_message_bodies(&user, &test_creds(), &mock, &engine, &db, Some(&tika)).await.unwrap();
        assert_eq!(progress(&db, &user).await.retrying, 1);
        assert_eq!(search(&engine, &user, "offert").len(), 1, "names are indexed meanwhile");
        // Not again before the backoff is over.
        index_message_bodies(&user, &test_creds(), &mock, &engine, &db, Some(&tika)).await.unwrap();
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);

        // Without Tika there is no backfill at all.
        db::pool::with_user_db(&db, &user, db::attachment_index::reset_all).await.unwrap();
        index_message_bodies(&user, &test_creds(), &mock, &engine, &db, None).await.unwrap();
        assert_eq!(progress(&db, &user).await.done, 0);
    }
}
