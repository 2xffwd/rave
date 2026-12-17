//! Import of a Trilium export: the zip of *Export → This note and all its
//! descendants* (HTML or Markdown format). It runs in the background
//! (`notebook_imports`, progress in `done`/`total`), one at a time per user.
//!
//! The zip's `!!!meta.json` lists the notes as a tree (`files`, each with
//! `children`); a note's data file and its children's folder are named
//! relative to its parent's folder. Every note gets a new id; Trilium's ids
//! map to them for links, clones (`isClone` entries become a second place)
//! and relations.
//!
//! - `text`: HTML to Markdown (`super::html_md`); a note whose formatting
//!   could not all be kept also keeps the original HTML as a revision
//!   (format `html`) and counts as `lossy`.
//! - `code`: the source, its language from the mime type; `mermaid`: a
//!   mermaid code block.
//! - `image` and `file`: a note with the file as its attachment.
//! - `book` and other containers: a note with no text.
//! - Any other type (canvas, mind map, relation map, ...): a note saying what
//!   it was, with its data attached, so nothing is lost.
//! - Labels: `dateNote`/`monthNote`/`yearNote` map the journal,
//!   `calendarRoot` becomes the journal's top (when there is none),
//!   `excludeFromLlm` hides the note from agents; other labels without a
//!   value become tags (made when missing) unless they are Trilium's own;
//!   the rest (labels with values, relations, Trilium's own) are kept as
//!   attributes.
//! - Attachments (and image notes) go into the Files store, counted in the
//!   quota.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Deserializer};

use super::db::{self, NewNote, NotebookError};
use super::html_md::{self, Resolve};

/// The import's archive while it runs: `DATA_DIR/<user>/notebook-import/<id>.zip`.
pub const DIR: &str = "notebook-import";
/// Largest `!!!meta.json` read (it is parsed as it is read, never held whole).
const MAX_META: u64 = 64 * 1024 * 1024;
/// Most entries (notes, clones, attributes and attachments together) the
/// `!!!meta.json` may list: counted while it is parsed, so a file of empty
/// objects (`[{},{},..]`, a few bytes each, hundreds in memory) stops early.
const MAX_META_ITEMS: usize = 1_000_000;
/// Largest note text read from the zip (HTML before conversion: it shrinks
/// to Markdown, so somewhat more than a body may hold).
const MAX_NOTE_DATA: u64 = 2 * super::MAX_BODY as u64;
/// Most notes (and clones) one import brings.
pub const MAX_NOTES: usize = 200_000;
/// What one import may unpack, as a multiple of the archive's size (at
/// least [`MIN_BUDGET`]): text compresses well, but not this well; a zip
/// bomb does.
const BUDGET_RATIO: u64 = 20;
const MIN_BUDGET: u64 = 1 << 30;

/// Trilium's own labels: kept as attributes, never made tags.
const SYSTEM_LABELS: &[&str] = &[
    "iconClass", "iconEmoji", "dayTemplate", "color", "cssClass", "sorted", "sortDirection", "sortFoldersFirst", "top", "bottom", "archived", "readOnly", "autoReadOnlyDisabled",
    "template", "workspace", "workspaceIconClass", "workspaceTabBackgroundColor", "hidePromotedAttributes", "calendarRoot", "dateNote", "monthNote",
    "yearNote", "weekNote", "quarterNote", "excludeFromLlm", "excludeFromExport", "excludeFromNoteMap", "shareRoot", "shareAlias", "shareHiddenFromTree",
    "shareCredentials", "shareIndex", "shareRaw", "shareOmitDefaultCss", "shareDisallowRobotIndexing", "shareFavicon", "shareJs", "shareCss",
    "shareTemplateNoPrefix", "run", "runOnInstance", "runAtHour", "widget", "appCss", "appTheme", "customRequestHandler", "customResourceProvider",
    "pageSize", "viewType", "expanded", "keyboardShortcut", "toc", "pageUrl", "originalFileName", "fileSize", "mapRootNoteId", "childrenOverview",
    "hideChildrenOverview", "inbox", "sqlConsole", "sqlConsoleHome", "bookmarked", "bookmarkFolder", "mapType", "docName", "displayRelations",
    "hideRelations", "titleTemplate", "newNotesOnTop", "clipperInbox", "disableVersioning", "disableInclusion", "includeNoteLink", "hideHighlightWidget",
    "printLandscape", "printPageSize", "searchHome", "hoistedSearchHome", "hoistedInbox", "language", "textNoteEditorType", "iconPack", "webViewSrc",
    "label", "relation", "internalLink", "imageLink", "relationMapLink", "includeMapLink", "template", "child", "executeButton", "executeDescription",
    "orderBy", "orderDirection", "limit", "debug", "fastSearch", "includeArchivedNotes", "ancestorDepth", "ancestor", "searchString", "searchScript",
];

fn nullable<'de, D: Deserializer<'de>, T: Default + Deserialize<'de>>(d: D) -> Result<T, D::Error> {
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

thread_local! {
    /// Entries of the `!!!meta.json` being parsed on this thread
    /// ([`counted`]) that may still come.
    static META_ITEMS: std::cell::Cell<usize> = const { std::cell::Cell::new(MAX_META_ITEMS) };
}

/// A list of the `!!!meta.json` (`null`: empty), each entry counted against
/// [`MAX_META_ITEMS`] for the whole file.
fn counted<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Vec<T>, D::Error> {
    struct Counted<T>(std::marker::PhantomData<T>);
    impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for Counted<T> {
        type Value = Vec<T>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a list")
        }
        fn visit_unit<E: serde::de::Error>(self) -> Result<Vec<T>, E> {
            Ok(Vec::new())
        }
        fn visit_none<E: serde::de::Error>(self) -> Result<Vec<T>, E> {
            Ok(Vec::new())
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<T>, A::Error> {
            let mut out = Vec::new();
            while let Some(x) = seq.next_element()? {
                let left = META_ITEMS.with(|c| {
                    let left = c.get().checked_sub(1);
                    c.set(left.unwrap_or(0));
                    left
                });
                if left.is_none() {
                    return Err(serde::de::Error::custom("it lists too many entries"));
                }
                out.push(x);
            }
            Ok(out)
        }
    }
    d.deserialize_any(Counted(std::marker::PhantomData))
}

/// Parse a `!!!meta.json` as it is read, with at most `max_items` entries.
pub fn parse_meta(r: impl Read, max_items: usize) -> Result<MetaFile, String> {
    META_ITEMS.with(|c| c.set(max_items));
    serde_json::from_reader(std::io::BufReader::new(r)).map_err(|e| format!("Trilium's !!!meta.json could not be read: {e}"))
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MetaFile {
    #[serde(deserialize_with = "counted")]
    pub files: Vec<NoteMeta>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NoteMeta {
    #[serde(deserialize_with = "nullable")]
    pub note_id: String,
    #[serde(deserialize_with = "nullable")]
    pub is_clone: bool,
    /// Trilium's own files in the export (`index.html`, `navigation.html`,
    /// `style.css` of an HTML export): not notes.
    #[serde(deserialize_with = "nullable")]
    pub no_import: bool,
    #[serde(deserialize_with = "nullable")]
    pub title: String,
    #[serde(deserialize_with = "nullable")]
    pub note_position: f64,
    pub prefix: Option<String>,
    #[serde(deserialize_with = "nullable")]
    pub is_expanded: bool,
    #[serde(rename = "type", deserialize_with = "nullable")]
    pub kind: String,
    #[serde(deserialize_with = "nullable")]
    pub mime: String,
    pub format: Option<String>,
    pub data_file_name: Option<String>,
    pub dir_file_name: Option<String>,
    #[serde(deserialize_with = "counted")]
    pub attributes: Vec<AttrMeta>,
    #[serde(deserialize_with = "counted")]
    pub attachments: Vec<AttachMeta>,
    #[serde(deserialize_with = "counted")]
    pub children: Vec<NoteMeta>,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AttrMeta {
    #[serde(rename = "type", deserialize_with = "nullable")]
    pub kind: String,
    #[serde(deserialize_with = "nullable")]
    pub name: String,
    #[serde(deserialize_with = "nullable")]
    pub value: String,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AttachMeta {
    #[serde(deserialize_with = "nullable")]
    pub attachment_id: String,
    #[serde(deserialize_with = "nullable")]
    pub title: String,
    #[serde(deserialize_with = "nullable")]
    pub role: String,
    #[serde(deserialize_with = "nullable")]
    pub mime: String,
    pub data_file_name: Option<String>,
}

/// What an import brought, for its report.
#[derive(Debug, Default, Clone, PartialEq, serde::Serialize, Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct ImportSummary {
    pub notes: u64,
    /// Second places of notes (Trilium's clones).
    pub clones: u64,
    pub attachments: u64,
    /// Tags put on notes (labels without a value).
    pub tags: u64,
    /// Labels and relations kept as attributes.
    pub attributes: u64,
    pub day_notes: u64,
    /// Notes whose formatting could not all be kept (their original HTML is a revision).
    pub lossy: u64,
    /// Notes of a type Rave has no editor for (their data is attached).
    pub unsupported: u64,
    /// Links to notes or files that were not in the export.
    pub broken_links: u64,
    /// Clones whose note was not in the export, files missing from the zip.
    pub skipped: u64,
    /// Attachments not stored: over the quota or too large.
    pub over_quota: u64,
    /// Titles of the lossy notes (the first 50).
    pub lossy_titles: Vec<String>,
}

fn sql(e: rusqlite::Error) -> String {
    e.to_string()
}

// ---------------------------------------------------------------------------
// Jobs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct NotebookImportView {
    pub id: i64,
    /// `trilium`.
    pub kind: String,
    /// `running`, `done` or `error`.
    pub state: String,
    pub archive_name: String,
    pub archive_size: i64,
    /// The note it goes under (`null`: the top).
    pub parent_id: Option<String>,
    /// The first note it made (open it when done).
    pub root_id: Option<String>,
    pub total: i64,
    pub done: i64,
    pub summary: ImportSummary,
    pub error: Option<String>,
    pub created_at: i64,
    pub finished_at: Option<i64>,
}

fn view_row(r: &rusqlite::Row) -> rusqlite::Result<NotebookImportView> {
    let summary: String = r.get(9)?;
    Ok(NotebookImportView {
        id: r.get(0)?,
        kind: r.get(1)?,
        state: r.get(2)?,
        archive_name: r.get(3)?,
        archive_size: r.get(4)?,
        parent_id: r.get(5)?,
        root_id: r.get(6)?,
        total: r.get(7)?,
        done: r.get(8)?,
        summary: serde_json::from_str(&summary).unwrap_or_default(),
        error: r.get(10)?,
        created_at: r.get(11)?,
        finished_at: r.get(12)?,
    })
}

const JOB_COLS: &str = "id, kind, state, archive_name, archive_size, parent_id, root_id, total, done, summary, error, created_at, finished_at";

/// Imports running in this process (user, id).
fn running() -> std::sync::MutexGuard<'static, HashSet<(String, i64)>> {
    static SET: std::sync::OnceLock<Mutex<HashSet<(String, i64)>>> = std::sync::OnceLock::new();
    SET.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// A new job of `user`'s, unless one is running (`None`). The check and the
/// row are one transaction, and the job counts as running in this process
/// from the start (while its upload comes in, before [`spawn`]): a look at
/// the jobs meanwhile does not take it for one a restart cut off.
pub fn create_job(conn: &Connection, user: &str, name: &str, parent: Option<&str>, now: i64) -> Result<Option<i64>, String> {
    settle_interrupted(conn, user)?;
    let marked = std::cell::Cell::new(None);
    let out = crate::db::write_atomic(conn, |c| {
        let busy: bool = c.query_row("SELECT EXISTS (SELECT 1 FROM notebook_imports WHERE state = 'running')", [], |r| r.get(0)).map_err(sql)?;
        if busy {
            return Ok(None);
        }
        c.execute(
            "INSERT INTO notebook_imports (kind, state, archive_name, parent_id, created_at, updated_at) VALUES ('trilium', 'running', ?1, ?2, ?3, ?3)",
            params![name, parent, now],
        )
        .map_err(sql)?;
        let id = c.last_insert_rowid();
        // Before the commit: no one sees the row before it counts as running.
        running().insert((user.to_string(), id));
        marked.set(Some(id));
        Ok(Some(id))
    });
    if out.is_err()
        && let Some(id) = marked.get()
    {
        running().remove(&(user.to_string(), id));
    }
    out
}

/// A job made by [`create_job`] whose upload is still coming in. Dropped
/// (the request cut off, the upload refused) it removes the archive, stops
/// counting as running and deletes the job's row; [`spawn`] takes it over.
pub struct Pending {
    user: String,
    id: i64,
    path: PathBuf,
    pools: Option<std::sync::Arc<crate::db::pool::DbPoolManager>>,
}

impl Pending {
    pub fn new(user: &str, id: i64, path: PathBuf, pools: std::sync::Arc<crate::db::pool::DbPoolManager>) -> Self {
        Pending { user: user.to_string(), id, path, pools: Some(pools) }
    }
    pub fn id(&self) -> i64 {
        self.id
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    /// Give up the job now (and wait for its row to go).
    pub async fn abandon(mut self) {
        let _ = tokio::fs::remove_file(&self.path).await;
        running().remove(&(self.user.clone(), self.id));
        if let Some(pools) = self.pools.take() {
            let (user, id) = (self.user.clone(), self.id);
            let _ = crate::db::pool::with_user_db(&pools, &self.user, move |c| delete_job(c, &user, id)).await;
        }
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        let Some(pools) = self.pools.take() else { return };
        let _ = std::fs::remove_file(&self.path);
        running().remove(&(self.user.clone(), self.id));
        let (user, id) = (self.user.clone(), self.id);
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn(async move {
                let u = user.clone();
                let _ = crate::db::pool::with_user_db(&pools, &u, move |c| delete_job(c, &user, id)).await;
            });
        }
    }
}

/// Remove what imports and exports left behind (a crash, a restart): the
/// archives of imports that are not running and export zips older than
/// `max_age`. Returns how many.
pub fn sweep_leftovers(data_dir: &str, user: &str, max_age: std::time::Duration) -> usize {
    if !crate::db::pool::valid_user_hash(user) {
        return 0;
    }
    let old = |p: &Path| {
        std::fs::metadata(p).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age >= max_age)
    };
    let home = Path::new(data_dir).join(user);
    let mut gone = 0;
    if let Ok(entries) = std::fs::read_dir(home.join(DIR)) {
        for e in entries.flatten() {
            let path = e.path();
            let id = path.file_stem().and_then(|s| s.to_str()).and_then(|s| s.parse::<i64>().ok());
            if id.is_some_and(|id| running().contains(&(user.to_string(), id))) || !old(&path) {
                continue;
            }
            if std::fs::remove_file(&path).is_ok() {
                gone += 1;
            }
        }
    }
    if let Ok(entries) = std::fs::read_dir(&home) {
        for e in entries.flatten() {
            let name = e.file_name();
            let name = name.to_string_lossy();
            if name.starts_with(super::export::TEMP_PREFIX) && name.ends_with(".zip") && old(&e.path()) && std::fs::remove_file(e.path()).is_ok() {
                gone += 1;
            }
        }
    }
    gone
}

pub fn job(conn: &Connection, user: &str, id: i64) -> Result<Option<NotebookImportView>, String> {
    settle_interrupted(conn, user)?;
    conn.query_row(&format!("SELECT {JOB_COLS} FROM notebook_imports WHERE id = ?1"), [id], view_row).optional().map_err(sql)
}

pub fn jobs(conn: &Connection, user: &str) -> Result<Vec<NotebookImportView>, String> {
    settle_interrupted(conn, user)?;
    let mut stmt = conn.prepare(&format!("SELECT {JOB_COLS} FROM notebook_imports ORDER BY id DESC LIMIT 50")).map_err(sql)?;
    let rows = stmt.query_map([], view_row).map_err(sql)?.collect::<rusqlite::Result<Vec<_>>>().map_err(sql)?;
    Ok(rows)
}

/// A job left `running` by a process that stopped: an error now (what it
/// brought stays; import the zip again into another place to retry).
fn settle_interrupted(conn: &Connection, user: &str) -> Result<(), String> {
    let mut stmt = conn.prepare("SELECT id FROM notebook_imports WHERE state = 'running'").map_err(sql)?;
    let ids: Vec<i64> = stmt.query_map([], |r| r.get(0)).map_err(sql)?.collect::<rusqlite::Result<_>>().map_err(sql)?;
    let live = running();
    for id in ids {
        if !live.contains(&(user.to_string(), id)) {
            conn.execute(
                "UPDATE notebook_imports SET state = 'error', error = 'The import stopped when the server restarted', finished_at = ?2 WHERE id = ?1",
                params![id, super::now()],
            )
            .map_err(sql)?;
        }
    }
    Ok(())
}

pub fn set_size(conn: &Connection, id: i64, size: u64) -> Result<(), String> {
    conn.execute("UPDATE notebook_imports SET archive_size = ?2 WHERE id = ?1", params![id, size as i64]).map(|_| ()).map_err(sql)
}

pub fn delete_job(conn: &Connection, user: &str, id: i64) -> Result<bool, String> {
    if running().contains(&(user.to_string(), id)) {
        return Ok(false);
    }
    conn.execute("DELETE FROM notebook_imports WHERE id = ?1", [id]).map(|n| n > 0).map_err(sql)
}

fn progress(conn: &Connection, id: i64, done: usize, total: usize) {
    let _ = conn.execute("UPDATE notebook_imports SET done = ?2, total = ?3, updated_at = ?4 WHERE id = ?1", params![id, done as i64, total as i64, super::now()]);
}

fn finish(conn: &Connection, id: i64, result: &Result<(ImportSummary, Option<String>), String>) {
    let now = super::now();
    let _ = match result {
        Ok((s, root)) => conn.execute(
            "UPDATE notebook_imports SET state = 'done', summary = ?2, root_id = ?3, done = total, finished_at = ?4, updated_at = ?4 WHERE id = ?1",
            params![id, serde_json::to_string(s).unwrap_or_default(), root, now],
        ),
        Err(e) => conn.execute(
            "UPDATE notebook_imports SET state = 'error', error = ?2, finished_at = ?3, updated_at = ?3 WHERE id = ?1",
            params![id, e, now],
        ),
    };
}

/// Where the archive of job `id` is kept while it runs.
pub fn archive_path(data_dir: &str, user: &str, id: i64) -> Option<PathBuf> {
    crate::db::pool::valid_user_hash(user).then(|| Path::new(data_dir).join(user).join(DIR).join(format!("{id}.zip")))
}

/// What a running import needs.
pub struct Env {
    pub config: std::sync::Arc<crate::config::AppConfig>,
    pub pools: std::sync::Arc<crate::db::pool::DbPoolManager>,
    pub engine: std::sync::Arc<crate::search::engine::SearchEngine>,
    pub events: std::sync::Arc<crate::realtime::events::EventBus>,
    pub quota: Option<u64>,
}

/// Run the job in the background; the archive is removed when it ends.
pub fn spawn(env: Env, mut job: Pending, parent: Option<String>) {
    // The job is the background task's now.
    job.pools = None;
    let (user, id) = (job.user.clone(), job.id);
    running().insert((user.clone(), id));
    tokio::spawn(async move {
        let Some(path) = archive_path(&env.config.data_dir, &user, id) else { return };
        let store = crate::files::store::Store::of(&env.config, &user);
        if let Some(s) = &store {
            let _ = s.ensure_root().await;
        }
        let lock = crate::files::store::lock(&user);
        let quota = env.quota;
        let max_file = crate::files::max_upload_bytes(&env.config);
        let p = path.clone();
        let result = crate::db::pool::with_user_db(&env.pools, &user, move |conn| {
            let sink = StoreSink { store: store.as_ref(), lock: &lock, quota, max_file };
            let out = import(conn, &p, parent.as_deref(), &sink, &mut |done, total| progress(conn, id, done, total), super::now());
            finish(conn, id, &out);
            out
        })
        .await;
        if let Err(e) = &result {
            tracing::warn!(error = %e, "Notes: a Trilium import failed");
        }
        let _ = tokio::fs::remove_file(&path).await;
        running().remove(&(user.clone(), id));
        env.events.publish(&user, crate::realtime::events::MailEvent::NotebookChanged { ids: Vec::new() }).await;
        super::index::changed(&env.engine, &env.pools, &user);
    });
}

/// Where attachment bytes go.
pub trait Sink {
    /// Store what `data` holds as attachment `att_id` of `note`, read as it
    /// is stored (never whole in memory). `Ok(false)`: not stored (over the
    /// quota, more than [`Sink::max`]).
    fn put(&self, conn: &Connection, note: &str, att_id: &str, name: &str, mime: &str, data: &mut dyn Read) -> Result<bool, String>;
    /// The largest file it takes (bytes).
    fn max(&self) -> u64;
}

/// The user's Files store (blobs under its lock, the quota checked).
pub struct StoreSink<'a> {
    pub store: Option<&'a crate::files::store::Store>,
    pub lock: &'a std::sync::Arc<tokio::sync::Mutex<()>>,
    pub quota: Option<u64>,
    pub max_file: u64,
}

impl Sink for StoreSink<'_> {
    fn max(&self) -> u64 {
        self.max_file
    }

    fn put(&self, conn: &Connection, note: &str, att_id: &str, name: &str, mime: &str, data: &mut dyn Read) -> Result<bool, String> {
        let Some(store) = self.store else { return Ok(false) };
        let err = |e: std::io::Error| format!("Could not store an attachment: {e}");
        let Some(part) = stage_blob(store, data, self.max_file).map_err(err)? else { return Ok(false) };
        let _held = self.lock.blocking_lock();
        let target = store.blob_path(&part.sha256);
        let placed = !target.is_file();
        if placed {
            if let Some(dir) = target.parent() {
                std::fs::create_dir_all(dir).map_err(err)?;
            }
            std::fs::rename(&part.path, &target).map_err(err)?;
        }
        let added = db::add_attachment(conn, db::NewAttachment { note, id: Some(att_id), name, mime, sha256: &part.sha256, size: part.size, by: "import" }, self.quota, super::now());
        if added.is_err() && placed {
            // Placed for this row only (under the lock): no one uses it.
            let _ = std::fs::remove_file(&target);
        }
        match added {
            Ok(_) => Ok(true),
            Err(NotebookError::OverQuota) => Ok(false),
            Err(e) => Err(format!("{e:?}")),
        }
    }
}

/// A file in the store's `tmp/`, removed when dropped unless moved away
/// (the Files sweep removes one a crash left).
struct Part {
    path: PathBuf,
    sha256: String,
    size: u64,
}

impl Drop for Part {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Copy `data` into the store's `tmp/`, hashing as it goes; `None` when it
/// holds more than `max` bytes.
fn stage_blob(store: &crate::files::store::Store, data: &mut dyn Read, max: u64) -> std::io::Result<Option<Part>> {
    use sha2::Digest;
    use std::io::Write;
    let tmp = store.root().join("tmp");
    std::fs::create_dir_all(&tmp)?;
    let mut part = Part { path: tmp.join(uuid::Uuid::new_v4().to_string()), sha256: String::new(), size: 0 };
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&part.path)?;
    let mut hasher = sha2::Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = data.read(&mut buf)?;
        if n == 0 {
            break;
        }
        part.size += n as u64;
        if part.size > max {
            return Ok(None);
        }
        hasher.update(&buf[..n]);
        file.write_all(&buf[..n])?;
    }
    file.sync_all()?;
    part.sha256 = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
    Ok(Some(part))
}

// ---------------------------------------------------------------------------
// The import
// ---------------------------------------------------------------------------

/// One note (not a clone) planned.
struct Plan {
    /// Without its children (planned apart).
    meta: NoteMeta,
    /// Its folder in the zip (where its data file and its children's folder are).
    dir: String,
    new_id: String,
    parent: Option<String>,
    /// Its data file, when it is the only note naming it.
    data: Option<String>,
    /// Its attachments with a file of their own: index in `meta.attachments`, path, new id.
    atts: Vec<(usize, String, String)>,
    /// Files it names that another note or attachment named first (not read twice).
    shared: u64,
}

/// Normalise a zip path: `a/./b/../c` → `a/c`; `None` when it climbs out.
fn norm(path: &str) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for p in path.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            p => parts.push(p),
        }
    }
    Some(parts.join("/"))
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() { name.to_string() } else { format!("{dir}/{name}") }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Ok(v) = u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("zz"), 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Links and pictures of one note's HTML, resolved to what the import made.
struct Links<'a> {
    dir: &'a str,
    notes_by_path: &'a HashMap<String, String>,
    notes_by_tid: &'a HashMap<String, String>,
    atts_by_path: &'a HashMap<String, String>,
    atts_by_tid: &'a HashMap<String, String>,
    broken: u64,
}

impl Links<'_> {
    fn local(&self, raw: &str) -> Option<Result<String, ()>> {
        let raw = raw.trim();
        let lower = raw.to_ascii_lowercase();
        if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("mailto:") {
            return None;
        }
        // #root/a/b/noteId (a link Trilium could not make relative).
        if let Some(path) = raw.strip_prefix('#') {
            let id = path.rsplit('/').next().unwrap_or("").split('?').next().unwrap_or("");
            return Some(self.notes_by_tid.get(id).map(|n| format!("note:{n}")).ok_or(()));
        }
        // api/images/<noteId>/<name>, api/attachments/<id>/image/<name>
        let api = raw.trim_start_matches("../").trim_start_matches('/');
        if let Some(rest) = api.strip_prefix("api/images/") {
            let id = rest.split('/').next().unwrap_or("");
            return Some(self.notes_by_tid.get(id).and_then(|n| self.atts_by_tid.get(&format!("note:{n}"))).map(|a| format!("attachment:{a}")).ok_or(()));
        }
        if let Some(rest) = api.strip_prefix("api/attachments/") {
            let id = rest.split('/').next().unwrap_or("");
            return Some(self.atts_by_tid.get(id).map(|a| format!("attachment:{a}")).ok_or(()));
        }
        let path = raw.split(['#', '?']).next().unwrap_or("");
        if path.is_empty() || lower.contains(':') {
            return Some(Err(()));
        }
        let full = norm(&join(self.dir, &percent_decode(path)))?;
        if let Some(a) = self.atts_by_path.get(&full) {
            return Some(Ok(format!("attachment:{a}")));
        }
        Some(self.notes_by_path.get(&full).map(|n| format!("note:{n}")).ok_or(()))
    }
}

impl Resolve for Links<'_> {
    fn link(&mut self, href: &str) -> Option<String> {
        match self.local(href) {
            None => html_md::Plain.link(href),
            Some(Ok(t)) => Some(t),
            Some(Err(())) => {
                self.broken += 1;
                None
            }
        }
    }
    fn image(&mut self, src: &str) -> Option<String> {
        match self.local(src) {
            None => html_md::Plain.image(src),
            Some(Ok(t)) => Some(t),
            Some(Err(())) => {
                self.broken += 1;
                None
            }
        }
    }
}

/// The language of a code note from its mime type.
fn lang_of(mime: &str) -> Option<String> {
    let m = mime.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    let l = m.rsplit('/').next().unwrap_or("");
    let l = l.trim_start_matches("x-").trim_start_matches("x-");
    let l = match l {
        "" | "plain" => return None,
        "javascript" | "ecmascript" => "javascript",
        "vnd.mermaid" | "mermaid" => "mermaid",
        "typescript" => "typescript",
        "python" => "python",
        "sh" | "shellscript" => "sh",
        "c++src" | "c++" => "cpp",
        "csrc" => "c",
        other => other,
    };
    (l.len() <= 32 && l.bytes().all(|b| b.is_ascii_alphanumeric() || b"+-_.#".contains(&b))).then(|| l.to_string())
}

/// What one entry of the zip gave.
enum Entry {
    Missing,
    /// Larger than asked, or than what is left of the import's budget.
    TooLarge,
    Data(Vec<u8>),
}

/// An entry read whole: at most `max` bytes, taken from `budget`.
fn read_entry(zip: &mut zip::ZipArchive<std::fs::File>, name: &str, max: u64, budget: &mut u64) -> Entry {
    let Ok(f) = zip.by_name(name) else { return Entry::Missing };
    let cap = max.min(*budget);
    if f.size() > cap {
        return Entry::TooLarge;
    }
    let mut out = Vec::new();
    if f.take(cap + 1).read_to_end(&mut out).is_err() {
        return Entry::Missing;
    }
    *budget = budget.saturating_sub(out.len() as u64);
    if out.len() as u64 > cap { Entry::TooLarge } else { Entry::Data(out) }
}

/// Reads through, counting.
struct Counting<'a, R> {
    inner: R,
    count: &'a mut u64,
}

impl<R: Read> Read for Counting<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        *self.count += n as u64;
        Ok(n)
    }
}

/// What storing an entry as an attachment gave.
enum Stored {
    Yes,
    /// Over the quota, larger than the sink takes.
    No,
    /// Not in the zip, or over the import's budget.
    Skipped,
}

/// An attachment to store: its note, id, name and the type the export gives.
struct NewAtt<'a> {
    note: &'a str,
    id: &'a str,
    name: &'a str,
    mime: &'a str,
}

/// Store entry `path` as attachment `a`, streamed (only its first bytes are
/// held, to tell a picture's type).
fn put_entry(zip: &mut zip::ZipArchive<std::fs::File>, path: &str, conn: &Connection, sink: &dyn Sink, a: NewAtt, budget: &mut u64) -> Result<Stored, String> {
    let Ok(mut f) = zip.by_name(path) else { return Ok(Stored::Skipped) };
    if f.size() > *budget {
        return Ok(Stored::Skipped);
    }
    if f.size() > sink.max() {
        return Ok(Stored::No);
    }
    let mut head = Vec::with_capacity(16);
    if (&mut f).take(16).read_to_end(&mut head).is_err() {
        return Ok(Stored::Skipped);
    }
    let mime = attachment_mime(&clean_mime(a.mime), a.name, &head);
    let limit = sink.max().min(*budget);
    let mut used = 0u64;
    let stored = {
        let mut reader = Counting { inner: std::io::Cursor::new(head).chain(f).take(limit + 1), count: &mut used };
        sink.put(conn, a.note, a.id, a.name, &mime, &mut reader)?
    };
    *budget = budget.saturating_sub(used);
    Ok(if stored { Stored::Yes } else { Stored::No })
}

/// A media type from the export, as stored: `type/subtype` of token
/// characters (parameters dropped), at most 100 bytes; else empty (then
/// guessed from the name or the bytes).
fn clean_mime(given: &str) -> String {
    let m = given.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    let token = |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$&^_.+-".contains(&b));
    match m.split_once('/') {
        Some((t, sub)) if m.len() <= 100 && token(t) && token(sub) => m,
        _ => String::new(),
    }
}

/// An attachment's name as stored (as Files names are: no separators or
/// control characters, not too long).
fn att_name(raw: &str) -> String {
    crate::files::names::sanitize(raw, "attachment")
}

fn ext_of(name: &str) -> &str {
    name.rsplit_once('.').map(|(_, e)| e).filter(|e| e.len() <= 8).unwrap_or("bin")
}

/// Import the zip at `path` under `parent` (`None`: the top). Returns what
/// it brought and the first note it made.
pub fn import(conn: &Connection, path: &Path, parent: Option<&str>, sink: &dyn Sink, progress: &mut dyn FnMut(usize, usize), now: i64) -> Result<(ImportSummary, Option<String>), String> {
    let archive_size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    import_within(conn, path, parent, sink, progress, now, budget_for(archive_size))
}

/// What an import of an archive of `size` bytes may unpack.
pub fn budget_for(size: u64) -> u64 {
    size.saturating_mul(BUDGET_RATIO).max(MIN_BUDGET)
}

/// [`import`], unpacking at most `budget` bytes: refused at once when the
/// zip's entries say more (they may lie: every read is capped by what is
/// left too, and what does not fit is skipped).
pub fn import_within(
    conn: &Connection,
    path: &Path,
    parent: Option<&str>,
    sink: &dyn Sink,
    progress: &mut dyn FnMut(usize, usize),
    now: i64,
    mut budget: u64,
) -> Result<(ImportSummary, Option<String>), String> {
    let file = std::fs::File::open(path).map_err(|e| format!("Could not open the archive: {e}"))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|_| "This is not a zip archive".to_string())?;
    let declared = (0..zip.len()).filter_map(|i| zip.by_index_raw(i).ok().map(|f| f.size())).fold(0u64, u64::saturating_add);
    if declared > budget {
        return Err(format!("The export unpacks to {} MB, more than {} MB from an archive of this size", declared >> 20, budget >> 20));
    }
    let meta = {
        let f = zip.by_name("!!!meta.json").map_err(|_| "This is not a Trilium export (it has no !!!meta.json)".to_string())?;
        if f.size() > MAX_META {
            return Err(format!("Trilium's !!!meta.json is larger than {} MB", MAX_META >> 20));
        }
        parse_meta(f.take(MAX_META), MAX_META_ITEMS)?
    };
    if let Some(p) = parent {
        db::get_live(conn, p).map_err(|_| "The note to import into is not there".to_string())?;
    }

    // Plan: new ids for every note, where each note's files are. The tree
    // is taken apart as it is walked (no copies of what is below a note).
    let mut plans: Vec<Plan> = Vec::new();
    let mut clones: Vec<(String, Option<String>, Option<String>)> = Vec::new(); // (their id, new parent, prefix)
    let mut notes_by_tid: HashMap<String, String> = HashMap::new();
    let mut notes_by_path: HashMap<String, String> = HashMap::new();
    let mut atts_by_path: HashMap<String, String> = HashMap::new();
    let mut atts_by_tid: HashMap<String, String> = HashMap::new();
    // Every file is one note's or one attachment's: a second note naming
    // it does not read it again (a small zip naming one large file from
    // thousands of notes).
    let mut claimed: HashSet<String> = HashSet::new();
    let mut stack: Vec<(NoteMeta, String, Option<String>)> = meta.files.into_iter().rev().map(|m| (m, String::new(), parent.map(str::to_string))).collect();
    while let Some((mut m, dir, new_parent)) = stack.pop() {
        if plans.len() + clones.len() >= MAX_NOTES {
            return Err(format!("The export has more than {MAX_NOTES} notes"));
        }
        if m.no_import {
            continue;
        }
        if m.is_clone {
            clones.push((std::mem::take(&mut m.note_id), new_parent, m.prefix.take()));
            continue;
        }
        let new_id = super::new_id();
        if !m.note_id.is_empty() {
            notes_by_tid.insert(m.note_id.clone(), new_id.clone());
        }
        let mut shared = 0;
        let mut data = None;
        if let Some(f) = &m.data_file_name
            && let Some(p) = norm(&join(&dir, f))
        {
            if claimed.insert(p.clone()) {
                notes_by_path.insert(p.clone(), new_id.clone());
                // An image or a file note's data is its attachment.
                if matches!(m.kind.as_str(), "image" | "file") {
                    let a = super::new_id();
                    atts_by_path.insert(p.clone(), a.clone());
                    atts_by_tid.insert(format!("note:{new_id}"), a);
                }
                data = Some(p);
            } else {
                shared += 1;
            }
        }
        let mut atts = Vec::new();
        for (i, a) in m.attachments.iter().enumerate() {
            let id = super::new_id();
            if let Some(f) = &a.data_file_name
                && let Some(p) = norm(&join(&dir, f))
            {
                if claimed.insert(p.clone()) {
                    atts_by_path.insert(p.clone(), id.clone());
                    atts.push((i, p, id.clone()));
                } else {
                    shared += 1;
                    continue;
                }
            }
            if !a.attachment_id.is_empty() {
                atts_by_tid.insert(a.attachment_id.clone(), id);
            }
        }
        let child_dir = m.dir_file_name.as_deref().and_then(|d| norm(&join(&dir, d))).unwrap_or_else(|| dir.clone());
        let mut kids = std::mem::take(&mut m.children);
        kids.sort_by(|a, b| a.note_position.partial_cmp(&b.note_position).unwrap_or(std::cmp::Ordering::Equal));
        for c in kids.into_iter().rev() {
            stack.push((c, child_dir.clone(), Some(new_id.clone())));
        }
        plans.push(Plan { meta: m, dir, new_id, parent: new_parent, data, atts, shared });
    }
    let total = plans.len() + clones.len();
    progress(0, total);

    let mut s = ImportSummary::default();
    let mut root = None;
    let mut tag_cache: HashMap<String, String> = HashMap::new();
    let mut journal_set = db::journal_root_id(conn).map_err(|e| format!("{e:?}"))?.is_some();
    for (i, p) in plans.iter().enumerate() {
        let m = &p.meta;
        s.skipped += p.shared;
        let data_path = p.data.as_deref();
        // A note's text, read whole (it is capped); files are streamed.
        let mut text = |s: &mut ImportSummary| match data_path.map(|d| read_entry(&mut zip, d, MAX_NOTE_DATA, &mut budget)) {
            Some(Entry::Data(d)) => Some(d),
            Some(Entry::TooLarge) => {
                s.skipped += 1;
                None
            }
            Some(Entry::Missing) | None => None,
        };
        let title = if m.title.trim().is_empty() { "Untitled".to_string() } else { m.title.chars().take(super::MAX_TITLE).collect() };
        let mut kind = "text";
        let mut lang = None;
        let mut original_html: Option<String> = None;
        // The note's own file as its attachment: (name, attachment id).
        let mut file_att: Option<(String, String)> = None;
        let body = match m.kind.as_str() {
            "text" | "" => match text(&mut s) {
                Some(d) => {
                    let text = String::from_utf8_lossy(&d).into_owned();
                    if m.format.as_deref() == Some("markdown") {
                        html_md::drop_title_heading(&text, &title)
                    } else {
                        let mut links = Links { dir: &p.dir, notes_by_path: &notes_by_path, notes_by_tid: &notes_by_tid, atts_by_path: &atts_by_path, atts_by_tid: &atts_by_tid, broken: 0 };
                        let c = html_md::convert(&text, &mut links);
                        s.broken_links += links.broken;
                        if !c.lossy.is_empty() {
                            s.lossy += 1;
                            if s.lossy_titles.len() < 50 {
                                s.lossy_titles.push(title.clone());
                            }
                            original_html = Some(text);
                        }
                        html_md::drop_title_heading(&c.markdown, &title)
                    }
                }
                None => String::new(),
            },
            // A Mermaid diagram (its own type, or a code note of that
            // language): a mermaid block in a text note, kept verbatim.
            "mermaid" => fenced("mermaid", &text(&mut s)),
            "code" if lang_of(&m.mime).as_deref() == Some("mermaid") => fenced("mermaid", &text(&mut s)),
            "code" => {
                kind = "code";
                lang = lang_of(&m.mime);
                text(&mut s).map(|d| String::from_utf8_lossy(&d).into_owned()).unwrap_or_default()
            }
            "image" | "file" => match (data_path.filter(|d| zip.index_for_name(d).is_some()), data_path.and_then(|d| atts_by_path.get(d))) {
                (Some(d), Some(att)) => {
                    let name = att_name(d.rsplit('/').next().unwrap_or(&title));
                    let line = if m.kind == "image" { format!("![{}](attachment:{att})\n", title.replace(['[', ']'], "")) } else { format!("[{}](attachment:{att})\n", name.replace(['[', ']'], "")) };
                    file_att = Some((name, att.clone()));
                    line
                }
                _ => {
                    s.skipped += 1;
                    String::new()
                }
            },
            // Kept for a later version: the original content, verbatim, as
            // an attachment, and the type in `source_type`.
            other => {
                s.unsupported += 1;
                let label = type_label(other);
                let has_data = data_path.and_then(|d| zip.by_name(d).ok().map(|f| f.size() > 0)).unwrap_or(false);
                if has_data {
                    let att = super::new_id();
                    let name = att_name(&kept_name(other, &title, data_path));
                    let line = format!("{label} from Trilium — opens in a later version: [{}](attachment:{att})\n", name.replace(['[', ']'], ""));
                    file_att = Some((name, att));
                    line
                } else {
                    format!("{label} from Trilium — opens in a later version.\n")
                }
            }
        };
        let new = NewNote {
            parent: p.parent.clone(),
            index: None,
            title,
            body,
            kind: Some(kind.to_string()),
            lang,
            by: "import".to_string(),
            source: Some(format!("import:trilium:{}", m.note_id.chars().take(64).collect::<String>())),
            id: Some(p.new_id.clone()),
            source_type: Some(if m.kind.is_empty() { "text".to_string() } else { m.kind.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').take(32).collect() }).filter(|t| !t.is_empty()),
        };
        let note = match db::create(conn, &new, now) {
            Ok(n) => n,
            // A body over the limit: the note without it (and without its
            // original, as large as the body was).
            Err(NotebookError::TooLarge) => {
                s.skipped += 1;
                original_html = None;
                db::create(conn, &NewNote { body: String::new(), ..new }, now).map_err(|e| format!("{e:?}"))?
            }
            Err(e) => return Err(format!("{e:?}")),
        };
        if root.is_none() {
            root = Some(note.id.clone());
        }
        s.notes += 1;
        if let Some(html) = original_html {
            let _ = db::keep_revision(conn, &note.id, db::Kept { title: &note.title, body: &html, format: "html", by: "import", reason: "import" }, now);
        }
        // The place's prefix and whether it was open.
        if (m.prefix.as_deref().is_some_and(|x| !x.trim().is_empty()) || m.is_expanded)
            && let Some(e) = db::live_entries(conn, &note.id).map_err(|e| format!("{e:?}"))?.first()
        {
            let prefix = m.prefix.clone().filter(|x| !x.trim().is_empty()).map(|x| x.chars().take(100).collect());
            let _ = db::set_entry(conn, e.id, prefix.map(Some), Some(m.is_expanded));
        }
        // Its file and attachments.
        let count = |r: Stored, s: &mut ImportSummary| match r {
            Stored::Yes => s.attachments += 1,
            Stored::No => s.over_quota += 1,
            Stored::Skipped => s.skipped += 1,
        };
        if let (Some((name, att)), Some(d)) = (&file_att, data_path) {
            let r = put_entry(&mut zip, d, conn, sink, NewAtt { note: &note.id, id: att, name, mime: &m.mime }, &mut budget)?;
            count(r, &mut s);
        }
        for (ai, path, att) in &p.atts {
            let a = &m.attachments[*ai];
            let name = att_name(if a.title.trim().is_empty() { path.rsplit('/').next().unwrap_or("attachment") } else { &a.title });
            let r = put_entry(&mut zip, path, conn, sink, NewAtt { note: &note.id, id: att, name: &name, mime: &a.mime }, &mut budget)?;
            count(r, &mut s);
        }
        // Attributes.
        let mut position = 0;
        for a in &m.attributes {
            let name = a.name.trim();
            if name.is_empty() || name.len() > 200 {
                continue;
            }
            let value = a.value.trim();
            match (a.kind.as_str(), name) {
                ("label", "dateNote" | "monthNote" | "yearNote") if !value.is_empty() && value.len() <= 10 && value.bytes().all(|b| b.is_ascii_digit() || b == b'-') => {
                    let taken: bool = conn
                        .query_row("SELECT EXISTS (SELECT 1 FROM notebook_dates d JOIN notes n ON n.id = d.note_id WHERE d.key = ?1 AND n.trashed_at IS NULL)", [value], |r| r.get(0))
                        .map_err(sql)?;
                    if !taken {
                        db::set_date_note(conn, value, &note.id).map_err(|e| format!("{e:?}"))?;
                        if name == "dateNote" {
                            s.day_notes += 1;
                        }
                    }
                }
                ("label", "calendarRoot") if !journal_set => {
                    db::set_meta(conn, db::JOURNAL_KEY, &note.id).map_err(|e| format!("{e:?}"))?;
                    journal_set = true;
                }
                ("label", "excludeFromLlm") => {
                    db::update(conn, &note.id, &db::NoteChange { hidden: Some(true), by: "import".into(), ..Default::default() }, now).map_err(|e| format!("{e:?}"))?;
                }
                _ => {}
            }
            let system = SYSTEM_LABELS.contains(&name) || name.contains(':');
            if a.kind == "label" && value.is_empty() && !system && name.chars().count() <= 64 {
                let tag = match tag_cache.get(name) {
                    Some(t) => t.clone(),
                    None => {
                        let (t, _) = crate::db::tags::ensure_tag_named(conn, name, "#9e9e9e")?;
                        tag_cache.insert(name.to_string(), t.id.clone());
                        t.id
                    }
                };
                db::set_tag(conn, &note.id, &tag, true).map_err(|e| format!("{e:?}"))?;
                s.tags += 1;
                continue;
            }
            let kind = if a.kind == "relation" { "relation" } else { "label" };
            // A relation names a note: the one it became, when it came along.
            let value = if kind == "relation" { notes_by_tid.get(value).cloned().unwrap_or_else(|| value.to_string()) } else { value.chars().take(4000).collect() };
            db::add_attribute(conn, &note.id, &db::Attribute { kind: kind.to_string(), name: name.to_string(), value }, position).map_err(|e| format!("{e:?}"))?;
            position += 1;
            s.attributes += 1;
        }
        if i % 25 == 0 {
            progress(i + 1, total);
        }
    }
    // Clones: a second place for a note that came along.
    for (tid, new_parent, prefix) in &clones {
        match notes_by_tid.get(tid) {
            Some(n) => match db::clone_to(conn, n, new_parent.as_deref(), None, prefix.as_deref()) {
                Ok(_) => s.clones += 1,
                Err(_) => s.skipped += 1,
            },
            None => s.skipped += 1,
        }
    }
    progress(total, total);
    Ok((s, root))
}

/// The type an attachment is stored with: Trilium's own (`image/jpg` is its
/// name for JPEG, which nothing else understands), or a picture's real type
/// by its first bytes, else a guess from the name. Pictures are shown in the
/// note only with their right type.
fn attachment_mime(given: &str, name: &str, data: &[u8]) -> String {
    let given = given.trim();
    let sniffed = if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if data.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if data.len() >= 12 && &data[..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    };
    match sniffed {
        Some(t) if given.is_empty() || given.starts_with("image/") || given == "application/octet-stream" => t.to_string(),
        _ if given.eq_ignore_ascii_case("image/jpg") => "image/jpeg".to_string(),
        _ if given.is_empty() => mime_guess::from_path(name).first_or_octet_stream().to_string(),
        _ => given.to_string(),
    }
}

/// Source as a fenced code block in `lang`, byte for byte (only a final
/// line break is dropped; the fence is longer than any backtick run in it).
fn fenced(lang: &str, data: &Option<Vec<u8>>) -> String {
    let src = data.as_deref().map(|d| String::from_utf8_lossy(d).into_owned()).unwrap_or_default();
    let src = src.strip_suffix('\n').unwrap_or(&src);
    let src = src.strip_suffix('\r').unwrap_or(src);
    let run = src.split('\n').map(|l| l.trim_start().bytes().take_while(|b| *b == b'`').count()).max().unwrap_or(0);
    let fence = "`".repeat(run.max(2) + 1);
    format!("{fence}{lang}\n{src}\n{fence}\n")
}

/// How a Trilium type is named in the note's line.
fn type_label(kind: &str) -> String {
    match kind {
        "canvas" => "Canvas".into(),
        "mindMap" => "Mind map".into(),
        "relationMap" => "Relation map".into(),
        "noteMap" => "Note map".into(),
        "geoMap" => "Geo map".into(),
        "webView" => "Web view".into(),
        "render" => "Render note".into(),
        "book" => "Collection".into(),
        "search" => "Saved search".into(),
        "spreadsheet" => "Spreadsheet".into(),
        other => format!("A {other} note"),
    }
}

/// The attachment name of an unrendered note's content: `<title>.excalidraw`
/// for a canvas, `<title>.mindmap.json` for a mind map, else the title with
/// the data file's extension.
fn kept_name(kind: &str, title: &str, data_path: Option<&str>) -> String {
    let base = super::export::file_name(title);
    match kind {
        "canvas" => format!("{base}.excalidraw"),
        "mindMap" => format!("{base}.mindmap.json"),
        "relationMap" => format!("{base}.relationmap.json"),
        "geoMap" => format!("{base}.geomap.json"),
        _ => format!("{base}.{}", ext_of(data_path.unwrap_or("x.dat"))),
    }
}

#[cfg(test)]
mod tests {
    use super::attachment_mime;

    #[test]
    fn attachment_types_are_ones_a_browser_shows() {
        let jpeg = [0xFF, 0xD8, 0xFF, 0xE0, 0, 0x10];
        assert_eq!(attachment_mime("image/jpg", "photo.png", &jpeg), "image/jpeg", "Trilium's image/jpg, by the bytes");
        assert_eq!(attachment_mime("image/jpg", "photo.jpg", b"not a picture"), "image/jpeg");
        assert_eq!(attachment_mime("image/png", "x.png", &jpeg), "image/jpeg", "a picture's real type");
        assert_eq!(attachment_mime("", "x", b"\x89PNG\r\n\x1a\nrest"), "image/png");
        assert_eq!(attachment_mime("image/svg+xml", "x.svg", b"<svg/>"), "image/svg+xml");
        assert_eq!(attachment_mime("application/pdf", "x.pdf", &jpeg), "application/pdf", "not a picture: as given");
        assert_eq!(attachment_mime("", "notes.txt", b"hi"), "text/plain");
    }
}
