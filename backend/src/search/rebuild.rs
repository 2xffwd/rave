//! Rebuild a user's search index (Settings → Account → Status → Rebuild
//! search index, or by itself when the index schema changed).
//!
//! Message bodies are no longer all in the cache (`crate::body_cache`), so a
//! rebuild works in two passes:
//! 1. **From the cache, here:** every message's headers, attachment names,
//!    and the body where it is still cached, in batches of `BATCH`. Messages
//!    without a cached body are marked `indexed = 0`.
//! 2. **Over IMAP, by the deep indexer** (`realtime::sync`, newest first, a
//!    batch per sync cycle): it fetches those bodies again, with their
//!    attachment text when Tika is set up. The attachment backfill does the
//!    attachments of the messages from pass 1. With deep indexing off, pass
//!    2 does not run: the index then has the bodies still cached, as before.
//!
//! Both passes resume after a restart: pass 1 keeps its place in the
//! `search_rebuild` table (V070), pass 2 is the `indexed` column. While pass
//! 1 runs the deep indexer, the attachment backfill and the body cache's
//! pruning wait.

use std::sync::LazyLock;

use dashmap::DashMap;
use rusqlite::{params, OptionalExtension};

use crate::db;
use crate::search::engine::{AttachmentFields, IndexableMessage, SearchEngine};

/// Messages indexed per commit.
const BATCH: u32 = 500;

/// Rebuilds in progress: user → messages indexed so far.
static RUNNING: LazyLock<DashMap<String, u64>> = LazyLock::new(DashMap::new);

/// Messages indexed so far when a rebuild is running for the user.
pub fn progress(user_hash: &str) -> Option<u64> {
    RUNNING.get(user_hash).map(|n| *n)
}

/// Removes the user from `RUNNING` however the rebuild ends.
struct Running(String);

impl Drop for Running {
    fn drop(&mut self) {
        RUNNING.remove(&self.0);
    }
}

/// Start a rebuild in the background: from the start (`fresh`), or where the
/// one cut short by a restart got to. False when one is already running.
pub fn start(search_engine: std::sync::Arc<SearchEngine>, db_pool_manager: std::sync::Arc<db::pool::DbPoolManager>, user_hash: String, fresh: bool) -> bool {
    use dashmap::mapref::entry::Entry;
    match RUNNING.entry(user_hash.clone()) {
        Entry::Occupied(_) => return false,
        Entry::Vacant(e) => {
            e.insert(0);
        }
    }
    tokio::spawn(async move {
        let guard = Running(user_hash.clone());
        match rebuild(&search_engine, &db_pool_manager, &guard.0, fresh).await {
            Ok(n) => tracing::info!(messages = n, "Search index rebuilt from the cache; bodies not cached follow from the server"),
            Err(e) => tracing::warn!(error = %e, "Search index rebuild failed"),
        }
    });
    true
}

/// Where pass 1 stands: (index cleared, last rowid done).
fn marker(conn: &rusqlite::Connection) -> Result<Option<(bool, i64)>, String> {
    conn.query_row("SELECT cleared, after_rowid FROM search_rebuild WHERE id = 1", [], |r| Ok((r.get::<_, i64>(0)? != 0, r.get(1)?)))
        .optional()
        .map_err(|e| format!("Failed to read the rebuild state: {e}"))
}

/// A rebuild was cut short (by a restart) and is still to finish.
pub fn pending(conn: &rusqlite::Connection) -> bool {
    marker(conn).ok().flatten().is_some()
}

/// Begin a rebuild: remember it, and leave every body not cached to the deep
/// indexer. One transaction, so a crash leaves either nothing or all of it.
fn begin(conn: &rusqlite::Connection) -> Result<(), String> {
    let tx = crate::db::write_tx(conn).map_err(|e| format!("Failed to begin: {e}"))?;
    tx.execute("DELETE FROM search_rebuild", []).map_err(|e| e.to_string())?;
    tx.execute(
        "INSERT INTO search_rebuild (id, cleared, after_rowid, started_at) VALUES (1, 0, 0, ?1)",
        [crate::body_cache::now()],
    )
    .map_err(|e| format!("Failed to record the rebuild: {e}"))?;
    // The extracted attachment text goes with the old index: read it again.
    db::attachment_index::reset_all(&tx)?;
    // Only rows without a body (small): a cached body is indexed in pass 1.
    tx.execute("UPDATE messages SET indexed = 0, index_failures = 0 WHERE body_cached = 0 AND (indexed != 0 OR index_failures != 0)", [])
        .map_err(|e| format!("Failed to reset the indexing cursor: {e}"))?;
    tx.commit().map_err(|e| format!("Failed to commit: {e}"))
}

/// Pass 1 (see the module docs). Returns how many messages were indexed.
pub async fn rebuild(search_engine: &SearchEngine, db_pool_manager: &db::pool::DbPoolManager, user_hash: &str, fresh: bool) -> Result<u64, String> {
    let index = search_engine.open_user_index(user_hash)?;
    let state = db::pool::with_user_db(db_pool_manager, user_hash, move |conn| {
        if fresh || marker(conn)?.is_none() {
            begin(conn)?;
        }
        marker(conn)?.ok_or_else(|| "The rebuild state is missing".to_string())
    })
    .await?;
    // A schema change asked for this rebuild with a file next to the index;
    // the database has taken that over (and resumes from where it got to).
    search_engine.rebuild_finished(user_hash);
    let (cleared, mut after) = state;
    if !cleared {
        let index = index.clone();
        tokio::task::spawn_blocking(move || index.clear())
            .await
            .map_err(|e| format!("Index task failed: {e}"))??;
        db::pool::with_user_db(db_pool_manager, user_hash, |c| {
            c.execute("UPDATE search_rebuild SET cleared = 1", []).map(|_| ()).map_err(|e| e.to_string())
        })
        .await?;
    }
    let mut total = 0u64;
    loop {
        let uh = user_hash.to_string();
        let rows = db::pool::with_user_db(db_pool_manager, user_hash, move |conn| {
            crate::folder_kind::load_flags(&uh, conn);
            db::messages::index_rows_after(conn, after, BATCH)
        })
        .await?;
        let Some(last) = rows.last() else { break };
        let last = last.rowid;
        let with_body: Vec<i64> = rows.iter().filter(|r| r.body_cached).map(|r| r.rowid).collect();
        let batch: Vec<IndexableMessage> = rows
            .into_iter()
            .map(|r| {
                // Names from the cache; text the backfill may have added since
                // the index was cleared is kept.
                let names = AttachmentFields { names: r.attachment_names(), texts: None };
                indexable(r, Some(names))
            })
            .collect();
        total += batch.len() as u64;
        let index = index.clone();
        tokio::task::spawn_blocking(move || index.index_messages_batch(&batch))
            .await
            .map_err(|e| format!("Index task failed: {e}"))??;
        // After the commit: a crash before this does the batch again.
        db::pool::with_user_db(db_pool_manager, user_hash, move |conn| {
            let tx = crate::db::write_tx(conn).map_err(|e| e.to_string())?;
            for rowid in &with_body {
                tx.execute("UPDATE messages SET indexed = 1 WHERE rowid = ?1 AND indexed = 0", [rowid]).map_err(|e| e.to_string())?;
            }
            tx.execute("UPDATE search_rebuild SET after_rowid = ?1", params![last]).map_err(|e| e.to_string())?;
            tx.commit().map_err(|e| e.to_string())
        })
        .await?;
        after = last;
        if let Some(mut n) = RUNNING.get_mut(user_hash) {
            *n = total;
        }
    }
    db::pool::with_user_db(db_pool_manager, user_hash, |c| {
        c.execute("DELETE FROM search_rebuild", []).map(|_| ()).map_err(|e| e.to_string())
    })
    .await?;
    Ok(total)
}

/// A cached message as an index document.
pub fn indexable(r: db::messages::IndexRow, attachments: Option<AttachmentFields>) -> IndexableMessage {
    IndexableMessage {
        body_text: crate::snippet::body_text(r.body_text.as_deref(), r.body_html.as_deref()),
        uid: r.uid,
        folder: r.folder,
        subject: r.subject,
        from_address: r.from_address,
        from_name: r.from_name,
        to_addresses: r.to_addresses,
        date_epoch: r.date_epoch,
        has_attachments: r.has_attachments,
        attachments,
    }
}

/// Start a rebuild when the user's index was just recreated for a new schema
/// (see `SearchEngine::take_rebuild_request`), or resume one a restart cut
/// short.
pub async fn start_if_requested(search_engine: &std::sync::Arc<SearchEngine>, db_pool_manager: &std::sync::Arc<db::pool::DbPoolManager>, user_hash: &str) {
    if progress(user_hash).is_some() {
        return;
    }
    // Opening the index is what finds an old schema.
    let _ = search_engine.open_user_index(user_hash);
    let fresh = search_engine.take_rebuild_request(user_hash);
    let resume = !fresh && db::pool::with_user_db(db_pool_manager, user_hash, |c| Ok(pending(c))).await.unwrap_or(false);
    if (fresh || resume) && !start(search_engine.clone(), db_pool_manager.clone(), user_hash.to_string(), fresh) {
        tracing::debug!("Search index rebuild already running");
    }
}
