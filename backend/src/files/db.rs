//! Files in the user's database (`files`, `file_versions`, `file_blobs`,
//! `file_tags`, migration V148). Every change is one transaction; the blob
//! bytes are placed before (see `super::store`) and removed after.

use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension, params};

use super::names::{self, NameError};
use crate::db::tags::MessageTag;

pub const KIND_FILE: &str = "file";
pub const KIND_FOLDER: &str = "folder";

/// What can go wrong with a change; the routes turn it into a status.
#[derive(Debug)]
pub enum FilesError {
    NotFound,
    BadName(NameError),
    /// A live item of that name is in the folder already.
    Exists(String),
    NotAFolder,
    /// A folder moved into itself or below it.
    Cycle,
    /// In the trash: restore it first.
    Trashed,
    /// Restore only what was put in the trash (not something inside it).
    NotInTrash,
    OverQuota,
    TooLarge,
    Db(String),
}

impl From<rusqlite::Error> for FilesError {
    fn from(e: rusqlite::Error) -> Self {
        FilesError::Db(e.to_string())
    }
}

impl From<NameError> for FilesError {
    fn from(e: NameError) -> Self {
        FilesError::BadName(e)
    }
}

pub type R<T> = Result<T, FilesError>;

/// One row of `files`.
#[derive(Debug, Clone, PartialEq)]
pub struct FileRow {
    pub id: i64,
    pub parent_id: Option<i64>,
    pub name: String,
    pub kind: String,
    pub size: i64,
    pub mime: String,
    pub current_version_id: Option<i64>,
    pub created_at: i64,
    pub modified_at: i64,
    pub trashed_at: Option<i64>,
    pub trashed_by: Option<i64>,
    pub source: String,
    pub etag: String,
}

impl FileRow {
    pub fn is_folder(&self) -> bool {
        self.kind == KIND_FOLDER
    }
}

const COLS: &str =
    "id, parent_id, name, kind, size, mime, current_version_id, created_at, modified_at, trashed_at, trashed_by, source, etag";

fn row(r: &rusqlite::Row) -> rusqlite::Result<FileRow> {
    Ok(FileRow {
        id: r.get(0)?,
        parent_id: r.get(1)?,
        name: r.get(2)?,
        kind: r.get(3)?,
        size: r.get(4)?,
        mime: r.get(5)?,
        current_version_id: r.get(6)?,
        created_at: r.get(7)?,
        modified_at: r.get(8)?,
        trashed_at: r.get(9)?,
        trashed_by: r.get(10)?,
        source: r.get(11)?,
        etag: r.get(12)?,
    })
}

/// One row of `file_versions`.
#[derive(Debug, Clone, PartialEq)]
pub struct VersionRow {
    pub id: i64,
    pub file_id: i64,
    pub sha256: String,
    pub size: i64,
    pub created_at: i64,
    pub created_by: String,
    pub note: Option<String>,
    pub pinned: bool,
    pub conflict: bool,
    pub base_version_id: Option<i64>,
}

const VCOLS: &str = "id, file_id, sha256, size, created_at, created_by, note, pinned, conflict, base_version_id";

fn vrow(r: &rusqlite::Row) -> rusqlite::Result<VersionRow> {
    Ok(VersionRow {
        id: r.get(0)?,
        file_id: r.get(1)?,
        sha256: r.get(2)?,
        size: r.get(3)?,
        created_at: r.get(4)?,
        created_by: r.get(5)?,
        note: r.get(6)?,
        pinned: r.get(7)?,
        conflict: r.get(8)?,
        base_version_id: r.get(9)?,
    })
}

/// The entity tag of a file whose current version is `version_id`.
pub fn etag_for(version_id: i64, sha256: &str) -> String {
    format!("{version_id}-{}", sha256.get(..16).unwrap_or(sha256))
}

// ---------------------------------------------------------------------------
// Reading
// ---------------------------------------------------------------------------

pub fn get(conn: &Connection, id: i64) -> R<FileRow> {
    conn.query_row(&format!("SELECT {COLS} FROM files WHERE id = ?1"), [id], row)
        .optional()?
        .ok_or(FilesError::NotFound)
}

/// A file or folder not in the trash.
pub fn get_live(conn: &Connection, id: i64) -> R<FileRow> {
    let f = get(conn, id)?;
    if f.trashed_at.is_some() {
        return Err(FilesError::Trashed);
    }
    Ok(f)
}

/// Check a folder to put things in: `None` is the top of My files.
pub fn live_folder(conn: &Connection, id: Option<i64>) -> R<Option<i64>> {
    let Some(id) = id else { return Ok(None) };
    let f = get_live(conn, id)?;
    if !f.is_folder() {
        return Err(FilesError::NotAFolder);
    }
    Ok(Some(id))
}

/// The live item named like `name` (whatever its case) in `parent`.
pub fn child_named(conn: &Connection, parent: Option<i64>, name: &str) -> R<Option<FileRow>> {
    Ok(conn
        .query_row(
            &format!("SELECT {COLS} FROM files WHERE COALESCE(parent_id, 0) = ?1 AND name_key = ?2 AND trashed_at IS NULL"),
            params![parent.unwrap_or(0), names::name_key(name)],
            row,
        )
        .optional()?)
}

/// How a folder's items are sorted (folders always first).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sort {
    Name,
    Modified,
    Size,
    Type,
}

impl Sort {
    pub fn parse(s: Option<&str>) -> Option<Self> {
        match s.unwrap_or("name") {
            "name" => Some(Sort::Name),
            "modified" => Some(Sort::Modified),
            "size" => Some(Sort::Size),
            "type" => Some(Sort::Type),
            _ => None,
        }
    }

    fn sql(self) -> &'static str {
        match self {
            Sort::Name => "name_key",
            Sort::Modified => "modified_at",
            Sort::Size => "size",
            Sort::Type => "mime",
        }
    }
}

/// A folder's live items (a page) and how many there are.
pub fn list_children(conn: &Connection, parent: Option<i64>, sort: Sort, desc: bool, offset: u32, limit: u32) -> R<(Vec<FileRow>, i64)> {
    let order = if desc { "DESC" } else { "ASC" };
    let sql = format!(
        "SELECT {COLS} FROM files WHERE COALESCE(parent_id, 0) = ?1 AND trashed_at IS NULL
         ORDER BY kind = 'file', {} {order}, name_key {order}, id LIMIT ?2 OFFSET ?3",
        sort.sql()
    );
    let mut stmt = conn.prepare(&sql)?;
    let items = stmt
        .query_map(params![parent.unwrap_or(0), limit, offset], row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let total = conn.query_row(
        "SELECT COUNT(*) FROM files WHERE COALESCE(parent_id, 0) = ?1 AND trashed_at IS NULL",
        [parent.unwrap_or(0)],
        |r| r.get(0),
    )?;
    Ok((items, total))
}

/// The folders from the top down to `id` (itself included).
pub fn path_of(conn: &Connection, id: i64) -> R<Vec<FileRow>> {
    let mut out = Vec::new();
    let mut next = Some(id);
    while let Some(id) = next {
        // A loop cannot be made through the API; stop anyway.
        if out.len() > 4096 {
            return Err(FilesError::Db("folder loop".into()));
        }
        let f = get(conn, id)?;
        next = f.parent_id;
        out.push(f);
    }
    out.reverse();
    Ok(out)
}

/// What the trash shows: the items the user put there, newest first.
pub fn list_trash(conn: &Connection) -> R<Vec<FileRow>> {
    let mut stmt = conn.prepare(&format!("SELECT {COLS} FROM files WHERE trashed_by = id ORDER BY trashed_at DESC, id DESC"))?;
    let rows = stmt.query_map([], row)?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// Every file and folder (the search and the export walk them).
pub fn all(conn: &Connection) -> R<Vec<FileRow>> {
    let mut stmt = conn.prepare(&format!("SELECT {COLS} FROM files ORDER BY id"))?;
    let rows = stmt.query_map([], row)?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub fn versions(conn: &Connection, file_id: i64) -> R<Vec<VersionRow>> {
    let mut stmt = conn.prepare(&format!("SELECT {VCOLS} FROM file_versions WHERE file_id = ?1 ORDER BY id DESC"))?;
    let rows = stmt.query_map([file_id], vrow)?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub fn version(conn: &Connection, file_id: i64, version_id: i64) -> R<VersionRow> {
    conn.query_row(&format!("SELECT {VCOLS} FROM file_versions WHERE file_id = ?1 AND id = ?2"), [file_id, version_id], vrow)
        .optional()?
        .ok_or(FilesError::NotFound)
}

/// The tags of these files.
pub fn tags_of(conn: &Connection, ids: &[i64]) -> R<HashMap<i64, Vec<MessageTag>>> {
    let mut out: HashMap<i64, Vec<MessageTag>> = HashMap::new();
    if ids.is_empty() {
        return Ok(out);
    }
    let mut stmt = conn.prepare(
        "SELECT ft.file_id, t.id, t.name, t.color, COALESCE(t.keyword, '') FROM file_tags ft JOIN tags t ON t.id = ft.tag_id
         WHERE ft.file_id = ?1 ORDER BY lower(t.name)",
    )?;
    for id in ids {
        let tags = stmt
            .query_map([id], |r| Ok(MessageTag { id: r.get(1)?, name: r.get(2)?, color: r.get(3)?, keyword: r.get(4)? }))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if !tags.is_empty() {
            out.insert(*id, tags);
        }
    }
    Ok(out)
}

/// The tags of every file (the search).
pub fn all_tags(conn: &Connection) -> R<HashMap<i64, Vec<MessageTag>>> {
    let mut stmt = conn.prepare(
        "SELECT ft.file_id, t.id, t.name, t.color, COALESCE(t.keyword, '') FROM file_tags ft JOIN tags t ON t.id = ft.tag_id ORDER BY lower(t.name)",
    )?;
    let mut out: HashMap<i64, Vec<MessageTag>> = HashMap::new();
    let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, MessageTag { id: r.get(1)?, name: r.get(2)?, color: r.get(3)?, keyword: r.get(4)? })))?;
    for row in rows {
        let (id, tag) = row?;
        out.entry(id).or_default().push(tag);
    }
    Ok(out)
}

/// Storage use.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Usage {
    /// Bytes of all blobs (every version, the trash too; shared bytes once).
    pub used: u64,
    pub files: u64,
    pub folders: u64,
    pub versions: u64,
    /// Bytes only the trash keeps (gone when it is emptied); the notebook's
    /// attachments are in `used`, never here.
    pub trash: u64,
}

pub fn usage(conn: &Connection) -> R<Usage> {
    let used: i64 = conn.query_row("SELECT COALESCE(SUM(size), 0) FROM file_blobs", [], |r| r.get(0))?;
    let (files, folders): (i64, i64) = conn.query_row(
        "SELECT COALESCE(SUM(kind = 'file'), 0), COALESCE(SUM(kind = 'folder'), 0) FROM files WHERE trashed_at IS NULL",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let versions: i64 = conn.query_row("SELECT COUNT(*) FROM file_versions", [], |r| r.get(0))?;
    let trash: i64 = conn.query_row(
        "SELECT COALESCE(SUM(b.size), 0) FROM file_blobs b WHERE NOT EXISTS (
             SELECT 1 FROM file_versions v JOIN files f ON f.id = v.file_id WHERE v.sha256 = b.sha256 AND f.trashed_at IS NULL)
         AND NOT EXISTS (SELECT 1 FROM note_attachments a WHERE a.sha256 = b.sha256)",
        [],
        |r| r.get(0),
    )?;
    Ok(Usage { used: used as u64, files: files as u64, folders: folders as u64, versions: versions as u64, trash: trash as u64 })
}

/// The blobs the rows know (the orphan sweep).
pub fn blob_shas(conn: &Connection) -> R<HashSet<String>> {
    let mut stmt = conn.prepare("SELECT sha256 FROM file_blobs")?;
    let rows = stmt.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<HashSet<String>>>()?;
    Ok(rows)
}

/// Every live file (not in the trash) with its current version's content:
/// what the Files search index holds (`crate::search::files`).
pub fn live_contents(conn: &Connection) -> R<Vec<crate::search::files::LiveFile>> {
    let mut stmt = conn.prepare(
        "SELECT f.id, f.name, f.mime, v.sha256, v.size FROM files f JOIN file_versions v ON v.id = f.current_version_id
         WHERE f.kind = 'file' AND f.trashed_at IS NULL ORDER BY f.id",
    )?;
    let rows = stmt
        .query_map([], |r| {
            Ok(crate::search::files::LiveFile { id: r.get(0)?, name: r.get(1)?, mime: r.get(2)?, sha: r.get(3)?, size: r.get(4)? })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

// ---------------------------------------------------------------------------
// Folders
// ---------------------------------------------------------------------------

fn insert_item(conn: &Connection, parent: Option<i64>, name: &str, kind: &str, source: &str, now: i64) -> R<FileRow> {
    if let Some(existing) = child_named(conn, parent, name)? {
        return Err(FilesError::Exists(existing.name));
    }
    let result = conn.execute(
        "INSERT INTO files (parent_id, name, name_key, kind, created_at, modified_at, source) VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6)",
        params![parent, name, names::name_key(name), kind, now, source],
    );
    match result {
        Ok(_) => get(conn, conn.last_insert_rowid()),
        Err(rusqlite::Error::SqliteFailure(e, _)) if e.code == rusqlite::ErrorCode::ConstraintViolation => {
            Err(FilesError::Exists(name.to_string()))
        }
        Err(e) => Err(e.into()),
    }
}

/// A new folder `name` in `parent`.
/// Folder levels My files may have: deeper trees cannot be made, by
/// uploads, new folders or moves (each folder's path is walked to list it).
pub const MAX_TREE_DEPTH: usize = 128;

/// Levels from the top down to `id` (itself included; 0 for the top).
fn depth(conn: &Connection, id: Option<i64>) -> R<usize> {
    match id {
        Some(id) => Ok(path_of(conn, id)?.len()),
        None => Ok(0),
    }
}

/// Folder levels of `id` and below (1 for a folder without folders in it).
fn height(conn: &Connection, id: i64) -> R<usize> {
    let h: i64 = conn.query_row(
        &format!(
            "WITH RECURSIVE sub(id, d) AS (SELECT ?1, 1 UNION ALL SELECT f.id, sub.d + 1 FROM files f JOIN sub ON f.parent_id = sub.id
             WHERE f.kind = '{KIND_FOLDER}' AND sub.d <= {MAX_TREE_DEPTH}) SELECT MAX(d) FROM sub"
        ),
        [id],
        |r| r.get(0),
    )?;
    Ok(h as usize)
}

fn too_deep() -> FilesError {
    FilesError::BadName(NameError::BadPath)
}

pub fn create_folder(conn: &Connection, parent: Option<i64>, name: &str, now: i64) -> R<FileRow> {
    let name = names::clean_name(name)?;
    tx(conn, |c| {
        let parent = live_folder(c, parent)?;
        if depth(c, parent)? >= MAX_TREE_DEPTH {
            return Err(too_deep());
        }
        insert_item(c, parent, &name, KIND_FOLDER, "upload", now)
    })
}

/// Run `f` in one write transaction (or the caller's).
pub fn tx<T>(conn: &Connection, f: impl FnOnce(&Connection) -> R<T>) -> R<T> {
    if !conn.is_autocommit() {
        return f(conn);
    }
    let tx = crate::db::write_tx(conn)?;
    let out = f(&tx)?;
    tx.commit()?;
    Ok(out)
}

/// The folders `levels` below `parent`, found (whatever the case) or made.
/// Returns the last one and the ids of those made. An existing file where a
/// folder should be is an error.
pub fn ensure_folders(conn: &Connection, parent: Option<i64>, levels: &[String], now: i64) -> R<(Option<i64>, Vec<i64>)> {
    let mut at = live_folder(conn, parent)?;
    if !levels.is_empty() && depth(conn, at)? + levels.len() > MAX_TREE_DEPTH {
        return Err(too_deep());
    }
    let mut made = Vec::new();
    for level in levels {
        let name = names::clean_name(level)?;
        at = Some(match child_named(conn, at, &name)? {
            Some(f) if f.is_folder() => f.id,
            Some(f) => return Err(FilesError::Exists(f.name)),
            None => {
                let f = insert_item(conn, at, &name, KIND_FOLDER, "upload", now)?;
                made.push(f.id);
                f.id
            }
        });
    }
    Ok((at, made))
}

/// `name`, or `name (2)`, `name (3)`, ... whichever is free in `parent`.
pub fn free_name(conn: &Connection, parent: Option<i64>, name: &str) -> R<String> {
    if child_named(conn, parent, name)?.is_none() {
        return Ok(name.to_string());
    }
    for n in 2..10_000 {
        // A name near the length limit gets a shorter stem, not no number.
        let Some(candidate) = names::numbered_within(name, n, names::MAX_NAME_BYTES) else { break };
        if child_named(conn, parent, &candidate)?.is_none() {
            return Ok(candidate);
        }
    }
    Err(FilesError::Exists(name.to_string()))
}

// ---------------------------------------------------------------------------
// Content
// ---------------------------------------------------------------------------

/// Bytes placed in the blob store, to record.
#[derive(Debug, Clone)]
pub struct NewContent {
    pub sha256: String,
    pub size: u64,
    pub mime: String,
    /// `web`, `android`, `mcp:<token>`, `webdav`, `import`.
    pub created_by: String,
    pub note: Option<String>,
    /// For a new file, where it came from: `upload`, `editor`, `import`,
    /// `attachment:<folder>/<uid>/<part>` (not used for a version).
    pub source: String,
}

/// What an upload does when the folder has an item of that name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnExisting {
    /// Keep both: the new one gets a numbered name.
    Rename,
    /// The new bytes become a new version of the existing file.
    Version,
    /// Refuse (409).
    Fail,
}

impl OnExisting {
    pub fn parse(s: Option<&str>) -> Option<Self> {
        match s.unwrap_or("rename") {
            "rename" => Some(OnExisting::Rename),
            "version" => Some(OnExisting::Version),
            "fail" => Some(OnExisting::Fail),
            _ => None,
        }
    }
}

/// Record a use of the blob, checking the quota when it is new.
pub(crate) fn use_blob(conn: &Connection, sha256: &str, size: u64, quota: Option<u64>, now: i64) -> R<()> {
    let known = conn.execute("UPDATE file_blobs SET refcount = refcount + 1 WHERE sha256 = ?1", [sha256])? > 0;
    if known {
        return Ok(());
    }
    if let Some(quota) = quota {
        let used: i64 = conn.query_row("SELECT COALESCE(SUM(size), 0) FROM file_blobs", [], |r| r.get(0))?;
        if used as u64 + size > quota {
            return Err(FilesError::OverQuota);
        }
    }
    conn.execute(
        "INSERT INTO file_blobs (sha256, size, refcount, created_at) VALUES (?1, ?2, 1, ?3)",
        params![sha256, size as i64, now],
    )?;
    Ok(())
}

/// Drop one use of each blob (one entry per version removed). Returns the
/// blobs no version uses any more (their rows are gone; remove the files).
pub(crate) fn release(conn: &Connection, shas: &[String]) -> R<Vec<String>> {
    let mut gone = Vec::new();
    for sha in shas {
        conn.execute("UPDATE file_blobs SET refcount = refcount - 1 WHERE sha256 = ?1", [sha])?;
        let left: Option<i64> = conn.query_row("SELECT refcount FROM file_blobs WHERE sha256 = ?1", [sha], |r| r.get(0)).optional()?;
        if left.is_some_and(|n| n <= 0) {
            conn.execute("DELETE FROM file_blobs WHERE sha256 = ?1", [sha])?;
            gone.push(sha.clone());
        }
    }
    Ok(gone)
}

fn insert_version(conn: &Connection, file_id: i64, c: &NewContent, base: Option<i64>, conflict: bool, now: i64) -> R<i64> {
    conn.execute(
        "INSERT INTO file_versions (file_id, sha256, size, created_at, created_by, note, conflict, base_version_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![file_id, c.sha256, c.size as i64, now, c.created_by, c.note, conflict, base],
    )?;
    Ok(conn.last_insert_rowid())
}

fn make_current(conn: &Connection, file_id: i64, version_id: i64, c: &NewContent, now: i64) -> R<()> {
    conn.execute(
        "UPDATE files SET current_version_id = ?2, size = ?3, mime = ?4, modified_at = ?5, etag = ?6 WHERE id = ?1",
        params![file_id, version_id, c.size as i64, c.mime, now, etag_for(version_id, &c.sha256)],
    )?;
    Ok(())
}

/// A new file `name` in `parent` with this content, or (`OnExisting`) a
/// new version of the one there. Returns the file and whether it is new.
pub fn add_file(
    conn: &Connection,
    parent: Option<i64>,
    name: &str,
    content: &NewContent,
    on_existing: OnExisting,
    quota: Option<u64>,
    now: i64,
) -> R<(FileRow, bool)> {
    let name = names::clean_name(name)?;
    tx(conn, |c| {
        let parent = live_folder(c, parent)?;
        let name = match (child_named(c, parent, &name)?, on_existing) {
            (None, _) => name.clone(),
            (Some(existing), OnExisting::Version) if !existing.is_folder() => {
                let (f, _) = add_version(c, existing.id, content, existing.current_version_id, false, quota, now)?;
                return Ok((f, false));
            }
            (Some(_), OnExisting::Rename) => free_name(c, parent, &name)?,
            (Some(existing), _) => return Err(FilesError::Exists(existing.name)),
        };
        use_blob(c, &content.sha256, content.size, quota, now)?;
        let f = insert_item(c, parent, &name, KIND_FILE, &content.source, now)?;
        let v = insert_version(c, f.id, content, None, false, now)?;
        make_current(c, f.id, v, content, now)?;
        Ok((get(c, f.id)?, true))
    })
}

/// A new version of a file. `conflict`: based on an older version than the
/// current one, so it is kept but does not become current. Returns the file
/// and the version's id.
pub fn add_version(conn: &Connection, file_id: i64, content: &NewContent, base: Option<i64>, conflict: bool, quota: Option<u64>, now: i64) -> R<(FileRow, i64)> {
    tx(conn, |c| {
        let f = get_live(c, file_id)?;
        if f.is_folder() {
            return Err(FilesError::NotAFolder);
        }
        use_blob(c, &content.sha256, content.size, quota, now)?;
        let v = insert_version(c, file_id, content, base, conflict, now)?;
        if !conflict {
            make_current(c, file_id, v, content, now)?;
        }
        Ok((get(c, file_id)?, v))
    })
}

/// How long after an editor's autosave the next save of the same editing
/// session may take its place instead of adding a version.
pub const AUTOSAVE_REPLACE_SECS: i64 = 10 * 60;

/// An editor's save in place of its own previous autosave (`version_id`,
/// the version the save is based on), so a document edited for hours keeps
/// one version for the session instead of one every 30 seconds, each a full
/// copy against the quota. Only when that version is the current one, an
/// `editor` save younger than [`AUTOSAVE_REPLACE_SECS`], not pinned, not a
/// conflict and no conflict's base. `None`: not replaceable (add a version
/// as usual). Returns the file, the new version and the blobs no version
/// uses any more (remove the files after the commit).
pub fn replace_autosave(conn: &Connection, file_id: i64, version_id: i64, content: &NewContent, quota: Option<u64>, now: i64) -> R<Option<(FileRow, i64, Vec<String>)>> {
    tx(conn, |c| {
        let f = get_live(c, file_id)?;
        if f.is_folder() || f.current_version_id != Some(version_id) {
            return Ok(None);
        }
        let old = version(c, file_id, version_id)?;
        let based_on: bool = c.query_row("SELECT EXISTS (SELECT 1 FROM file_versions WHERE base_version_id = ?1)", [version_id], |r| r.get(0))?;
        if old.created_by != "editor" || old.pinned || old.conflict || based_on || now - old.created_at >= AUTOSAVE_REPLACE_SECS {
            return Ok(None);
        }
        if old.sha256 == content.sha256 {
            return Ok(Some((f, version_id, Vec::new())));
        }
        // The old bytes are freed first, so a save that only replaces them
        // fits the quota as the autosave did.
        c.execute("DELETE FROM file_versions WHERE id = ?1", [version_id])?;
        let gone = release(c, std::slice::from_ref(&old.sha256))?;
        use_blob(c, &content.sha256, content.size, quota, now)?;
        let v = insert_version(c, file_id, content, old.base_version_id, false, now)?;
        make_current(c, file_id, v, content, now)?;
        Ok(Some((get(c, file_id)?, v, gone)))
    })
}

/// How long an empty version a WebDAV client made (Explorer and Finder make
/// the file empty first, then send its bytes) may be replaced by the next
/// WebDAV save instead of staying in the history.
pub const PLACEHOLDER_SECS: i64 = 10 * 60;

/// A WebDAV save in place of the empty placeholder the client made just
/// before ([`PLACEHOLDER_SECS`]): only when the current version is empty,
/// made by `webdav`, not pinned, no conflict and no conflict's base. `None`:
/// add a version as usual. Returns the file and the new version.
pub fn replace_placeholder(conn: &Connection, file_id: i64, content: &NewContent, quota: Option<u64>, now: i64) -> R<Option<(FileRow, i64)>> {
    tx(conn, |c| {
        let f = get_live(c, file_id)?;
        let Some(current) = f.current_version_id.filter(|_| !f.is_folder()) else { return Ok(None) };
        let old = version(c, file_id, current)?;
        let based_on: bool = c.query_row("SELECT EXISTS (SELECT 1 FROM file_versions WHERE base_version_id = ?1)", [current], |r| r.get(0))?;
        if old.size != 0 || old.created_by != "webdav" || old.pinned || old.conflict || based_on || now - old.created_at >= PLACEHOLDER_SECS {
            return Ok(None);
        }
        c.execute("DELETE FROM file_versions WHERE id = ?1", [current])?;
        // The empty blob's file, when no one uses it any more, goes with the
        // next sweep of blobs no row knows.
        release(c, std::slice::from_ref(&old.sha256))?;
        use_blob(c, &content.sha256, content.size, quota, now)?;
        let v = insert_version(c, file_id, content, old.base_version_id, false, now)?;
        make_current(c, file_id, v, content, now)?;
        Ok(Some((get(c, file_id)?, v)))
    })
}

/// A save that replaces the file's content without keeping any history: for
/// the scratch files desktop clients write next to documents over WebDAV
/// (`.DS_Store`, `._x`, Office's `~$x`), which would otherwise pile up a
/// version per write against the quota. Only when every version of the file
/// was made by `created_by` and none is pinned, a conflict or a conflict's
/// base. `None`: add a version as usual. Returns the file, the new version
/// and the blobs no version uses any more (remove the files after the
/// commit).
pub fn replace_all_versions(conn: &Connection, file_id: i64, content: &NewContent, created_by: &str, quota: Option<u64>, now: i64) -> R<Option<(FileRow, i64, Vec<String>)>> {
    tx(conn, |c| {
        let f = get_live(c, file_id)?;
        if f.is_folder() {
            return Ok(None);
        }
        let kept: bool = c.query_row(
            "SELECT EXISTS (SELECT 1 FROM file_versions v WHERE v.file_id = ?1 AND (v.created_by != ?2 OR v.pinned OR v.conflict
               OR EXISTS (SELECT 1 FROM file_versions b WHERE b.base_version_id = v.id AND b.conflict)))",
            params![file_id, created_by],
            |r| r.get(0),
        )?;
        if kept {
            return Ok(None);
        }
        let old: Vec<String> = c
            .prepare("SELECT sha256 FROM file_versions WHERE file_id = ?1")?
            .query_map([file_id], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        // The new bytes are counted before the old are let go, so the same
        // bytes saved again never lose their blob.
        use_blob(c, &content.sha256, content.size, quota, now)?;
        c.execute("DELETE FROM file_versions WHERE file_id = ?1", [file_id])?;
        let gone = release(c, &old)?;
        let v = insert_version(c, file_id, content, None, false, now)?;
        make_current(c, file_id, v, content, now)?;
        Ok(Some((get(c, file_id)?, v, gone)))
    })
}

/// Items one copy may make at most (a folder with everything in it).
pub const MAX_COPY_ITEMS: usize = 10_000;

/// A copy of a live file or folder (with what is live in it) as `name` in
/// `parent`: new rows sharing the blobs of the current versions (so a copy
/// costs no quota), no tags, no older versions. Returns the new top item.
pub fn copy_item(conn: &Connection, id: i64, parent: Option<i64>, name: &str, created_by: &str, now: i64) -> R<FileRow> {
    let name = names::clean_name(name)?;
    tx(conn, |c| {
        let src = get_live(c, id)?;
        let target = live_folder(c, parent)?;
        // Not into itself or anything below it.
        let mut up = target;
        while let Some(p) = up {
            if p == id {
                return Err(FilesError::Cycle);
            }
            up = get(c, p)?.parent_id;
        }
        if src.is_folder() && depth(c, target)? + height(c, id)? > MAX_TREE_DEPTH {
            return Err(too_deep());
        }
        let mut made = 0usize;
        copy_into(c, &src, target, &name, created_by, now, &mut made)
    })
}

fn copy_into(c: &Connection, src: &FileRow, parent: Option<i64>, name: &str, created_by: &str, now: i64, made: &mut usize) -> R<FileRow> {
    *made += 1;
    if *made > MAX_COPY_ITEMS {
        return Err(FilesError::TooLarge);
    }
    if src.is_folder() {
        let folder = insert_item(c, parent, name, KIND_FOLDER, "upload", now)?;
        let children = {
            let mut stmt = c.prepare(&format!("SELECT {COLS} FROM files WHERE parent_id = ?1 AND trashed_at IS NULL ORDER BY id"))?;
            stmt.query_map([src.id], row)?.collect::<rusqlite::Result<Vec<_>>>()?
        };
        for child in children {
            copy_into(c, &child, Some(folder.id), &child.name, created_by, now, made)?;
        }
        return Ok(folder);
    }
    let current = src.current_version_id.ok_or(FilesError::NotFound)?;
    let v = version(c, src.id, current)?;
    let content = NewContent {
        sha256: v.sha256,
        size: v.size.max(0) as u64,
        mime: src.mime.clone(),
        created_by: created_by.to_string(),
        note: None,
        source: "upload".into(),
    };
    // The blob is known: no quota to check.
    use_blob(c, &content.sha256, content.size, None, now)?;
    let f = insert_item(c, parent, name, KIND_FILE, &content.source, now)?;
    let v = insert_version(c, f.id, &content, None, false, now)?;
    make_current(c, f.id, v, &content, now)?;
    get(c, f.id)
}

/// The current bytes of file `src` as a new version of file `dest` (a move
/// or copy over an existing file: the destination keeps its history, tags
/// and id). The type goes by the destination's name. Returns `dest`.
pub fn version_from(conn: &Connection, dest: i64, src: i64, created_by: &str, now: i64) -> R<FileRow> {
    tx(conn, |c| {
        let s = get_live(c, src)?;
        let d = get_live(c, dest)?;
        if s.is_folder() || d.is_folder() {
            return Err(FilesError::NotAFolder);
        }
        let v = version(c, src, s.current_version_id.ok_or(FilesError::NotFound)?)?;
        let content = NewContent {
            sha256: v.sha256,
            size: v.size.max(0) as u64,
            mime: super::kinds::mime_for(&d.name, Some(&s.mime)),
            created_by: created_by.to_string(),
            note: None,
            source: String::new(),
        };
        // The blob is known (the source uses it): no quota to check.
        let (f, _) = add_version(c, dest, &content, d.current_version_id, false, None, now)?;
        Ok(f)
    })
}

/// A file moved over another ([`version_from`]) leaves where it was:
/// deleted when it had one version (its bytes are now the destination's
/// newest, so nothing is lost), otherwise put in the trash so its history
/// is kept. Returns the blobs no version uses any more.
pub fn retire_moved(conn: &Connection, id: i64, now: i64) -> R<Vec<String>> {
    tx(conn, |c| {
        let f = get_live(c, id)?;
        let count: i64 = c.query_row("SELECT COUNT(*) FROM file_versions WHERE file_id = ?1", [id], |r| r.get(0))?;
        if f.is_folder() || count != 1 {
            trash(c, id, now)?;
            return Ok(Vec::new());
        }
        purge(c, &[id])
    })
}

/// An older version becomes current again as a new version (with the same
/// bytes), so nothing in the history is lost.
pub fn restore_version(conn: &Connection, file_id: i64, version_id: i64, created_by: &str, now: i64) -> R<FileRow> {
    tx(conn, |c| {
        let f = get_live(c, file_id)?;
        let old = version(c, file_id, version_id)?;
        let content = NewContent {
            sha256: old.sha256.clone(),
            size: old.size as u64,
            mime: f.mime.clone(),
            created_by: created_by.to_string(),
            note: Some(format!("restored from version {version_id}")),
            source: String::new(),
        };
        // Same bytes: never over the quota.
        let (f, _) = add_version(c, file_id, &content, f.current_version_id, false, None, now)?;
        Ok(f)
    })
}

pub fn pin_version(conn: &Connection, file_id: i64, version_id: i64, pinned: bool) -> R<VersionRow> {
    if conn.execute("UPDATE file_versions SET pinned = ?3 WHERE file_id = ?1 AND id = ?2", params![file_id, version_id, pinned])? == 0 {
        return Err(FilesError::NotFound);
    }
    version(conn, file_id, version_id)
}

/// Remove versions (never a file's current one). Returns blobs to remove.
pub fn delete_versions(conn: &Connection, ids: &[i64]) -> R<Vec<String>> {
    tx(conn, |c| {
        let mut shas = Vec::new();
        for id in ids {
            let sha: Option<String> = c
                .query_row(
                    "SELECT v.sha256 FROM file_versions v JOIN files f ON f.id = v.file_id
                     WHERE v.id = ?1 AND (f.current_version_id IS NULL OR f.current_version_id <> v.id)",
                    [id],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(sha) = sha {
                c.execute("DELETE FROM file_versions WHERE id = ?1", [id])?;
                shas.push(sha);
            }
        }
        release(c, &shas)
    })
}

// ---------------------------------------------------------------------------
// Rename, move, trash
// ---------------------------------------------------------------------------

/// Rename and/or move. `parent`: `Some(None)` moves to the top.
pub fn rename_move(conn: &Connection, id: i64, name: Option<&str>, parent: Option<Option<i64>>, now: i64) -> R<FileRow> {
    let name = name.map(names::clean_name).transpose()?;
    tx(conn, |c| {
        let f = get_live(c, id)?;
        let target = match parent {
            Some(p) => live_folder(c, p)?,
            None => f.parent_id,
        };
        // Not into itself or anything below it.
        let mut up = target;
        while let Some(p) = up {
            if p == id {
                return Err(FilesError::Cycle);
            }
            up = get(c, p)?.parent_id;
        }
        if parent.is_some() && target != f.parent_id && f.is_folder() && depth(c, target)? + height(c, id)? > MAX_TREE_DEPTH {
            return Err(too_deep());
        }
        let name = name.clone().unwrap_or_else(|| f.name.clone());
        if let Some(other) = child_named(c, target, &name)?
            && other.id != id
        {
            return Err(FilesError::Exists(other.name));
        }
        // The type goes by the name (the preview and the download use it).
        let mime = if f.is_folder() || name == f.name { f.mime.clone() } else { super::kinds::mime_for(&name, Some(&f.mime)) };
        c.execute(
            "UPDATE files SET parent_id = ?2, name = ?3, name_key = ?4, modified_at = ?5, mime = ?6 WHERE id = ?1",
            params![id, target, name, names::name_key(&name), now, mime],
        )?;
        get(c, id)
    })
}

const SUBTREE: &str = "WITH RECURSIVE sub(id) AS (SELECT ?1 UNION ALL SELECT f.id FROM files f JOIN sub ON f.parent_id = sub.id)";

/// Put an item (and what is in it) in the trash.
pub fn trash(conn: &Connection, id: i64, now: i64) -> R<FileRow> {
    tx(conn, |c| {
        get_live(c, id)?;
        c.execute(
            &format!("{SUBTREE} UPDATE files SET trashed_at = ?2, trashed_by = ?1 WHERE id IN sub AND trashed_at IS NULL"),
            params![id, now],
        )?;
        get(c, id)
    })
}

/// Take an item out of the trash with what was inside it when it went in.
/// Back in its folder, or at the top when that folder is gone or in the
/// trash; with a numbered name when the name is taken meanwhile.
pub fn restore(conn: &Connection, id: i64, now: i64) -> R<FileRow> {
    tx(conn, |c| {
        let f = get(c, id)?;
        if f.trashed_by != Some(id) {
            return Err(FilesError::NotInTrash);
        }
        let parent = match f.parent_id {
            Some(p) => get(c, p).ok().filter(|p| p.trashed_at.is_none()).map(|p| p.id),
            None => None,
        };
        // Its name is free while it is in the trash (the index covers live rows).
        let name = free_name(c, parent, &f.name)?;
        c.execute(
            "UPDATE files SET parent_id = ?2, name = ?3, name_key = ?4, modified_at = ?5 WHERE id = ?1",
            params![id, parent, name, names::name_key(&name), now],
        )?;
        c.execute("UPDATE files SET trashed_at = NULL, trashed_by = NULL WHERE trashed_by = ?1", [id])?;
        get(c, id)
    })
}

/// An item and what went to the trash with it (or what is live in it, for
/// a live one): not what was trashed on its own from inside it before.
const GROUP: &str = "WITH RECURSIVE sub(id) AS (SELECT ?1 UNION ALL SELECT f.id FROM files f JOIN sub ON f.parent_id = sub.id
     WHERE f.trashed_by IS (SELECT trashed_by FROM files WHERE id = ?1))";

/// Delete items for good with everything that went to the trash with them,
/// their versions and tags. What was trashed on its own from inside one
/// before keeps its own entry in the trash, moved to the top. Returns the
/// blobs no version uses any more.
pub fn purge(conn: &Connection, ids: &[i64]) -> R<Vec<String>> {
    tx(conn, |c| {
        let mut shas = Vec::new();
        for id in ids {
            c.execute(&format!("{GROUP} UPDATE files SET parent_id = NULL WHERE parent_id IN sub AND id NOT IN sub"), [id])?;
            let mut stmt = c.prepare(&format!("{GROUP} SELECT v.sha256 FROM file_versions v WHERE v.file_id IN sub"))?;
            shas.extend(stmt.query_map([id], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?);
            c.execute(&format!("{GROUP} DELETE FROM files WHERE id IN sub"), [id])?;
        }
        release(c, &shas)
    })
}

/// Empty the trash: everything, or the items `only` lists (which must be
/// in the trash). Returns the blobs to remove.
pub fn empty_trash(conn: &Connection, only: Option<&[i64]>) -> R<Vec<String>> {
    tx(conn, |c| {
        let roots: Vec<i64> = list_trash(c)?.into_iter().map(|f| f.id).collect();
        let ids: Vec<i64> = match only {
            Some(only) => {
                if let Some(bad) = only.iter().find(|id| !roots.contains(id)) {
                    return Err(match get(c, *bad) {
                        Ok(_) => FilesError::NotInTrash,
                        Err(e) => e,
                    });
                }
                only.to_vec()
            }
            None => roots,
        };
        purge(c, &ids)
    })
}

/// Items in the trash since before `before`.
pub fn trash_older_than(conn: &Connection, before: i64) -> R<Vec<i64>> {
    let mut stmt = conn.prepare("SELECT id FROM files WHERE trashed_by = id AND trashed_at < ?1")?;
    let ids = stmt.query_map([before], |r| r.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(ids)
}

// ---------------------------------------------------------------------------
// Tags
// ---------------------------------------------------------------------------

/// Add or remove a (mail) tag on a file or folder.
pub fn set_tag(conn: &Connection, id: i64, tag_id: &str, on: bool) -> R<()> {
    get_live(conn, id)?;
    let exists: bool = conn.query_row("SELECT EXISTS (SELECT 1 FROM tags WHERE id = ?1)", [tag_id], |r| r.get(0))?;
    if !exists {
        return Err(FilesError::NotFound);
    }
    if on {
        conn.execute("INSERT OR IGNORE INTO file_tags (file_id, tag_id) VALUES (?1, ?2)", params![id, tag_id])?;
    } else {
        conn.execute("DELETE FROM file_tags WHERE file_id = ?1 AND tag_id = ?2", params![id, tag_id])?;
    }
    Ok(())
}

/// A tag merged into another (`tag_jobs`): its files get the other one.
pub fn merge_tag(conn: &Connection, from: &str, into: &str) -> Result<(), String> {
    conn.execute("INSERT OR IGNORE INTO file_tags (file_id, tag_id) SELECT file_id, ?2 FROM file_tags WHERE tag_id = ?1", params![from, into])
        .map(|_| ())
        .map_err(|e| format!("Failed to move file tags: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::pool::open_test_db;

    pub(crate) fn content(sha: &str, size: u64) -> NewContent {
        NewContent { sha256: sha.repeat(64 / sha.len()), size, mime: "text/plain".into(), created_by: "web".into(), note: None, source: "upload".into() }
    }

    fn refcount(conn: &Connection, sha: &str) -> Option<i64> {
        conn.query_row("SELECT refcount FROM file_blobs WHERE sha256 = ?1", [sha.repeat(64 / sha.len())], |r| r.get(0)).optional().unwrap()
    }

    #[test]
    fn folders_are_unique_per_parent_whatever_the_case() {
        let conn = open_test_db();
        let a = create_folder(&conn, None, "Projects", 1).unwrap();
        assert!(matches!(create_folder(&conn, None, "PROJECTS", 1), Err(FilesError::Exists(n)) if n == "Projects"));
        assert!(matches!(create_folder(&conn, None, "bad/name", 1), Err(FilesError::BadName(_))));
        let b = create_folder(&conn, Some(a.id), "projects", 1).unwrap();
        assert_eq!(b.parent_id, Some(a.id));
        // ensure_folders finds them whatever the case and makes the rest.
        let (last, made) = ensure_folders(&conn, None, &["projects".into(), "PROJECTS".into(), "Specs".into()], 2).unwrap();
        assert_eq!(made.len(), 1);
        assert_eq!(get(&conn, last.unwrap()).unwrap().parent_id, Some(b.id));
        assert_eq!(path_of(&conn, last.unwrap()).unwrap().iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["Projects", "projects", "Specs"]);
    }

    #[test]
    fn same_bytes_share_one_blob_and_versions_release_it() {
        let conn = open_test_db();
        let (f1, new) = add_file(&conn, None, "a.txt", &content("ab", 10), OnExisting::Rename, None, 1).unwrap();
        assert!(new);
        let (f2, _) = add_file(&conn, None, "A.TXT", &content("ab", 10), OnExisting::Rename, None, 1).unwrap();
        assert_eq!(f2.name, "A (2).TXT");
        assert_eq!(refcount(&conn, "ab"), Some(2));
        assert_eq!(usage(&conn).unwrap().used, 10);
        // A new version of the first, then the trash emptied of it.
        let (_, v) = add_version(&conn, f1.id, &content("cd", 5), f1.current_version_id, false, None, 2).unwrap();
        assert_eq!(get(&conn, f1.id).unwrap().current_version_id, Some(v));
        assert_eq!(usage(&conn).unwrap().used, 15);
        trash(&conn, f1.id, 3).unwrap();
        assert_eq!(usage(&conn).unwrap().trash, 5, "ab is still used by the other file");
        let gone = empty_trash(&conn, None).unwrap();
        assert_eq!(gone, ["cd".repeat(32)]);
        assert_eq!(refcount(&conn, "ab"), Some(1));
        assert_eq!(refcount(&conn, "cd"), None);
        let gone = purge(&conn, &[f2.id]).unwrap();
        assert_eq!(gone, ["ab".repeat(32)]);
        assert_eq!(usage(&conn).unwrap(), Usage::default());
    }

    /// An editor's autosaves of one session take each other's place; an
    /// older, pinned, other client's or conflict-based version never goes.
    #[test]
    fn an_autosave_replaces_the_sessions_previous_one() {
        let conn = open_test_db();
        let editor = |sha: &str, size: u64| NewContent { created_by: "editor".into(), ..content(sha, size) };
        let (f, _) = add_file(&conn, None, "deck.pptx", &content("ab", 30), OnExisting::Fail, Some(100), 1).unwrap();
        let original = f.current_version_id.unwrap();
        // The first autosave of the session is a version of its own.
        let (_, v1) = add_version(&conn, f.id, &editor("cd", 30), Some(original), false, Some(100), 10).unwrap();
        assert_eq!(usage(&conn).unwrap().used, 60);
        // The next ones take its place: the quota sees one copy, not one a save.
        let mut last = v1;
        for (i, sha) in ["ef", "01", "23", "45"].iter().enumerate() {
            let (g, v, gone) = replace_autosave(&conn, f.id, last, &editor(sha, 30), Some(100), 40 + 30 * i as i64).unwrap().expect("replaced");
            assert_eq!(g.current_version_id, Some(v));
            assert_eq!(gone.len(), 1, "the previous autosave's bytes go");
            last = v;
        }
        assert_eq!(usage(&conn).unwrap().used, 60);
        let vs = versions(&conn, f.id).unwrap();
        assert_eq!(vs.len(), 2, "the original and the session's one");
        assert!(vs.iter().any(|v| v.id == original));
        assert!(version(&conn, f.id, last).is_ok());
        assert!(matches!(version(&conn, f.id, v1), Err(FilesError::NotFound)));
        // Same bytes: nothing changes.
        let (_, v, gone) = replace_autosave(&conn, f.id, last, &editor("45", 30), Some(100), 200).unwrap().unwrap();
        assert_eq!((v, gone.len()), (last, 0));
        // Too old, not the current one, the original (not an editor save), pinned: never replaced.
        assert!(replace_autosave(&conn, f.id, last, &editor("67", 30), Some(100), 160 + AUTOSAVE_REPLACE_SECS).unwrap().is_none());
        assert!(replace_autosave(&conn, f.id, original, &editor("67", 30), Some(100), 170).unwrap().is_none());
        pin_version(&conn, f.id, last, true).unwrap();
        assert!(replace_autosave(&conn, f.id, last, &editor("67", 30), Some(100), 170).unwrap().is_none());
        pin_version(&conn, f.id, last, false).unwrap();
        // A conflict based on it keeps it.
        let (_, c) = add_version(&conn, f.id, &content("89", 1), Some(last), true, Some(100), 170).unwrap();
        conn.execute("UPDATE file_versions SET base_version_id = ?2 WHERE id = ?1", params![c, last]).unwrap();
        assert!(replace_autosave(&conn, f.id, last, &editor("67", 30), Some(100), 170).unwrap().is_none());
    }

    #[test]
    fn upload_conflicts() {
        let conn = open_test_db();
        let (f, _) = add_file(&conn, None, "a.txt", &content("ab", 1), OnExisting::Fail, None, 1).unwrap();
        assert!(matches!(add_file(&conn, None, "a.txt", &content("cd", 1), OnExisting::Fail, None, 1), Err(FilesError::Exists(_))));
        let (g, new) = add_file(&conn, None, "A.txt", &content("cd", 1), OnExisting::Version, None, 2).unwrap();
        assert!(!new);
        assert_eq!(g.id, f.id);
        assert_eq!(versions(&conn, f.id).unwrap().len(), 2);
        assert_ne!(g.etag, f.etag);
        // A folder of that name is never versioned.
        create_folder(&conn, None, "d", 1).unwrap();
        assert!(matches!(add_file(&conn, None, "D", &content("ef", 1), OnExisting::Version, None, 1), Err(FilesError::Exists(_))));
    }

    #[test]
    fn quota_counts_new_bytes_only() {
        let conn = open_test_db();
        add_file(&conn, None, "a", &content("ab", 60), OnExisting::Rename, Some(100), 1).unwrap();
        assert!(matches!(add_file(&conn, None, "b", &content("cd", 41), OnExisting::Rename, Some(100), 1), Err(FilesError::OverQuota)));
        // Nothing of the refused one was written.
        assert_eq!(all(&conn).unwrap().len(), 1);
        // The same bytes again cost nothing.
        add_file(&conn, None, "b", &content("ab", 60), OnExisting::Rename, Some(100), 1).unwrap();
        add_file(&conn, None, "c", &content("cd", 40), OnExisting::Rename, Some(100), 1).unwrap();
    }

    #[test]
    fn conflicting_saves_are_kept_but_not_current() {
        let conn = open_test_db();
        let (f, _) = add_file(&conn, None, "a", &content("ab", 1), OnExisting::Rename, None, 1).unwrap();
        let (f2, v) = add_version(&conn, f.id, &content("cd", 1), f.current_version_id, true, None, 2).unwrap();
        assert_eq!(f2.current_version_id, f.current_version_id);
        assert_eq!(f2.etag, f.etag);
        let all = versions(&conn, f.id).unwrap();
        assert!(all.iter().any(|x| x.id == v && x.conflict && x.base_version_id == f.current_version_id));
        // Restoring it makes a new current version with its bytes.
        let f3 = restore_version(&conn, f.id, v, "web", 3).unwrap();
        assert_ne!(f3.current_version_id, Some(v));
        assert_eq!(version(&conn, f.id, f3.current_version_id.unwrap()).unwrap().sha256, "cd".repeat(32));
        assert_eq!(refcount(&conn, "cd"), Some(2));
    }

    #[test]
    fn trees_stop_at_their_depth() {
        let conn = open_test_db();
        let levels: Vec<String> = (0..MAX_TREE_DEPTH).map(|i| format!("d{i}")).collect();
        let (deepest, _) = ensure_folders(&conn, None, &levels, 1).unwrap();
        assert!(matches!(create_folder(&conn, deepest, "one more", 1), Err(FilesError::BadName(NameError::BadPath))));
        assert!(matches!(ensure_folders(&conn, deepest, &["x".into()], 1), Err(FilesError::BadName(NameError::BadPath))));
        // Files still go in the deepest folder, and it lists.
        add_file(&conn, deepest, "a.txt", &content("ab", 1), OnExisting::Rename, None, 1).unwrap();
        assert_eq!(path_of(&conn, deepest.unwrap()).unwrap().len(), MAX_TREE_DEPTH);
        // A tree of two moved under the deepest but one is too deep; a file is not.
        let other = create_folder(&conn, None, "other", 1).unwrap();
        create_folder(&conn, Some(other.id), "inner", 1).unwrap();
        let second_deepest = get(&conn, deepest.unwrap()).unwrap().parent_id;
        assert!(matches!(rename_move(&conn, other.id, None, Some(second_deepest), 2), Err(FilesError::BadName(NameError::BadPath))));
        let (f, _) = add_file(&conn, None, "b.txt", &content("cd", 1), OnExisting::Rename, None, 1).unwrap();
        rename_move(&conn, f.id, None, Some(deepest), 2).unwrap();
        // Renaming in place is never refused.
        rename_move(&conn, deepest.unwrap(), Some("renamed"), None, 3).unwrap();
    }

    #[test]
    fn a_rename_takes_the_new_names_type() {
        let conn = open_test_db();
        let mut c = content("ab", 1);
        c.mime = "application/octet-stream".into();
        let (f, _) = add_file(&conn, None, "report.bin", &c, OnExisting::Rename, None, 1).unwrap();
        assert_eq!(rename_move(&conn, f.id, Some("report.pdf"), None, 2).unwrap().mime, "application/pdf");
        // A name that says nothing keeps the type it had.
        assert_eq!(rename_move(&conn, f.id, Some("report"), None, 3).unwrap().mime, "application/pdf");
        let dir = create_folder(&conn, None, "d", 1).unwrap();
        assert_eq!(rename_move(&conn, dir.id, Some("d.pdf"), None, 2).unwrap().mime, dir.mime);
    }

    #[test]
    fn moves_never_make_a_loop() {
        let conn = open_test_db();
        let a = create_folder(&conn, None, "a", 1).unwrap();
        let b = create_folder(&conn, Some(a.id), "b", 1).unwrap();
        assert!(matches!(rename_move(&conn, a.id, None, Some(Some(b.id)), 2), Err(FilesError::Cycle)));
        assert!(matches!(rename_move(&conn, a.id, None, Some(Some(a.id)), 2), Err(FilesError::Cycle)));
        let moved = rename_move(&conn, b.id, Some("B2"), Some(None), 2).unwrap();
        assert_eq!((moved.parent_id, moved.name.as_str()), (None, "B2"));
        // Case change of its own name is fine; another's name is not.
        rename_move(&conn, a.id, Some("A"), None, 3).unwrap();
        assert!(matches!(rename_move(&conn, a.id, Some("b2"), None, 3), Err(FilesError::Exists(_))));
        let (f, _) = add_file(&conn, None, "f", &content("ab", 1), OnExisting::Rename, None, 1).unwrap();
        assert!(matches!(rename_move(&conn, a.id, None, Some(Some(f.id)), 3), Err(FilesError::NotAFolder)));
    }

    #[test]
    fn trash_and_restore_keep_the_set_together() {
        let conn = open_test_db();
        let dir = create_folder(&conn, None, "dir", 1).unwrap();
        let (inner, _) = add_file(&conn, Some(dir.id), "x", &content("ab", 1), OnExisting::Rename, None, 1).unwrap();
        let (early, _) = add_file(&conn, Some(dir.id), "early", &content("cd", 1), OnExisting::Rename, None, 1).unwrap();
        trash(&conn, early.id, 2).unwrap();
        trash(&conn, dir.id, 3).unwrap();
        assert_eq!(list_trash(&conn).unwrap().iter().map(|f| f.id).collect::<Vec<_>>(), [dir.id, early.id]);
        assert!(matches!(restore(&conn, inner.id, 4), Err(FilesError::NotInTrash)));
        assert!(matches!(create_folder(&conn, Some(dir.id), "y", 4), Err(FilesError::Trashed)));
        // The name is free while it is in the trash.
        let other = create_folder(&conn, None, "DIR", 4).unwrap();
        let back = restore(&conn, dir.id, 5).unwrap();
        assert_eq!(back.name, "dir (2)");
        assert!(get(&conn, inner.id).unwrap().trashed_at.is_none());
        assert!(get(&conn, early.id).unwrap().trashed_at.is_some(), "trashed on its own before");
        // A file whose folder is in the trash comes back at the top.
        trash(&conn, back.id, 6).unwrap();
        trash(&conn, other.id, 6).unwrap();
        let early_back = restore(&conn, early.id, 7).unwrap();
        assert_eq!(early_back.parent_id, None);
        assert_eq!(trash_older_than(&conn, 7).unwrap().len(), 2);
        assert!(matches!(empty_trash(&conn, Some(&[inner.id])), Err(FilesError::NotInTrash)));
        empty_trash(&conn, Some(&[back.id])).unwrap();
        assert!(matches!(get(&conn, inner.id), Err(FilesError::NotFound)));
    }

    #[test]
    fn purging_a_folder_leaves_what_was_trashed_from_it_before() {
        let conn = open_test_db();
        let dir = create_folder(&conn, None, "F", 1).unwrap();
        let (a, _) = add_file(&conn, Some(dir.id), "a.txt", &content("aa", 1), OnExisting::Rename, None, 1).unwrap();
        let (b, _) = add_file(&conn, Some(dir.id), "b.txt", &content("bb", 1), OnExisting::Rename, None, 1).unwrap();
        trash(&conn, a.id, 2).unwrap();
        trash(&conn, dir.id, 3).unwrap();
        let gone = empty_trash(&conn, Some(&[dir.id])).unwrap();
        assert_eq!(gone, ["bb".repeat(32)]);
        assert!(matches!(get(&conn, b.id), Err(FilesError::NotFound)));
        let left = get(&conn, a.id).unwrap();
        assert_eq!((left.parent_id, left.trashed_by), (None, Some(a.id)));
        assert_eq!(list_trash(&conn).unwrap().iter().map(|f| f.id).collect::<Vec<_>>(), [a.id]);
        assert_eq!(restore(&conn, a.id, 4).unwrap().parent_id, None);
    }

    #[test]
    fn tags_are_the_mail_tags() {
        let conn = open_test_db();
        crate::db::tags::create_tag(&conn, "t1", "Receipts", "#ff0000").unwrap();
        crate::db::tags::create_tag(&conn, "t2", "Project X", "#00ff00").unwrap();
        let (f, _) = add_file(&conn, None, "a", &content("ab", 1), OnExisting::Rename, None, 1).unwrap();
        set_tag(&conn, f.id, "t1", true).unwrap();
        set_tag(&conn, f.id, "t1", true).unwrap();
        assert!(matches!(set_tag(&conn, f.id, "nope", true), Err(FilesError::NotFound)));
        assert_eq!(tags_of(&conn, &[f.id]).unwrap()[&f.id].len(), 1);
        merge_tag(&conn, "t1", "t2").unwrap();
        crate::db::tags::delete_tag(&conn, "t1").unwrap();
        assert_eq!(tags_of(&conn, &[f.id]).unwrap()[&f.id][0].name, "Project X");
        set_tag(&conn, f.id, "t2", false).unwrap();
        assert!(tags_of(&conn, &[f.id]).unwrap().is_empty());
    }

    /// WebDAV: copies share blobs, a move over a file is a new version of it,
    /// and an empty placeholder is replaced by the save that follows it.
    #[test]
    fn copies_moves_over_files_and_placeholders() {
        let conn = open_test_db();
        let dir = create_folder(&conn, None, "Docs", 1).unwrap();
        let (a, _) = add_file(&conn, Some(dir.id), "a.txt", &content("aa", 4), OnExisting::Fail, None, 1).unwrap();
        create_folder(&conn, Some(dir.id), "Sub", 1).unwrap();
        let copy = copy_item(&conn, dir.id, None, "Docs copy", "webdav", 2).unwrap();
        assert!(copy.is_folder());
        let inside = list_children(&conn, Some(copy.id), Sort::Name, false, 0, 10).unwrap().0;
        assert_eq!(inside.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["Sub", "a.txt"]);
        assert_eq!(refcount(&conn, "aa"), Some(2));
        assert_eq!(usage(&conn).unwrap().used, 4, "a copy costs no quota");
        assert!(matches!(copy_item(&conn, dir.id, Some(dir.id), "x", "webdav", 2), Err(FilesError::Cycle)));
        assert!(matches!(copy_item(&conn, a.id, Some(dir.id), "A.TXT", "webdav", 2), Err(FilesError::Exists(_))));

        // A temporary file moved over a.txt: a new version of it, the temporary one gone for good.
        let (tmp, _) = add_file(&conn, Some(dir.id), "a.txt~tmp", &content("bb", 6), OnExisting::Fail, None, 3).unwrap();
        let f = version_from(&conn, a.id, tmp.id, "webdav", 4).unwrap();
        assert_eq!((f.id, f.size), (a.id, 6));
        assert_eq!(versions(&conn, a.id).unwrap().len(), 2);
        assert!(retire_moved(&conn, tmp.id, 4).unwrap().is_empty(), "its blob is the new version's");
        assert!(matches!(get(&conn, tmp.id), Err(FilesError::NotFound)));
        assert_eq!(refcount(&conn, "bb"), Some(1));
        // One with a history goes to the trash instead.
        let (h, _) = add_file(&conn, None, "h.txt", &content("cc", 1), OnExisting::Fail, None, 5).unwrap();
        add_version(&conn, h.id, &content("dd", 1), h.current_version_id, false, None, 5).unwrap();
        retire_moved(&conn, h.id, 6).unwrap();
        assert_eq!(get(&conn, h.id).unwrap().trashed_by, Some(h.id));

        // An empty WebDAV placeholder is replaced; an empty web upload is not.
        let empty = |by: &str| NewContent { created_by: by.into(), size: 0, ..content("ee", 0) };
        let (p, _) = add_file(&conn, None, "new.docx", &empty("webdav"), OnExisting::Fail, None, 10).unwrap();
        let (f, v) = replace_placeholder(&conn, p.id, &NewContent { created_by: "webdav".into(), ..content("ff", 9) }, None, 20).unwrap().unwrap();
        assert_eq!((f.current_version_id, f.size), (Some(v), 9));
        assert_eq!(versions(&conn, p.id).unwrap().len(), 1);
        assert!(replace_placeholder(&conn, p.id, &content("ab", 2), None, 30).unwrap().is_none(), "not empty");
        let (q, _) = add_file(&conn, None, "web.txt", &empty("web"), OnExisting::Fail, None, 10).unwrap();
        assert!(replace_placeholder(&conn, q.id, &content("ab", 2), None, 20).unwrap().is_none(), "not WebDAV's");
        let (r, _) = add_file(&conn, None, "old.txt", &empty("webdav"), OnExisting::Fail, None, 10).unwrap();
        assert!(replace_placeholder(&conn, r.id, &content("ab", 2), None, 10 + PLACEHOLDER_SECS).unwrap().is_none(), "too old");
    }
}
