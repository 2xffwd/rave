//! Notes: each user's notebook (`NOTES_ENABLED`, on by default; the API is
//! `crate::routes::notebook`, the agents' tools `crate::mcp::tools::notebook`).
//! Inspired by Trilium: a tree of notes at any depth, where every note may
//! have children and may sit in several places (clones), with Markdown
//! bodies, links and backlinks, tags, revisions, a trash and a journal of
//! day notes.
//!
//! - [`db`]: the rows (migration V152), one transaction per change: notes,
//!   their places in the tree (`note_tree`, a clone is a second row), links,
//!   tags, attributes, revisions, attachments, day notes.
//! - [`links`]: the links to other notes a body holds (`[..](note:<id>)`,
//!   `[[<id>]]`, `[[Title]]`), kept in `note_links` for the backlinks.
//! - [`sanitize`]: what HTML a body may hold (a small subset for colours,
//!   marks, sub/superscript and tables with merged cells); everything else
//!   is written as text.
//! - [`html_md`]: HTML (Trilium's bodies) to Markdown with that subset.
//! - [`trilium`]: the import of a Trilium export zip, in the background.
//! - [`export`]: a subtree as a zip of Markdown files.
//! - [`capture`]: notes from outside: a mail as a note, the Inbox.
//! - [`index`]: the notebook's search index (Tantivy, next to mail's).
//!
//! Attachments are blobs of the Files store (`crate::files::store`) and rows
//! in `file_blobs`, so the Files quota counts them and the Files orphan
//! sweep knows them; Notes does not need Files to be on.

pub mod capture;
pub mod db;
pub mod export;
pub mod html_md;
pub mod index;
pub mod links;
pub mod sanitize;
pub mod trilium;

#[cfg(test)]
mod db_tests;

use std::sync::Arc;
use std::time::Duration;

use crate::config::AppConfig;

pub fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// A new note or attachment id: 12 random letters and digits.
pub fn new_id() -> String {
    use rand::Rng;
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut rng = rand::rng();
    (0..12).map(|_| CHARS[rng.random_range(0..CHARS.len())] as char).collect()
}

/// Whether `id` can be a note's or an attachment's id (what links and
/// routes are given is checked before it reaches a query).
pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Longest title, in characters.
pub const MAX_TITLE: usize = 500;
/// Largest body, in bytes (a note is text; pictures are attachments).
pub const MAX_BODY: usize = 2 * 1024 * 1024;

/// Import archives and export zips older than this are removed by the
/// hourly sweep (an import's archive only when it is not running).
const LEFTOVER_AGE: Duration = Duration::from_secs(24 * 3600);

/// At start, remove the import archives and export zips a crash or a
/// restart left behind; then every hour, for every user with a database:
/// prune old revisions and delete what has been in the notebook's trash for
/// 30 days (and the blobs only those notes used), and leftovers older than
/// a day. Only with Notes on.
pub fn spawn_sweep(config: Arc<AppConfig>, pools: Arc<crate::db::pool::DbPoolManager>, engine: Arc<crate::search::engine::SearchEngine>) {
    if !config.notebook_on() {
        return;
    }
    tokio::spawn(async move {
        let dir = config.data_dir.clone();
        let swept = tokio::task::spawn_blocking(move || {
            crate::db::pool::users_with_db(&dir).iter().map(|u| trilium::sweep_leftovers(&dir, u, crate::files::store::TMP_STARTUP_AGE)).sum::<usize>()
        })
        .await
        .unwrap_or(0);
        if swept > 0 {
            tracing::info!(files = swept, "Notes: removed import and export files left from before the restart");
        }
        tokio::time::sleep(Duration::from_secs(420)).await;
        let mut interval = tokio::time::interval(Duration::from_secs(3600));
        loop {
            interval.tick().await;
            for user in crate::db::pool::users_with_db(&config.data_dir) {
                if pools.gate().is_deleted(&user) {
                    continue;
                }
                let (dir, u) = (config.data_dir.clone(), user.clone());
                let _ = tokio::task::spawn_blocking(move || trilium::sweep_leftovers(&dir, &u, LEFTOVER_AGE)).await;
                let store = crate::files::store::Store::of(&config, &user);
                let lock = crate::files::store::lock(&user);
                let _held = lock.lock().await;
                let result = crate::db::pool::with_user_db(&pools, &user, move |c| {
                    if !db::has_notebook(c) {
                        return Ok(db::Maintained::default());
                    }
                    db::maintain(c, now()).map_err(|e| format!("{e:?}"))
                })
                .await;
                match result {
                    Ok(m) => {
                        if let Some(store) = &store {
                            crate::files::store::remove_blobs(store, &m.blobs);
                        }
                        if m.revisions > 0 || m.purged > 0 || m.colours > 0 {
                            tracing::info!(revisions = m.revisions, purged = m.purged, blobs = m.blobs.len(), colours = m.colours, "Notes: maintenance");
                            index::changed(&engine, &pools, &user);
                        }
                    }
                    Err(e) => tracing::warn!(error = %e, "Notes: maintenance failed"),
                }
            }
        }
    });
}
