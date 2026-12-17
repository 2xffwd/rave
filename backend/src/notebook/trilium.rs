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
/// Largest `!!!meta.json` read.
const MAX_META: u64 = 64 * 1024 * 1024;
/// Largest note body read from the zip (HTML before conversion).
const MAX_NOTE_DATA: u64 = 16 * 1024 * 1024;
/// Most notes (and clones) one import brings.
pub const MAX_NOTES: usize = 200_000;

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

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MetaFile {
    #[serde(deserialize_with = "nullable")]
    pub files: Vec<NoteMeta>,
}

#[derive(Debug, Default, Clone, Deserialize)]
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
    #[serde(deserialize_with = "nullable")]
    pub attributes: Vec<AttrMeta>,
    #[serde(deserialize_with = "nullable")]
    pub attachments: Vec<AttachMeta>,
    #[serde(deserialize_with = "nullable")]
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

/// A new job, unless one is running (`None`).
pub fn create_job(conn: &Connection, name: &str, parent: Option<&str>, now: i64) -> Result<Option<i64>, String> {
    let busy: bool = conn.query_row("SELECT EXISTS (SELECT 1 FROM notebook_imports WHERE state = 'running')", [], |r| r.get(0)).map_err(sql)?;
    if busy {
        return Ok(None);
    }
    conn.execute(
        "INSERT INTO notebook_imports (kind, state, archive_name, parent_id, created_at, updated_at) VALUES ('trilium', 'running', ?1, ?2, ?3, ?3)",
        params![name, parent, now],
    )
    .map_err(sql)?;
    Ok(Some(conn.last_insert_rowid()))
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

/// Run job `id` in the background; the archive is removed when it ends.
pub fn spawn(env: Env, user: String, id: i64, parent: Option<String>) {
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
    /// Store `data` as attachment `att_id` of `note`. `Ok(false)`: not
    /// stored (over the quota, too large).
    fn put(&self, conn: &Connection, note: &str, att_id: &str, name: &str, mime: &str, data: Vec<u8>) -> Result<bool, String>;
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

    fn put(&self, conn: &Connection, note: &str, att_id: &str, name: &str, mime: &str, data: Vec<u8>) -> Result<bool, String> {
        let Some(store) = self.store else { return Ok(false) };
        if data.len() as u64 > self.max_file {
            return Ok(false);
        }
        let _held = self.lock.blocking_lock();
        let sha = place_blob(store, &data).map_err(|e| format!("Could not store an attachment: {e}"))?;
        match db::add_attachment(conn, db::NewAttachment { note, id: Some(att_id), name, mime, sha256: &sha, size: data.len() as u64, by: "import" }, self.quota, super::now()) {
            Ok(_) => Ok(true),
            Err(NotebookError::OverQuota) => Ok(false),
            Err(e) => Err(format!("{e:?}")),
        }
    }
}

/// Write `data` as a blob of the store (when not there already); its sha256.
pub fn place_blob(store: &crate::files::store::Store, data: &[u8]) -> std::io::Result<String> {
    use sha2::Digest;
    let sha: String = sha2::Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect();
    let target = store.blob_path(&sha);
    if target.is_file() {
        return Ok(sha);
    }
    let tmp = store.root().join("tmp");
    std::fs::create_dir_all(&tmp)?;
    let part = tmp.join(uuid::Uuid::new_v4().to_string());
    std::fs::write(&part, data)?;
    if let Some(dir) = target.parent() {
        std::fs::create_dir_all(dir)?;
    }
    if let Err(e) = std::fs::rename(&part, &target) {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    Ok(sha)
}

// ---------------------------------------------------------------------------
// The import
// ---------------------------------------------------------------------------

/// One note (not a clone) planned.
struct Plan {
    meta: NoteMeta,
    /// Its folder in the zip (where its data file and its children's folder are).
    dir: String,
    new_id: String,
    parent: Option<String>,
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

fn read_entry(zip: &mut zip::ZipArchive<std::fs::File>, name: &str, max: u64) -> Option<Vec<u8>> {
    let f = zip.by_name(name).ok()?;
    if f.size() > max {
        return None;
    }
    let mut out = Vec::new();
    f.take(max + 1).read_to_end(&mut out).ok()?;
    (out.len() as u64 <= max).then_some(out)
}

fn ext_of(name: &str) -> &str {
    name.rsplit_once('.').map(|(_, e)| e).filter(|e| e.len() <= 8).unwrap_or("bin")
}

/// Import the zip at `path` under `parent` (`None`: the top). Returns what
/// it brought and the first note it made.
pub fn import(conn: &Connection, path: &Path, parent: Option<&str>, sink: &dyn Sink, progress: &mut dyn FnMut(usize, usize), now: i64) -> Result<(ImportSummary, Option<String>), String> {
    let file = std::fs::File::open(path).map_err(|e| format!("Could not open the archive: {e}"))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|_| "This is not a zip archive".to_string())?;
    let meta_bytes = read_entry(&mut zip, "!!!meta.json", MAX_META).ok_or("This is not a Trilium export (it has no !!!meta.json)")?;
    let meta: MetaFile = serde_json::from_slice(&meta_bytes).map_err(|e| format!("Trilium's !!!meta.json could not be read: {e}"))?;
    if let Some(p) = parent {
        db::get_live(conn, p).map_err(|_| "The note to import into is not there".to_string())?;
    }

    // Plan: new ids for every note, where each note's files are.
    let mut plans: Vec<Plan> = Vec::new();
    let mut clones: Vec<(String, Option<String>, Option<String>)> = Vec::new(); // (their id, new parent, prefix)
    let mut notes_by_tid: HashMap<String, String> = HashMap::new();
    let mut notes_by_path: HashMap<String, String> = HashMap::new();
    let mut atts_by_path: HashMap<String, String> = HashMap::new();
    let mut atts_by_tid: HashMap<String, String> = HashMap::new();
    let mut stack: Vec<(NoteMeta, String, Option<String>)> = meta.files.iter().rev().map(|m| (m.clone(), String::new(), parent.map(str::to_string))).collect();
    // Children in their order.
    fn ordered(children: &[NoteMeta]) -> Vec<NoteMeta> {
        let mut c = children.to_vec();
        c.sort_by(|a, b| a.note_position.partial_cmp(&b.note_position).unwrap_or(std::cmp::Ordering::Equal));
        c
    }
    while let Some((m, dir, new_parent)) = stack.pop() {
        if plans.len() + clones.len() >= MAX_NOTES {
            return Err(format!("The export has more than {MAX_NOTES} notes"));
        }
        if m.no_import {
            continue;
        }
        if m.is_clone {
            clones.push((m.note_id.clone(), new_parent, m.prefix.clone()));
            continue;
        }
        let new_id = super::new_id();
        if !m.note_id.is_empty() {
            notes_by_tid.insert(m.note_id.clone(), new_id.clone());
        }
        if let Some(f) = &m.data_file_name
            && let Some(p) = norm(&join(&dir, f))
        {
            notes_by_path.insert(p.clone(), new_id.clone());
            // An image or a file note's data is its attachment.
            if matches!(m.kind.as_str(), "image" | "file") {
                let a = super::new_id();
                atts_by_path.insert(p, a.clone());
                atts_by_tid.insert(format!("note:{new_id}"), a);
            }
        }
        for a in &m.attachments {
            let id = super::new_id();
            if let Some(f) = &a.data_file_name
                && let Some(p) = norm(&join(&dir, f))
            {
                atts_by_path.insert(p, id.clone());
            }
            if !a.attachment_id.is_empty() {
                atts_by_tid.insert(a.attachment_id.clone(), id);
            }
        }
        let child_dir = m.dir_file_name.as_deref().and_then(|d| norm(&join(&dir, d))).unwrap_or_else(|| dir.clone());
        for c in ordered(&m.children).into_iter().rev() {
            stack.push((c, child_dir.clone(), Some(new_id.clone())));
        }
        plans.push(Plan { meta: without_children(&m), dir, new_id, parent: new_parent });
    }
    let total = plans.len() + clones.len();
    progress(0, total);

    let mut s = ImportSummary::default();
    let mut root = None;
    let mut made: Vec<String> = Vec::new();
    let mut tag_cache: HashMap<String, String> = HashMap::new();
    let mut journal_set = db::journal_root_id(conn).map_err(|e| format!("{e:?}"))?.is_some();
    for (i, p) in plans.iter().enumerate() {
        let m = &p.meta;
        let data_path = m.data_file_name.as_deref().and_then(|f| norm(&join(&p.dir, f)));
        let data = data_path.as_deref().and_then(|d| read_entry(&mut zip, d, MAX_NOTE_DATA.max(sink.max())));
        let title = if m.title.trim().is_empty() { "Untitled".to_string() } else { m.title.chars().take(super::MAX_TITLE).collect() };
        let mut kind = "text";
        let mut lang = None;
        let mut original_html: Option<String> = None;
        let mut file_att: Option<(String, Vec<u8>)> = None;
        let body = match m.kind.as_str() {
            "text" | "" => match &data {
                Some(d) if d.len() as u64 <= MAX_NOTE_DATA => {
                    let text = String::from_utf8_lossy(d).into_owned();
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
                Some(_) => {
                    s.skipped += 1;
                    String::new()
                }
                None => String::new(),
            },
            // A Mermaid diagram (its own type, or a code note of that
            // language): a mermaid block in a text note, kept verbatim.
            "mermaid" => fenced("mermaid", &data),
            "code" if lang_of(&m.mime).as_deref() == Some("mermaid") => fenced("mermaid", &data),
            "code" => {
                kind = "code";
                lang = lang_of(&m.mime);
                data.as_deref().map(|d| String::from_utf8_lossy(d).into_owned()).unwrap_or_default()
            }
            "image" | "file" => match (data, data_path.as_ref().and_then(|d| atts_by_path.get(d))) {
                (Some(d), Some(att)) => {
                    let name = data_path.as_deref().and_then(|d| d.rsplit('/').next()).unwrap_or(&title).to_string();
                    let line = if m.kind == "image" { format!("![{}](attachment:{att})\n", title.replace(['[', ']'], "")) } else { format!("[{}](attachment:{att})\n", name.replace(['[', ']'], "")) };
                    file_att = Some((name, d));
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
                match data.filter(|d| !d.is_empty()) {
                    Some(d) => {
                        let att = super::new_id();
                        let name = kept_name(other, &title, data_path.as_deref());
                        file_att = Some((name.clone(), d));
                        atts_by_path.insert(format!("unsupported:{}", p.new_id), att.clone());
                        format!("{label} from Trilium — opens in a later version: [{}](attachment:{att})\n", name.replace(['[', ']'], ""))
                    }
                    None => format!("{label} from Trilium — opens in a later version.\n"),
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
            // A body over the limit: the note without it.
            Err(NotebookError::TooLarge) => {
                s.skipped += 1;
                db::create(conn, &NewNote { body: String::new(), ..new }, now).map_err(|e| format!("{e:?}"))?
            }
            Err(e) => return Err(format!("{e:?}")),
        };
        made.push(note.id.clone());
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
        if let Some((name, d)) = file_att {
            let att = data_path.as_ref().and_then(|d| atts_by_path.get(d)).or_else(|| atts_by_path.get(&format!("unsupported:{}", p.new_id))).cloned();
            if let Some(att) = att {
                let mime = attachment_mime(&m.mime, &name, &d);
                if sink.put(conn, &note.id, &att, &name, &mime, d)? {
                    s.attachments += 1;
                } else {
                    s.over_quota += 1;
                }
            }
        }
        for a in &m.attachments {
            let Some(path) = a.data_file_name.as_deref().and_then(|f| norm(&join(&p.dir, f))) else { continue };
            let Some(att) = atts_by_path.get(&path) else { continue };
            let Some(d) = read_entry(&mut zip, &path, sink.max()) else {
                s.skipped += 1;
                continue;
            };
            let name = if a.title.trim().is_empty() { path.rsplit('/').next().unwrap_or("attachment").to_string() } else { a.title.clone() };
            let mime = attachment_mime(&a.mime, &name, &d);
            if sink.put(conn, &note.id, att, &name, &mime, d)? {
                s.attachments += 1;
            } else {
                s.over_quota += 1;
            }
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

/// A note's meta without its children (planned apart).
fn without_children(m: &NoteMeta) -> NoteMeta {
    NoteMeta { children: Vec::new(), ..m.clone() }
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
