//! Files (issue #79): each user's own files and folders ("My files"), with
//! versions, a trash, tags shared with mail and a quota. Off unless
//! `FILES_ENABLED`; the API is `crate::routes::files`.
//!
//! - [`names`]: what a name or an uploaded relative path may be.
//! - [`store`]: the content-addressed blobs under `DATA_DIR/<user>/files`.
//! - [`db`]: the rows (migration V148), one transaction per change.
//! - [`retention`]: which old versions go; [`maintain`] runs it with the
//!   trash's 30 days and the stray-file sweeps.
//! - [`query`]: the search syntax; [`kinds`]: file kinds and mail machinery.
//! - [`blank`]: the empty documents of *New*.
//! - [`image_edit`]: quick edits of pictures (rotate, flip, resize, crop).
//! - [`thumbs`]: small pictures of pictures for the grid view, cached per blob;
//!   [`mail_thumbs`]: where those of mail attachments are kept.
//! - [`text`]: the text inside files for search (`crate::search::files`).

pub mod blank;
pub mod db;
pub mod image_edit;
pub mod kinds;
pub mod mail_thumbs;
pub mod names;
pub mod query;
pub mod retention;
pub mod store;
pub mod text;
pub mod thumbs;

use std::sync::Arc;
use std::time::Duration;

use rusqlite::Connection;

use crate::config::AppConfig;

pub fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

const MB: u64 = 1024 * 1024;

/// The user's quota in bytes: the administrator's for them (`quota_mb`
/// from the server database), else `FILES_QUOTA_MB`. `None`: no limit (0).
pub fn quota_bytes(config: &AppConfig, quota_mb: Option<u64>) -> Option<u64> {
    let mb = quota_mb.unwrap_or(config.files_quota_mb);
    (mb > 0).then(|| mb.saturating_mul(MB))
}

/// The largest single file, bytes.
pub fn max_upload_bytes(config: &AppConfig) -> u64 {
    config.files_max_upload_mb.max(1).saturating_mul(MB)
}

/// What one maintenance run did.
#[derive(Debug, Default, PartialEq)]
pub struct Maintained {
    pub versions: usize,
    pub trashed: usize,
    pub blobs: usize,
    pub orphans: usize,
}

/// Prune old versions, delete what has been in the trash for
/// [`retention::TRASH_DAYS`], and remove blobs no row uses. Call under the
/// user's [`store::lock`].
pub fn maintain(conn: &Connection, store: &store::Store, now: i64) -> db::R<Maintained> {
    let mut stmt = conn.prepare(
        "SELECT f.id, f.current_version_id FROM files f WHERE f.kind = 'file'
         AND (SELECT COUNT(*) FROM file_versions v WHERE v.file_id = f.id) > 1",
    )?;
    let files: Vec<(i64, Option<i64>)> = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
    let mut drop = Vec::new();
    for (id, current) in files {
        drop.extend(retention::prune_plan(&db::versions(conn, id)?, current, now));
    }
    let mut gone = db::delete_versions(conn, &drop)?;
    let old = db::trash_older_than(conn, now - retention::TRASH_DAYS * retention::DAY)?;
    gone.extend(db::purge(conn, &old)?);
    store::remove_blobs(store, &gone);
    let orphans = store::sweep_orphans(store, &db::blob_shas(conn)?, store::ORPHAN_MAX_AGE);
    Ok(Maintained { versions: drop.len(), trashed: old.len(), blobs: gone.len(), orphans })
}

/// Users with a Files directory.
fn users_with_files(data_dir: &str) -> Vec<String> {
    crate::db::pool::users_with_db(data_dir)
        .into_iter()
        .filter(|u| std::path::Path::new(data_dir).join(u).join(store::DIR).is_dir())
        .collect()
}

/// At start, remove uploads a crash left in `tmp/` (not one that began a
/// moment ago); then every hour run
/// [`maintain`] for every user with files. Only with `FILES_ENABLED`.
pub fn spawn_sweep(config: Arc<AppConfig>, pools: Arc<crate::db::pool::DbPoolManager>) {
    if !config.files_enabled {
        return;
    }
    tokio::spawn(async move {
        let data_dir = config.data_dir.clone();
        let users = users_with_files(&data_dir);
        let swept = tokio::task::spawn_blocking(move || {
            users
                .iter()
                .filter_map(|u| store::Store::for_user(&data_dir, u))
                .map(|s| store::sweep_tmp(&s, store::TMP_STARTUP_AGE))
                .sum::<usize>()
        })
        .await
        .unwrap_or(0);
        if swept > 0 {
            tracing::info!(files = swept, "Files: removed unfinished uploads left from before the restart");
        }
        tokio::time::sleep(Duration::from_secs(300)).await;
        let mut interval = tokio::time::interval(Duration::from_secs(3600));
        loop {
            interval.tick().await;
            for user in users_with_files(&config.data_dir) {
                if pools.gate().is_deleted(&user) {
                    continue;
                }
                let Some(store) = store::Store::for_user(&config.data_dir, &user) else { continue };
                let lock = store::lock(&user);
                let _held = lock.lock().await;
                let s = store.clone();
                let swept_tmp = tokio::task::spawn_blocking(move || store::sweep_tmp(&s, store::TMP_MAX_AGE)).await.unwrap_or(0);
                let result = crate::db::pool::with_user_db(&pools, &user, move |c| maintain(c, &store, now()).map_err(|e| format!("{e:?}"))).await;
                match result {
                    Ok(m) if m != Maintained::default() || swept_tmp > 0 => {
                        // Trash emptied, versions pruned: the index lets go of them.
                        text::changed(&user);
                        tracing::info!(versions = m.versions, trashed = m.trashed, blobs = m.blobs, orphans = m.orphans, tmp = swept_tmp, "Files: maintenance");
                    }
                    Ok(_) => {}
                    Err(e) => tracing::warn!(error = %e, "Files: maintenance failed"),
                }
            }
        }
    });
}

/// The files part of a user export: every file and folder with its path,
/// tags and versions, each version naming its blob in the exported data
/// directory (`files/blobs/..`). Read from the user's database opened
/// read-only; `None` when it has no Files tables or no files.
pub fn export_manifest(db_path: &std::path::Path) -> Option<serde_json::Value> {
    let conn = Connection::open_with_flags(db_path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX).ok()?;
    let _ = conn.busy_timeout(Duration::from_secs(10));
    let rows = db::all(&conn).ok()?;
    if rows.is_empty() {
        return None;
    }
    let by_id: std::collections::HashMap<i64, &db::FileRow> = rows.iter().map(|f| (f.id, f)).collect();
    let path = |f: &db::FileRow| {
        let mut parts = vec![f.name.clone()];
        let mut up = f.parent_id;
        while let Some(p) = up.and_then(|id| by_id.get(&id)) {
            if parts.len() > 4096 {
                break;
            }
            parts.push(p.name.clone());
            up = p.parent_id;
        }
        parts.reverse();
        parts.join("/")
    };
    let tags = db::tags_of(&conn, &rows.iter().map(|f| f.id).collect::<Vec<_>>()).ok()?;
    let entries: Vec<serde_json::Value> = rows
        .iter()
        .map(|f| {
            let versions: Vec<serde_json::Value> = db::versions(&conn, f.id)
                .unwrap_or_default()
                .into_iter()
                .map(|v| {
                    serde_json::json!({
                        "id": v.id, "sha256": v.sha256, "blob": store::Store::blob_rel(&v.sha256), "size": v.size,
                        "createdAt": v.created_at, "createdBy": v.created_by, "note": v.note,
                        "pinned": v.pinned, "conflict": v.conflict,
                    })
                })
                .collect();
            serde_json::json!({
                "id": f.id, "path": path(f), "kind": f.kind, "mime": f.mime, "size": f.size,
                "createdAt": f.created_at, "modifiedAt": f.modified_at, "trashedAt": f.trashed_at,
                "source": f.source, "currentVersion": f.current_version_id,
                "tags": tags.get(&f.id).map(|t| t.iter().map(|t| t.name.clone()).collect::<Vec<_>>()).unwrap_or_default(),
                "versions": versions,
            })
        })
        .collect();
    Some(serde_json::json!({
        "format": "Rave Files: every file and folder with its path below My files; each version's bytes are the blob it names, below this data directory",
        "entries": entries,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use db::{NewContent, OnExisting};

    #[test]
    fn maintenance_prunes_versions_and_the_trash_and_their_blobs() {
        let dir = tempfile::TempDir::new().unwrap();
        std::fs::create_dir_all(dir.path().join("ab")).unwrap();
        let store = store::Store::for_user(dir.path().to_str().unwrap(), "ab").unwrap();
        let conn = crate::db::pool::open_test_db();
        let blob = |sha: &str| {
            let p = store.blob_path(sha);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, sha).unwrap();
            NewContent { sha256: sha.into(), size: 1, mime: "text/plain".into(), created_by: "web".into(), note: None, source: "upload".into() }
        };
        let (s1, s2, s3, s4) = ("11".repeat(32), "22".repeat(32), "33".repeat(32), "44".repeat(32));
        let day = retention::DAY;
        let t0 = 1_800_000_000 - 1_800_000_000 % day;
        let (f, _) = db::add_file(&conn, None, "a", &blob(&s1), OnExisting::Rename, None, t0).unwrap();
        db::add_version(&conn, f.id, &blob(&s2), None, false, None, t0 + 10).unwrap();
        db::add_version(&conn, f.id, &blob(&s3), None, false, None, t0 + 20).unwrap();
        let (g, _) = db::add_file(&conn, None, "b", &blob(&s4), OnExisting::Rename, None, t0).unwrap();
        db::trash(&conn, g.id, t0).unwrap();

        // The same day: nothing goes.
        assert_eq!(maintain(&conn, &store, t0 + 100).unwrap(), Maintained::default());
        // Two days on: one a day (the current one), the older two go.
        let m = maintain(&conn, &store, t0 + 2 * day).unwrap();
        assert_eq!((m.versions, m.blobs, m.trashed), (2, 2, 0));
        assert!(!store.blob_path(&s1).exists() && !store.blob_path(&s2).exists() && store.blob_path(&s3).exists());
        // After the trash's 30 days.
        let m = maintain(&conn, &store, t0 + 31 * day).unwrap();
        assert_eq!((m.trashed, m.blobs), (1, 1));
        assert!(!store.blob_path(&s4).exists());
        assert_eq!(db::all(&conn).unwrap().len(), 1);
    }

    #[test]
    fn quotas() {
        let mut config: AppConfig = figment::Figment::new().extract().unwrap();
        config.files_quota_mb = 5;
        assert_eq!(quota_bytes(&config, None), Some(5 * MB));
        assert_eq!(quota_bytes(&config, Some(7)), Some(7 * MB));
        assert_eq!(quota_bytes(&config, Some(0)), None);
        config.files_quota_mb = 0;
        assert_eq!(quota_bytes(&config, None), None);
    }

    #[test]
    fn export_manifest_lists_paths_versions_and_blobs() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("db.sqlite");
        {
            let mut conn = Connection::open(&path).unwrap();
            crate::auth::user_data::run_user_migrations(&mut conn).unwrap();
            let d = db::create_folder(&conn, None, "Projects", 1).unwrap();
            let c = NewContent { sha256: "ab".repeat(32), size: 3, mime: "text/plain".into(), created_by: "web".into(), note: None, source: "upload".into() };
            db::add_file(&conn, Some(d.id), "a.txt", &c, OnExisting::Rename, None, 1).unwrap();
        }
        let m = export_manifest(&path).unwrap();
        let entries = m["entries"].as_array().unwrap();
        assert_eq!(entries[1]["path"], "Projects/a.txt");
        assert_eq!(entries[1]["versions"][0]["blob"], format!("files/blobs/ab/{}", "ab".repeat(32)));
    }
}
