//! The notebook in the user's database (migration V152). Every change is one
//! transaction ([`tx`]); attachment bytes are placed in the Files store
//! before their rows are written, and removed after rows are deleted (the
//! blobs [`purge`] and friends return).
//!
//! The tree: a note is in one or more places (`note_tree` rows; two rows are
//! a clone). A place is *live* when the note is not in the trash and its
//! parent is the top or a note not in the trash. A note may not go below
//! itself ([`NotebookError::Cycle`]) and is at most once below one parent.
//!
//! The trash: [`trash`] puts a note in the trash with every note below it
//! that has no live place outside what goes (a clone elsewhere stays). The
//! places stay, so [`restore`] brings the same notes back where they were.
//! Removing a note's last live place ([`remove_entry`]) trashes it.

use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension, params};

use super::{MAX_BODY, MAX_TITLE, links, new_id, sanitize};
use crate::db::tags::MessageTag;

#[derive(Debug, PartialEq)]
pub enum NotebookError {
    NotFound,
    /// A note below itself.
    Cycle,
    /// The note is in that place already.
    Exists,
    /// In the trash: restore it first.
    Trashed,
    /// Restore only what was put in the trash (not something it took along).
    NotInTrash,
    /// The save was based on another version (If-Match): what was sent is
    /// kept as a revision (its id), nothing else changed.
    Conflict(i64),
    OverQuota,
    TooLarge,
    /// A value that cannot be used (the reason, in English).
    Invalid(&'static str),
    Db(String),
}

impl From<rusqlite::Error> for NotebookError {
    fn from(e: rusqlite::Error) -> Self {
        NotebookError::Db(e.to_string())
    }
}

impl From<String> for NotebookError {
    fn from(e: String) -> Self {
        NotebookError::Db(e)
    }
}

impl From<crate::files::db::FilesError> for NotebookError {
    fn from(e: crate::files::db::FilesError) -> Self {
        use crate::files::db::FilesError as F;
        match e {
            F::OverQuota => NotebookError::OverQuota,
            F::TooLarge => NotebookError::TooLarge,
            F::NotFound => NotebookError::NotFound,
            other => NotebookError::Db(format!("{other:?}")),
        }
    }
}

pub type R<T> = Result<T, NotebookError>;

/// A save is a new revision of what was there when the last one is older
/// than this (seconds), as Trilium's default.
pub const REVISION_INTERVAL: i64 = 600;
/// Most places (clones) one note may have.
pub const MAX_PLACES: usize = 100;
/// Deepest tree walked (paths, cycles).
const MAX_DEPTH: usize = 256;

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

/// Whether the database has the notebook's tables and any note (the sweep
/// skips the rest).
pub fn has_notebook(conn: &Connection) -> bool {
    conn.query_row("SELECT EXISTS (SELECT 1 FROM notes)", [], |r| r.get(0)).unwrap_or(false)
}

fn new_etag() -> String {
    let id = new_id();
    id[..10].to_ascii_lowercase()
}

// ---------------------------------------------------------------------------
// Rows
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct NoteRow {
    pub id: String,
    pub title: String,
    pub kind: String,
    pub lang: Option<String>,
    pub body: String,
    pub created_at: i64,
    pub modified_at: i64,
    pub created_by: String,
    pub modified_by: String,
    pub hidden: bool,
    pub protected: bool,
    pub trashed_at: Option<i64>,
    pub trashed_by: Option<String>,
    pub etag: String,
    pub source: String,
    /// `text`, `code`, or the Trilium type it was imported from.
    pub source_type: String,
}

const NOTE_COLS: &str =
    "n.id, n.title, n.kind, n.lang, n.body, n.created_at, n.modified_at, n.created_by, n.modified_by, n.hidden, n.protected, n.trashed_at, n.trashed_by, n.etag, n.source, n.source_type";
/// [`NOTE_COLS`] without the body (lists).
const NOTE_COLS_LIST: &str =
    "n.id, n.title, n.kind, n.lang, '', n.created_at, n.modified_at, n.created_by, n.modified_by, n.hidden, n.protected, n.trashed_at, n.trashed_by, n.etag, n.source, n.source_type";

fn note_row(r: &rusqlite::Row) -> rusqlite::Result<NoteRow> {
    Ok(NoteRow {
        id: r.get(0)?,
        title: r.get(1)?,
        kind: r.get(2)?,
        lang: r.get(3)?,
        body: r.get(4)?,
        created_at: r.get(5)?,
        modified_at: r.get(6)?,
        created_by: r.get(7)?,
        modified_by: r.get(8)?,
        hidden: r.get(9)?,
        protected: r.get(10)?,
        trashed_at: r.get(11)?,
        trashed_by: r.get(12)?,
        etag: r.get(13)?,
        source: r.get(14)?,
        source_type: r.get(15)?,
    })
}

/// One place of a note.
#[derive(Debug, Clone, PartialEq)]
pub struct EntryRow {
    pub id: i64,
    pub note_id: String,
    pub parent_id: Option<String>,
    pub position: i64,
    pub prefix: Option<String>,
    pub expanded: bool,
}

fn entry_row(r: &rusqlite::Row) -> rusqlite::Result<EntryRow> {
    Ok(EntryRow { id: r.get(0)?, note_id: r.get(1)?, parent_id: r.get(2)?, position: r.get(3)?, prefix: r.get(4)?, expanded: r.get(5)? })
}

const ENTRY_COLS: &str = "t.id, t.note_id, t.parent_id, t.position, t.prefix, t.expanded";

/// A child as the tree shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct Child {
    pub entry: EntryRow,
    pub note: NoteRow,
    /// Its live children.
    pub children: i64,
    /// Its live places (more than one: a clone).
    pub places: i64,
}

pub fn get(conn: &Connection, id: &str) -> R<NoteRow> {
    conn.query_row(&format!("SELECT {NOTE_COLS} FROM notes n WHERE n.id = ?1"), [id], note_row).optional()?.ok_or(NotebookError::NotFound)
}

/// A note that is not in the trash.
pub fn get_live(conn: &Connection, id: &str) -> R<NoteRow> {
    let n = get(conn, id)?;
    if n.trashed_at.is_some() {
        return Err(NotebookError::Trashed);
    }
    Ok(n)
}

pub fn entry(conn: &Connection, id: i64) -> R<EntryRow> {
    conn.query_row(&format!("SELECT {ENTRY_COLS} FROM note_tree t WHERE t.id = ?1"), [id], entry_row).optional()?.ok_or(NotebookError::NotFound)
}

/// A parent given by the API: `None` (the top) or a live note.
fn live_parent(conn: &Connection, parent: Option<&str>) -> R<()> {
    if let Some(p) = parent {
        get_live(conn, p).map_err(|e| if e == NotebookError::Trashed { NotebookError::Trashed } else { NotebookError::NotFound })?;
    }
    Ok(())
}

/// The note's live places, oldest first.
pub fn live_entries(conn: &Connection, note: &str) -> R<Vec<EntryRow>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {ENTRY_COLS} FROM note_tree t JOIN notes n ON n.id = t.note_id LEFT JOIN notes p ON p.id = t.parent_id
         WHERE t.note_id = ?1 AND n.trashed_at IS NULL AND (t.parent_id IS NULL OR p.trashed_at IS NULL) ORDER BY t.id"
    ))?;
    let rows = stmt.query_map([note], entry_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// The live children of `parent` (`None`: the top), in their order.
pub fn children(conn: &Connection, parent: Option<&str>) -> R<Vec<Child>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {ENTRY_COLS}, {NOTE_COLS_LIST},
            (SELECT COUNT(*) FROM note_tree c JOIN notes cn ON cn.id = c.note_id WHERE c.parent_id = n.id AND cn.trashed_at IS NULL),
            (SELECT COUNT(*) FROM note_tree o LEFT JOIN notes op ON op.id = o.parent_id WHERE o.note_id = n.id AND (o.parent_id IS NULL OR op.trashed_at IS NULL))
         FROM note_tree t JOIN notes n ON n.id = t.note_id
         WHERE t.parent_id IS ?1 AND n.trashed_at IS NULL ORDER BY t.position, t.id"
    ))?;
    let rows = stmt
        .query_map([parent], |r| {
            let entry = entry_row(r)?;
            let note = NoteRow {
                id: r.get(6)?,
                title: r.get(7)?,
                kind: r.get(8)?,
                lang: r.get(9)?,
                body: String::new(),
                created_at: r.get(11)?,
                modified_at: r.get(12)?,
                created_by: r.get(13)?,
                modified_by: r.get(14)?,
                hidden: r.get(15)?,
                protected: r.get(16)?,
                trashed_at: r.get(17)?,
                trashed_by: r.get(18)?,
                etag: r.get(19)?,
                source: r.get(20)?,
                source_type: r.get(21)?,
            };
            Ok(Child { entry, note, children: r.get(22)?, places: r.get(23)? })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// A live note in the jump box: id, title, its first place's parent and its icon.
pub type TitleRow = (String, String, Option<String>, Option<String>);

/// Every live note's id and title (the jump box), with its first place's
/// parent and its icon. The icons come from one pass over the icon labels,
/// not one query per note, as the list holds every note.
pub fn titles(conn: &Connection) -> R<Vec<TitleRow>> {
    let mut stmt = conn.prepare(
        "SELECT n.id, n.title, (SELECT t.parent_id FROM note_tree t WHERE t.note_id = n.id ORDER BY t.id LIMIT 1)
         FROM notes n WHERE n.trashed_at IS NULL ORDER BY n.modified_at DESC",
    )?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
    let mut labels: HashMap<String, Vec<Attribute>> = HashMap::new();
    let mut stmt = conn.prepare("SELECT note_id, kind, name, value FROM note_attributes WHERE name IN (?1, ?2) ORDER BY note_id, position, id")?;
    for row in stmt.query_map(params![ICON, ICON_CLASS], |r| Ok((r.get::<_, String>(0)?, Attribute { kind: r.get(1)?, name: r.get(2)?, value: r.get(3)? })))? {
        let (id, attr) = row?;
        labels.entry(id).or_default().push(attr);
    }
    Ok(rows
        .into_iter()
        .map(|(id, title, parent)| {
            let icon = labels.get(&id).map(Vec::as_slice).and_then(icon_of);
            (id, title, parent, icon)
        })
        .collect())
}

/// The notes above a place, from the top: (id, title).
pub type Path = Vec<(String, String)>;

/// One path per live place of the note: the notes from the top down to its
/// parent (empty: the place is at the top). Each ancestor is followed by
/// its own first live place.
pub fn paths(conn: &Connection, note: &str) -> R<Vec<(EntryRow, Path)>> {
    let mut out = Vec::new();
    for e in live_entries(conn, note)? {
        let mut path = Vec::new();
        let mut up = e.parent_id.clone();
        let mut seen = HashSet::new();
        while let Some(p) = up {
            if !seen.insert(p.clone()) || path.len() > MAX_DEPTH {
                break;
            }
            let title: String = conn.query_row("SELECT title FROM notes WHERE id = ?1", [&p], |r| r.get(0))?;
            path.push((p.clone(), title));
            up = live_entries(conn, &p)?.into_iter().next().and_then(|e| e.parent_id);
        }
        path.reverse();
        out.push((e, path));
    }
    Ok(out)
}

/// The note and every note below it, through all places (trashed ones too).
pub fn subtree(conn: &Connection, root: &str) -> R<HashSet<String>> {
    let mut stmt = conn.prepare(
        "WITH RECURSIVE d(id) AS (SELECT ?1 UNION SELECT t.note_id FROM note_tree t JOIN d ON t.parent_id = d.id) SELECT id FROM d",
    )?;
    let ids = stmt.query_map([root], |r| r.get(0))?.collect::<rusqlite::Result<HashSet<String>>>()?;
    Ok(ids)
}

/// Notes agents never see: hidden ones and protected ones, and every note
/// below one of them (through any place).
pub fn hidden_ids(conn: &Connection) -> R<HashSet<String>> {
    let mut stmt = conn.prepare(
        "WITH RECURSIVE h(id) AS (SELECT id FROM notes WHERE hidden = 1 OR protected = 1
            UNION SELECT t.note_id FROM note_tree t JOIN h ON t.parent_id = h.id) SELECT id FROM h",
    )?;
    let ids = stmt.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<HashSet<String>>>()?;
    Ok(ids)
}

/// Refuse putting `note` below `parent` when `parent` is the note or below it.
fn check_cycle(conn: &Connection, note: &str, parent: Option<&str>) -> R<()> {
    let Some(parent) = parent else { return Ok(()) };
    if parent == note || subtree(conn, note)?.contains(parent) {
        return Err(NotebookError::Cycle);
    }
    Ok(())
}

/// Put entry `id` at `index` among `parent`'s live children (the end when
/// `None` or past it), numbering them again 10, 20, ...
fn place(conn: &Connection, id: i64, parent: Option<&str>, index: Option<usize>) -> R<()> {
    let mut stmt = conn.prepare(
        "SELECT t.id, t.position FROM note_tree t JOIN notes n ON n.id = t.note_id WHERE t.parent_id IS ?1 AND n.trashed_at IS NULL AND t.id != ?2
         ORDER BY t.position, t.id",
    )?;
    let mut order: Vec<(i64, i64)> = stmt.query_map(params![parent, id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
    let at = index.unwrap_or(order.len()).min(order.len());
    order.insert(at, (id, -1));
    for (i, (eid, pos)) in order.iter().enumerate() {
        let want = (i as i64 + 1) * 10;
        if *pos != want {
            conn.execute("UPDATE note_tree SET position = ?2 WHERE id = ?1", params![eid, want])?;
        }
    }
    Ok(())
}

fn insert_entry(conn: &Connection, note: &str, parent: Option<&str>, index: Option<usize>, prefix: Option<&str>) -> R<i64> {
    let taken: bool = conn.query_row("SELECT EXISTS (SELECT 1 FROM note_tree WHERE note_id = ?1 AND parent_id IS ?2)", params![note, parent], |r| r.get(0))?;
    if taken {
        return Err(NotebookError::Exists);
    }
    let places: i64 = conn.query_row("SELECT COUNT(*) FROM note_tree WHERE note_id = ?1", [note], |r| r.get(0))?;
    if places as usize >= MAX_PLACES {
        return Err(NotebookError::Invalid("A note can be in at most 100 places"));
    }
    conn.execute("INSERT INTO note_tree (note_id, parent_id, position, prefix) VALUES (?1, ?2, 0, ?3)", params![note, parent, prefix])?;
    let id = conn.last_insert_rowid();
    place(conn, id, parent, index)?;
    Ok(id)
}

// ---------------------------------------------------------------------------
// Notes
// ---------------------------------------------------------------------------

/// A new note.
#[derive(Debug, Clone, Default)]
pub struct NewNote {
    pub parent: Option<String>,
    /// Among the parent's children (the end when `None`).
    pub index: Option<usize>,
    pub title: String,
    pub body: String,
    /// `text` (default) or `code`.
    pub kind: Option<String>,
    pub lang: Option<String>,
    /// web, android, mcp:<id>, import
    pub by: String,
    pub source: Option<String>,
    /// A given id (imports, day notes take new ones too).
    pub id: Option<String>,
    /// The Trilium type an imported note was (default: its kind).
    pub source_type: Option<String>,
}

pub fn clean_title(title: &str) -> R<String> {
    let t: String = title.chars().filter(|c| !c.is_control()).collect::<String>().trim().to_string();
    if t.chars().count() > MAX_TITLE {
        return Err(NotebookError::Invalid("The title is too long"));
    }
    Ok(t)
}

fn check_kind(kind: &str) -> R<()> {
    if matches!(kind, "text" | "code") { Ok(()) } else { Err(NotebookError::Invalid("A note is text or code")) }
}

fn check_lang(lang: Option<&str>) -> R<()> {
    if lang.is_some_and(|l| l.len() > 64 || !l.bytes().all(|b| b.is_ascii_alphanumeric() || b"+-_./#".contains(&b))) {
        return Err(NotebookError::Invalid("Not a language name"));
    }
    Ok(())
}

/// The body as stored: a text note's sanitised, a code note's as it is.
pub fn clean_body(kind: &str, body: &str) -> R<String> {
    if body.len() > MAX_BODY {
        return Err(NotebookError::TooLarge);
    }
    Ok(if kind == "code" { body.to_string() } else { sanitize::sanitize(body).into_owned() })
}

pub fn create(conn: &Connection, n: &NewNote, now: i64) -> R<NoteRow> {
    tx(conn, |c| {
        live_parent(c, n.parent.as_deref())?;
        let kind = n.kind.clone().unwrap_or_else(|| "text".into());
        check_kind(&kind)?;
        check_lang(n.lang.as_deref())?;
        let title = clean_title(&n.title)?;
        let body = clean_body(&kind, &n.body)?;
        let id = n.id.clone().unwrap_or_else(new_id);
        let source_type = n.source_type.clone().unwrap_or_else(|| kind.clone());
        if source_type.is_empty() || source_type.len() > 32 || !source_type.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
            return Err(NotebookError::Invalid("Not a note type"));
        }
        c.execute(
            "INSERT INTO notes (id, title, kind, lang, body, created_at, modified_at, created_by, modified_by, etag, source, source_type)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, ?7, ?7, ?8, ?9, ?10)",
            params![id, title, kind, n.lang, body, now, n.by, new_etag(), n.source.as_deref().unwrap_or(&n.by), source_type],
        )?;
        insert_entry(c, &id, n.parent.as_deref(), n.index, None)?;
        set_links(c, &id, &kind, &body)?;
        get(c, &id)
    })
}

/// A change to a note. `None`: unchanged.
#[derive(Debug, Clone, Default)]
pub struct NoteChange {
    pub title: Option<String>,
    pub body: Option<String>,
    pub kind: Option<String>,
    pub lang: Option<Option<String>>,
    pub hidden: Option<bool>,
    /// The etag the change was based on (`None`: whatever is there; only
    /// for changes that do not touch the body or title, and appends).
    pub if_match: Option<String>,
    pub by: String,
    /// The reason a revision taken before this change gets (`agent`).
    /// `restore` always keeps what was there; other reasons follow the
    /// usual rule (`snapshot_due`).
    pub snapshot: Option<&'static str>,
}

fn add_revision(conn: &Connection, n: &NoteRow, format: &str, by: &str, reason: &str, now: i64) -> R<i64> {
    conn.execute(
        "INSERT INTO note_revisions (note_id, title, body, format, created_at, created_by, reason) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![n.id, n.title, n.body, format, now, by, reason],
    )?;
    Ok(conn.last_insert_rowid())
}

/// A text kept as a revision.
#[derive(Debug, Clone, Copy)]
pub struct Kept<'a> {
    pub title: &'a str,
    pub body: &'a str,
    /// `markdown`, or `html` (an import's original).
    pub format: &'a str,
    pub by: &'a str,
    pub reason: &'a str,
}

/// Keep an earlier text of the note as a revision.
pub fn keep_revision(conn: &Connection, note: &str, k: Kept, now: i64) -> R<i64> {
    let n = NoteRow { id: note.to_string(), title: k.title.to_string(), body: k.body.to_string(), ..get(conn, note)? };
    add_revision(conn, &n, k.format, k.by, k.reason, now)
}

/// Change a note. A change of title or body based on another etag than
/// the current one is not made: what was sent is kept as a `conflict`
/// revision ([`NotebookError::Conflict`]; once, when it is sent again).
/// Before the body or title changes, what was there may become a revision
/// (`snapshot_due`; always for a restore).
pub fn update(conn: &Connection, id: &str, ch: &NoteChange, now: i64) -> R<NoteRow> {
    // A stale save: what was sent is kept (in its own transaction: the
    // change itself is not made).
    let stale = tx(conn, |c| change(c, id, ch, now))?;
    match stale {
        Ok(n) => Ok(n),
        Err(sent) => {
            // The same stale save sent again (a tab retrying) is kept once.
            let rid = tx(conn, |c| {
                let newest: Option<(i64, String, String)> = c
                    .query_row(
                        "SELECT id, title, body FROM note_revisions WHERE note_id = ?1 AND reason = 'conflict' ORDER BY id DESC LIMIT 1",
                        [id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                match newest {
                    Some((rid, t, b)) if t == sent.title && b == sent.body => Ok(rid),
                    _ => add_revision(c, &sent, "markdown", &ch.by, "conflict", now),
                }
            })?;
            Err(NotebookError::Conflict(rid))
        }
    }
}

/// [`update`]'s change: `Err` with what was sent when the etag is stale.
fn change(c: &Connection, id: &str, ch: &NoteChange, now: i64) -> R<Result<NoteRow, NoteRow>> {
    {
        let cur = get_live(c, id)?;
        let kind = ch.kind.clone().unwrap_or_else(|| cur.kind.clone());
        check_kind(&kind)?;
        if let Some(l) = &ch.lang {
            check_lang(l.as_deref())?;
        }
        let title = ch.title.as_deref().map(clean_title).transpose()?;
        let body = ch.body.as_deref().map(|b| clean_body(&kind, b)).transpose()?;
        let content = (title.is_some() && title.as_deref() != Some(cur.title.as_str()))
            || (body.is_some() && body.as_deref() != Some(cur.body.as_str()))
            || kind != cur.kind;
        if let Some(etag) = &ch.if_match
            && *etag != cur.etag
        {
            let sent = NoteRow { title: title.clone().unwrap_or_else(|| cur.title.clone()), body: body.clone().unwrap_or_else(|| cur.body.clone()), ..cur.clone() };
            return Ok(Err(sent));
        }
        if content {
            if ch.snapshot == Some(RESTORE) {
                add_revision(c, &cur, "markdown", &cur.modified_by, RESTORE, now)?;
            } else if snapshot_due(c, &cur, body.as_deref(), &ch.by, now)? {
                add_revision(c, &cur, "markdown", &cur.modified_by, ch.snapshot.unwrap_or("interval"), now)?;
            }
            let title = title.unwrap_or(cur.title.clone());
            let body = body.unwrap_or(cur.body.clone());
            c.execute(
                "UPDATE notes SET title = ?2, body = ?3, kind = ?4, modified_at = ?5, modified_by = ?6, etag = ?7 WHERE id = ?1",
                params![id, title, body, kind, now, ch.by, new_etag()],
            )?;
            set_links(c, id, &kind, &body)?;
        }
        if let Some(lang) = &ch.lang {
            c.execute("UPDATE notes SET lang = ?2 WHERE id = ?1", params![id, lang])?;
        }
        if let Some(h) = ch.hidden {
            c.execute("UPDATE notes SET hidden = ?2 WHERE id = ?1", params![id, h])?;
        }
        get(c, id).map(Ok)
    }
}

/// The snapshot reason of [`restore_revision`]: always taken.
const RESTORE: &str = "restore";

/// Whether what `cur` holds should become a revision before a save by `by`
/// changes the body to `body` (`None`: unchanged). Due when the last
/// revision is older than [`REVISION_INTERVAL`], when another client
/// (web, android, an agent's token) made the last save, or when the save
/// takes a lot away (a paragraph deleted by mistake). Agents' writes go by
/// the same rule: an agent appending ten times in a minute makes one
/// snapshot, not ten. Never for an empty body (a note with only its title)
/// or a copy of the newest revision: those only clutter the list.
fn snapshot_due(c: &Connection, cur: &NoteRow, body: Option<&str>, by: &str, now: i64) -> R<bool> {
    if cur.body.is_empty() {
        return Ok(false);
    }
    let newest: Option<(String, String)> = c
        .query_row(
            "SELECT title, body FROM note_revisions WHERE note_id = ?1 AND reason != 'conflict' AND format = 'markdown' ORDER BY id DESC LIMIT 1",
            [&cur.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if newest.as_ref().is_some_and(|(t, b)| *t == cur.title && *b == cur.body) {
        return Ok(false);
    }
    let last: Option<i64> = c.query_row("SELECT MAX(created_at) FROM note_revisions WHERE note_id = ?1 AND reason != 'conflict'", [&cur.id], |r| r.get(0))?;
    Ok(last.is_none_or(|t| now - t >= REVISION_INTERVAL) || cur.modified_by != by || body.is_some_and(|b| shrinks(&cur.body, b)))
}

/// Whether a save from `old` to `new` loses a lot: more than
/// [`SHRINK_BYTES`], or more than 30 % (and at least 100 bytes, so typing
/// in a short note does not count).
fn shrinks(old: &str, new: &str) -> bool {
    let lost = old.len().saturating_sub(new.len());
    lost > SHRINK_BYTES || (lost >= 100 && lost * 10 > old.len() * 3)
}

/// A save that takes away more than this (bytes) keeps what was there.
const SHRINK_BYTES: usize = 500;

/// Add text at the end of the note's body (a line of its own, a blank line
/// before it), whatever its etag: what agents and quick capture do.
pub fn append(conn: &Connection, id: &str, text: &str, by: &str, snapshot: Option<&'static str>, now: i64) -> R<NoteRow> {
    tx(conn, |c| {
        let cur = get_live(c, id)?;
        let body = if cur.body.trim().is_empty() { text.to_string() } else { format!("{}\n\n{}", cur.body.trim_end(), text) };
        update(c, id, &NoteChange { body: Some(body), by: by.to_string(), snapshot, ..Default::default() }, now)
    })
}

// ---------------------------------------------------------------------------
// Tree changes
// ---------------------------------------------------------------------------

/// Move one place of a note to `parent` (`None`: the top) at `index`.
pub fn move_entry(conn: &Connection, entry_id: i64, parent: Option<&str>, index: Option<usize>) -> R<EntryRow> {
    tx(conn, |c| {
        let e = entry(c, entry_id)?;
        get_live(c, &e.note_id)?;
        live_parent(c, parent)?;
        if e.parent_id.as_deref() != parent {
            check_cycle(c, &e.note_id, parent)?;
            let taken: bool = c.query_row("SELECT EXISTS (SELECT 1 FROM note_tree WHERE note_id = ?1 AND parent_id IS ?2)", params![e.note_id, parent], |r| r.get(0))?;
            if taken {
                return Err(NotebookError::Exists);
            }
            c.execute("UPDATE note_tree SET parent_id = ?2 WHERE id = ?1", params![entry_id, parent])?;
        }
        place(c, entry_id, parent, index)?;
        entry(c, entry_id)
    })
}

/// Another place for a note (a clone) below `parent`.
pub fn clone_to(conn: &Connection, note: &str, parent: Option<&str>, index: Option<usize>, prefix: Option<&str>) -> R<EntryRow> {
    tx(conn, |c| {
        get_live(c, note)?;
        live_parent(c, parent)?;
        check_cycle(c, note, parent)?;
        let prefix = prefix.map(str::trim).filter(|p| !p.is_empty());
        let id = insert_entry(c, note, parent, index, prefix)?;
        entry(c, id)
    })
}

/// A place's prefix and whether it is shown open.
pub fn set_entry(conn: &Connection, entry_id: i64, prefix: Option<Option<String>>, expanded: Option<bool>) -> R<EntryRow> {
    tx(conn, |c| {
        entry(c, entry_id)?;
        if let Some(p) = prefix {
            let p = p.map(|p| p.trim().to_string()).filter(|p| !p.is_empty());
            if p.as_ref().is_some_and(|p| p.chars().count() > 100) {
                return Err(NotebookError::Invalid("The prefix is too long"));
            }
            c.execute("UPDATE note_tree SET prefix = ?2 WHERE id = ?1", params![entry_id, p])?;
        }
        if let Some(x) = expanded {
            c.execute("UPDATE note_tree SET expanded = ?2 WHERE id = ?1", params![entry_id, x])?;
        }
        entry(c, entry_id)
    })
}

/// Remove one place of a note. Its last live place is not removed: the
/// note goes to the trash instead (returned: the notes trashed; empty when
/// only the place went).
pub fn remove_entry(conn: &Connection, entry_id: i64, now: i64) -> R<Vec<String>> {
    tx(conn, |c| {
        let e = entry(c, entry_id)?;
        get_live(c, &e.note_id)?;
        let live = live_entries(c, &e.note_id)?;
        if !live.iter().any(|l| l.id == entry_id) {
            // A place below a note in the trash: nothing shows it.
            c.execute("DELETE FROM note_tree WHERE id = ?1", [entry_id])?;
            return Ok(Vec::new());
        }
        if live.len() > 1 {
            c.execute("DELETE FROM note_tree WHERE id = ?1", [entry_id])?;
            return Ok(Vec::new());
        }
        trash(c, &e.note_id, now)
    })
}

/// Put the note in the trash, with every note below it that has no live
/// place outside what goes. Returns the notes trashed.
pub fn trash(conn: &Connection, id: &str, now: i64) -> R<Vec<String>> {
    tx(conn, |c| {
        get_live(c, id)?;
        let mut going: HashSet<String> = HashSet::from([id.to_string()]);
        let mut order = vec![id.to_string()];
        // A child goes when none of its live places is outside what goes;
        // one decided later can settle another, so look until nothing changes.
        loop {
            let mut more = Vec::new();
            for parent in &order {
                let mut stmt = c.prepare("SELECT t.note_id FROM note_tree t JOIN notes n ON n.id = t.note_id WHERE t.parent_id = ?1 AND n.trashed_at IS NULL")?;
                for kid in stmt.query_map([parent], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()? {
                    if going.contains(&kid) || more.contains(&kid) {
                        continue;
                    }
                    let elsewhere = live_entries(c, &kid)?.into_iter().any(|e| e.parent_id.as_ref().is_none_or(|p| !going.contains(p)));
                    if !elsewhere {
                        more.push(kid);
                    }
                }
            }
            if more.is_empty() {
                break;
            }
            for m in more {
                going.insert(m.clone());
                order.push(m);
            }
        }
        for n in &order {
            c.execute("UPDATE notes SET trashed_at = ?2, trashed_by = ?3 WHERE id = ?1", params![n, now, id])?;
        }
        Ok(order)
    })
}

/// Bring back a note the user put in the trash, with what it took along.
/// When none of its places is live any more (the parent is gone or in the
/// trash), it comes back at the top. Returns the notes restored.
pub fn restore(conn: &Connection, id: &str) -> R<Vec<String>> {
    tx(conn, |c| {
        let n = get(c, id)?;
        if n.trashed_by.as_deref() != Some(id) {
            return Err(NotebookError::NotInTrash);
        }
        let mut stmt = c.prepare("SELECT id FROM notes WHERE trashed_by = ?1")?;
        let mut ids: Vec<String> = stmt.query_map([id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        c.execute("UPDATE notes SET trashed_at = NULL, trashed_by = NULL WHERE trashed_by = ?1", [id])?;
        // A clone below what comes back that went to the trash with another
        // note (K below P and Q: Q trashed, then P, which took K along)
        // comes back too, with what it took along below it: it has a place
        // again. Notes the user trashed themselves stay in the trash.
        let mut back: HashSet<String> = ids.iter().cloned().collect();
        let mut frontier = ids.clone();
        let mut stmt = c.prepare(
            "SELECT DISTINCT n.id FROM note_tree t JOIN notes n ON n.id = t.note_id
             WHERE t.parent_id = ?1 AND n.trashed_at IS NOT NULL AND n.trashed_by IS NOT n.id",
        )?;
        while let Some(parent) = frontier.pop() {
            let kids: Vec<String> = stmt.query_map([&parent], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
            for k in kids {
                if back.insert(k.clone()) {
                    c.execute("UPDATE notes SET trashed_at = NULL, trashed_by = NULL WHERE id = ?1", [&k])?;
                    frontier.push(k.clone());
                    ids.push(k);
                }
            }
        }
        if live_entries(c, id)?.is_empty() {
            match insert_entry(c, id, None, None, None) {
                Ok(_) => {}
                // A place at the top that was below nothing live: reorder it.
                Err(NotebookError::Exists) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(ids)
    })
}

/// What the user put in the trash (not what it took along), newest first.
pub fn list_trash(conn: &Connection) -> R<Vec<(NoteRow, i64)>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {NOTE_COLS_LIST}, (SELECT COUNT(*) FROM notes o WHERE o.trashed_by = n.id) FROM notes n WHERE n.trashed_by = n.id ORDER BY n.trashed_at DESC"
    ))?;
    let rows = stmt
        .query_map([], |r| Ok((note_row(r)?, r.get(16)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// Delete for good what these trash entries hold. Returns the blobs no row
/// uses any more (remove them from the store).
pub fn purge(conn: &Connection, roots: &[String]) -> R<Vec<String>> {
    tx(conn, |c| {
        let mut shas = Vec::new();
        for root in roots {
            let mut stmt = c.prepare("SELECT a.sha256 FROM note_attachments a JOIN notes n ON n.id = a.note_id WHERE n.trashed_by = ?1")?;
            shas.extend(stmt.query_map([root], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?);
            c.execute("DELETE FROM notes WHERE trashed_by = ?1", [root])?;
        }
        Ok(crate::files::db::release(c, &shas)?)
    })
}

/// Empty the trash: all of it, or the entries `only` names.
pub fn empty_trash(conn: &Connection, only: Option<&[String]>) -> R<Vec<String>> {
    tx(conn, |c| {
        let roots: Vec<String> = list_trash(c)?.into_iter().map(|(n, _)| n.id).collect();
        let ids = match only {
            Some(only) => {
                if only.iter().any(|id| !roots.contains(id)) {
                    return Err(NotebookError::NotInTrash);
                }
                only.to_vec()
            }
            None => roots,
        };
        purge(c, &ids)
    })
}

// ---------------------------------------------------------------------------
// Links
// ---------------------------------------------------------------------------

/// Write the note's links again from its body.
fn set_links(conn: &Connection, id: &str, kind: &str, body: &str) -> R<()> {
    conn.execute("DELETE FROM note_links WHERE from_note = ?1", [id])?;
    if kind != "text" {
        return Ok(());
    }
    let mut targets: HashSet<String> = HashSet::new();
    for t in links::extract(body) {
        match t {
            links::Target::Id(to) => {
                targets.insert(to);
            }
            links::Target::Title(title) => {
                let found: Option<String> = conn
                    .query_row(
                        "SELECT id FROM notes WHERE trashed_at IS NULL AND title = ?1 COLLATE NOCASE ORDER BY modified_at DESC LIMIT 1",
                        [&title],
                        |r| r.get(0),
                    )
                    .optional()?;
                if let Some(to) = found {
                    targets.insert(to);
                }
            }
        }
    }
    targets.remove(id);
    for to in targets {
        conn.execute("INSERT OR IGNORE INTO note_links (from_note, to_note) VALUES (?1, ?2)", params![id, to])?;
    }
    Ok(())
}

/// Live notes whose bodies link to `id`, newest change first.
pub fn backlinks(conn: &Connection, id: &str) -> R<Vec<NoteRow>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {NOTE_COLS_LIST} FROM note_links l JOIN notes n ON n.id = l.from_note WHERE l.to_note = ?1 AND n.trashed_at IS NULL ORDER BY n.modified_at DESC"
    ))?;
    let rows = stmt.query_map([id], note_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// The notes `id` links to.
#[cfg(test)]
pub fn outgoing(conn: &Connection, id: &str) -> R<Vec<String>> {
    let mut stmt = conn.prepare("SELECT to_note FROM note_links WHERE from_note = ?1 ORDER BY to_note")?;
    let rows = stmt.query_map([id], |r| r.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

// ---------------------------------------------------------------------------
// Revisions
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct RevisionRow {
    pub id: i64,
    pub note_id: String,
    pub title: String,
    /// Empty in [`revisions`] (a list), the text in [`revision`].
    pub body: String,
    /// The body's length in bytes.
    pub size: i64,
    pub format: String,
    pub created_at: i64,
    pub created_by: String,
    pub reason: String,
    pub pinned: bool,
}

fn revision_row(r: &rusqlite::Row) -> rusqlite::Result<RevisionRow> {
    Ok(RevisionRow {
        id: r.get(0)?,
        note_id: r.get(1)?,
        title: r.get(2)?,
        body: r.get(3)?,
        format: r.get(4)?,
        created_at: r.get(5)?,
        created_by: r.get(6)?,
        reason: r.get(7)?,
        pinned: r.get(8)?,
        size: r.get(9)?,
    })
}

const REV_COLS: &str = "id, note_id, title, body, format, created_at, created_by, reason, pinned, length(CAST(body AS BLOB))";
/// [`REV_COLS`] without the bodies: a list (a note may have hundreds of
/// revisions of a large body).
const REV_LIST_COLS: &str = "id, note_id, title, '', format, created_at, created_by, reason, pinned, length(CAST(body AS BLOB))";

/// The note's revisions, newest first, without their bodies (only sizes).
pub fn revisions(conn: &Connection, note: &str) -> R<Vec<RevisionRow>> {
    get(conn, note)?;
    let mut stmt = conn.prepare(&format!("SELECT {REV_LIST_COLS} FROM note_revisions WHERE note_id = ?1 ORDER BY id DESC"))?;
    let rows = stmt.query_map([note], revision_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub fn revision(conn: &Connection, note: &str, id: i64) -> R<RevisionRow> {
    conn.query_row(&format!("SELECT {REV_COLS} FROM note_revisions WHERE note_id = ?1 AND id = ?2"), params![note, id], revision_row)
        .optional()?
        .ok_or(NotebookError::NotFound)
}

/// Make a revision the note's text again (what is there now is kept as a
/// revision first).
pub fn restore_revision(conn: &Connection, note: &str, id: i64, by: &str, now: i64) -> R<NoteRow> {
    tx(conn, |c| {
        let rev = revision(c, note, id)?;
        if rev.format != "markdown" {
            return Err(NotebookError::Invalid("This revision is an imported original, kept to look at"));
        }
        update(c, note, &NoteChange { title: Some(rev.title), body: Some(rev.body), by: by.to_string(), snapshot: Some(RESTORE), ..Default::default() }, now)
    })
}

pub fn pin_revision(conn: &Connection, note: &str, id: i64, pinned: bool) -> R<RevisionRow> {
    revision(conn, note, id)?;
    conn.execute("UPDATE note_revisions SET pinned = ?3 WHERE note_id = ?1 AND id = ?2", params![note, id, pinned])?;
    revision(conn, note, id)
}

// ---------------------------------------------------------------------------
// Tags and attributes
// ---------------------------------------------------------------------------

pub fn set_tag(conn: &Connection, id: &str, tag_id: &str, on: bool) -> R<()> {
    get_live(conn, id)?;
    let exists: bool = conn.query_row("SELECT EXISTS (SELECT 1 FROM tags WHERE id = ?1)", [tag_id], |r| r.get(0))?;
    if !exists {
        return Err(NotebookError::NotFound);
    }
    if on {
        conn.execute("INSERT OR IGNORE INTO note_tags (note_id, tag_id) VALUES (?1, ?2)", params![id, tag_id])?;
    } else {
        conn.execute("DELETE FROM note_tags WHERE note_id = ?1 AND tag_id = ?2", params![id, tag_id])?;
    }
    Ok(())
}

/// The tags of these notes.
pub fn tags_of(conn: &Connection, ids: &[String]) -> R<HashMap<String, Vec<MessageTag>>> {
    let mut out: HashMap<String, Vec<MessageTag>> = HashMap::new();
    let mut stmt = conn.prepare(
        "SELECT nt.note_id, t.id, t.name, t.color, t.keyword FROM note_tags nt JOIN tags t ON t.id = nt.tag_id WHERE nt.note_id = ?1 ORDER BY t.name COLLATE NOCASE",
    )?;
    for id in ids {
        let rows = stmt
            .query_map([id], |r| Ok((r.get::<_, String>(0)?, MessageTag { id: r.get(1)?, name: r.get(2)?, color: r.get(3)?, keyword: r.get(4)? })))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (n, t) in rows {
            out.entry(n).or_default().push(t);
        }
    }
    Ok(out)
}

/// Notes with this tag (live).
pub fn with_tag(conn: &Connection, tag_id: &str) -> R<HashSet<String>> {
    let mut stmt = conn.prepare("SELECT nt.note_id FROM note_tags nt JOIN notes n ON n.id = nt.note_id WHERE nt.tag_id = ?1 AND n.trashed_at IS NULL")?;
    let ids = stmt.query_map([tag_id], |r| r.get(0))?.collect::<rusqlite::Result<HashSet<String>>>()?;
    Ok(ids)
}

/// A tag merged into another (`tag_jobs`): its notes get the other one.
pub fn merge_tag(conn: &Connection, from: &str, into: &str) -> Result<(), String> {
    conn.execute("INSERT OR IGNORE INTO note_tags (note_id, tag_id) SELECT note_id, ?2 FROM note_tags WHERE tag_id = ?1", params![from, into])
        .map(|_| ())
        .map_err(|e| format!("Failed to move note tags: {e}"))
}

#[derive(Debug, Clone, PartialEq)]
pub struct Attribute {
    pub kind: String,
    pub name: String,
    pub value: String,
}

pub fn attributes(conn: &Connection, id: &str) -> R<Vec<Attribute>> {
    let mut stmt = conn.prepare("SELECT kind, name, value FROM note_attributes WHERE note_id = ?1 ORDER BY position, id")?;
    let rows = stmt.query_map([id], |r| Ok(Attribute { kind: r.get(0)?, name: r.get(1)?, value: r.get(2)? }))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub fn add_attribute(conn: &Connection, id: &str, a: &Attribute, position: i64) -> R<()> {
    conn.execute(
        "INSERT INTO note_attributes (note_id, kind, name, value, position) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![id, a.kind, a.name, a.value, position],
    )?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Icons and templates (labels in `note_attributes`)
// ---------------------------------------------------------------------------

/// The label holding a note's emoji icon.
pub const ICON: &str = "iconEmoji";
/// Trilium's label for a note's icon (a boxicons class, `bx bx-folder`).
pub const ICON_CLASS: &str = "iconClass";
/// Trilium's label marking a template (New note from template).
pub const TEMPLATE: &str = "template";
/// The template new day notes are made from (one note at most).
pub const DAY_TEMPLATE: &str = "dayTemplate";
/// Most notes one copy of a template makes (itself and what is below it).
pub const MAX_TEMPLATE_NOTES: usize = 500;

/// Labels a copy from a template does not take: what makes the template
/// one, and the journal's.
const NOT_COPIED: &[&str] = &[TEMPLATE, DAY_TEMPLATE, "dateNote", "monthNote", "yearNote", "calendarRoot", "workspace"];

/// An icon as stored: an emoji (a short sequence of characters, not plain
/// ASCII text), no spaces or control characters.
pub fn clean_icon(icon: &str) -> R<String> {
    let icon = icon.trim();
    if icon.is_empty() || icon.len() > 32 || icon.is_ascii() || icon.chars().any(|c| c.is_control() || c.is_whitespace() || matches!(c, '<' | '>' | '&' | '"')) {
        return Err(NotebookError::Invalid("An icon is one emoji"));
    }
    Ok(icon.to_string())
}

/// Some of Trilium's boxicons as emoji (`bx bx-folder` → 📁); others show
/// the default icon.
pub fn boxicon_emoji(class: &str) -> Option<&'static str> {
    let name = class.split_whitespace().find_map(|w| w.strip_prefix("bx-").or_else(|| w.strip_prefix("bxs-")).or_else(|| w.strip_prefix("bxl-")))?;
    Some(match name {
        "folder" => "📁",
        "folder-open" => "📂",
        "book" | "book-open" | "book-bookmark" => "📖",
        "calendar" | "calendar-event" | "calendar-check" => "📅",
        "star" => "⭐",
        "heart" => "❤️",
        "home" | "home-alt" | "home-heart" => "🏠",
        "bulb" => "💡",
        "code" | "code-alt" | "code-block" | "terminal" => "💻",
        "check-square" | "checkbox-checked" | "task" => "✅",
        "music" => "🎵",
        "camera" => "📷",
        "image" | "image-alt" | "photo-album" => "🖼️",
        "user" | "user-circle" => "👤",
        "group" => "👥",
        "cog" => "⚙️",
        "wrench" => "🔧",
        "cart" | "cart-alt" => "🛒",
        "map" | "map-alt" => "🗺️",
        "world" | "globe" => "🌍",
        "link" | "link-alt" => "🔗",
        "lock" | "lock-alt" => "🔒",
        "bookmark" => "🔖",
        "pin" => "📌",
        "envelope" => "✉️",
        "phone" => "📞",
        "dollar" | "dollar-circle" | "wallet" => "💰",
        "car" => "🚗",
        "plane" => "✈️",
        "restaurant" | "dish" | "bowl-hot" => "🍽️",
        "archive" | "box" => "📦",
        "trash" => "🗑️",
        "flag" => "🚩",
        "pencil" | "edit" => "✏️",
        "search" => "🔍",
        "chart" | "bar-chart-alt-2" | "line-chart" => "📊",
        _ => return None,
    })
}

/// A note's icon from its attributes: its emoji, else its Trilium icon
/// when it has an emoji like it.
pub fn icon_of(attrs: &[Attribute]) -> Option<String> {
    let label = |name: &str| attrs.iter().find(|a| a.kind == "label" && a.name == name).map(|a| a.value.as_str());
    label(ICON).filter(|v| !v.is_empty()).map(str::to_string).or_else(|| label(ICON_CLASS).and_then(boxicon_emoji).map(str::to_string))
}

/// The icons of these notes (those that have one).
pub fn icons_of(conn: &Connection, ids: &[String]) -> R<HashMap<String, String>> {
    let mut out = HashMap::new();
    let mut stmt = conn.prepare("SELECT kind, name, value FROM note_attributes WHERE note_id = ?1 AND name IN (?2, ?3) ORDER BY position, id")?;
    for id in ids {
        if out.contains_key(id) {
            continue;
        }
        let attrs = stmt.query_map(params![id, ICON, ICON_CLASS], |r| Ok(Attribute { kind: r.get(0)?, name: r.get(1)?, value: r.get(2)? }))?.collect::<rusqlite::Result<Vec<_>>>()?;
        if let Some(icon) = icon_of(&attrs) {
            out.insert(id.clone(), icon);
        }
    }
    Ok(out)
}

/// Whether the note has this label.
pub fn has_label(conn: &Connection, id: &str, name: &str) -> R<bool> {
    Ok(conn.query_row("SELECT EXISTS (SELECT 1 FROM note_attributes WHERE note_id = ?1 AND kind = 'label' AND name = ?2)", params![id, name], |r| r.get(0))?)
}

/// Put a label on a note with this value, or take it off (`None`); a label
/// of that name there already is replaced.
pub fn set_label(conn: &Connection, id: &str, name: &str, value: Option<&str>) -> R<()> {
    tx(conn, |c| {
        get_live(c, id)?;
        c.execute("DELETE FROM note_attributes WHERE note_id = ?1 AND kind = 'label' AND name = ?2", params![id, name])?;
        if let Some(v) = value {
            let position: i64 = c.query_row("SELECT COALESCE(MAX(position) + 1, 0) FROM note_attributes WHERE note_id = ?1", [id], |r| r.get(0))?;
            add_attribute(c, id, &Attribute { kind: "label".into(), name: name.into(), value: v.into() }, position)?;
        }
        Ok(())
    })
}

/// A note's icon set (an emoji) or removed (`None`: its Trilium icon goes too).
pub fn set_icon(conn: &Connection, id: &str, icon: Option<&str>) -> R<()> {
    let icon = icon.map(clean_icon).transpose()?;
    tx(conn, |c| {
        set_label(c, id, ICON, icon.as_deref())?;
        if icon.is_none() {
            set_label(c, id, ICON_CLASS, None)?;
        }
        Ok(())
    })
}

/// Mark a note as a template or not. `day`: the template of new day notes
/// (only one note is; marking it makes it a template too).
pub fn set_template(conn: &Connection, id: &str, template: Option<bool>, day: Option<bool>) -> R<()> {
    tx(conn, |c| {
        get_live(c, id)?;
        if let Some(on) = template {
            set_label(c, id, TEMPLATE, on.then_some(""))?;
            if !on {
                set_label(c, id, DAY_TEMPLATE, None)?;
            }
        }
        if let Some(on) = day {
            if on {
                c.execute("DELETE FROM note_attributes WHERE kind = 'label' AND name = ?1 AND note_id != ?2", params![DAY_TEMPLATE, id])?;
                if !has_label(c, id, TEMPLATE)? {
                    set_label(c, id, TEMPLATE, Some(""))?;
                }
            }
            set_label(c, id, DAY_TEMPLATE, on.then_some(""))?;
        }
        Ok(())
    })
}

/// The live templates, by title, each with whether it is the day notes' one.
pub fn templates(conn: &Connection) -> R<Vec<(NoteRow, bool)>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {NOTE_COLS_LIST}, EXISTS (SELECT 1 FROM note_attributes d WHERE d.note_id = n.id AND d.kind = 'label' AND d.name = ?2)
         FROM notes n WHERE n.trashed_at IS NULL
           AND EXISTS (SELECT 1 FROM note_attributes a WHERE a.note_id = n.id AND a.kind = 'label' AND a.name = ?1)
         ORDER BY n.title COLLATE NOCASE, n.id"
    ))?;
    let rows = stmt.query_map(params![TEMPLATE, DAY_TEMPLATE], |r| Ok((note_row(r)?, r.get(16)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// The template new day notes are made from, when one is marked.
pub fn day_template(conn: &Connection) -> R<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT n.id FROM note_attributes a JOIN notes n ON n.id = a.note_id WHERE a.kind = 'label' AND a.name = ?1 AND n.trashed_at IS NULL ORDER BY a.id LIMIT 1",
            [DAY_TEMPLATE],
            |r| r.get(0),
        )
        .optional()?)
}

/// Where a copy goes: below `parent` (the top: `None`) at `index` (the end:
/// `None`), with this prefix there.
#[derive(Clone, Copy)]
struct CopyPlace<'a> {
    parent: Option<&'a str>,
    index: Option<usize>,
    prefix: Option<&'a str>,
}

/// One note copied from a template's note: text, kind, icon and other
/// labels, tags and attachments (sharing their blobs).
fn copy_one(c: &Connection, src: &NoteRow, at: CopyPlace, title: String, by: &str, now: i64) -> R<NoteRow> {
    let n = create(
        c,
        &NewNote {
            parent: at.parent.map(str::to_string),
            index: at.index,
            title,
            body: src.body.clone(),
            kind: Some(src.kind.clone()),
            lang: src.lang.clone(),
            by: by.to_string(),
            source_type: Some(src.source_type.clone()),
            ..Default::default()
        },
        now,
    )?;
    if let Some(p) = at.prefix.map(str::trim).filter(|p| !p.is_empty()) {
        c.execute("UPDATE note_tree SET prefix = ?2 WHERE note_id = ?1", params![n.id, p])?;
    }
    let mut position = 0;
    for a in attributes(c, &src.id)? {
        if a.kind == "label" && NOT_COPIED.contains(&a.name.as_str()) {
            continue;
        }
        add_attribute(c, &n.id, &a, position)?;
        position += 1;
    }
    c.execute("INSERT OR IGNORE INTO note_tags (note_id, tag_id) SELECT ?2, tag_id FROM note_tags WHERE note_id = ?1", params![src.id, n.id])?;
    let mut body = n.body.clone();
    for a in attachments_of(c, &src.id)? {
        let copy = add_attachment(c, NewAttachment { note: &n.id, id: None, name: &a.name, mime: &a.mime, sha256: &a.sha256, size: a.size as u64, by }, None, now)?;
        body = replace_attachment(&body, &a.id, &copy.id);
    }
    if body != n.body {
        c.execute("UPDATE notes SET body = ?2 WHERE id = ?1", params![n.id, body])?;
    }
    get(c, &n.id)
}

/// `attachment:<from>` in a body as `attachment:<to>` (not where `from` is
/// only the start of a longer id).
fn replace_attachment(body: &str, from: &str, to: &str) -> String {
    let needle = format!("attachment:{from}");
    let mut out = String::with_capacity(body.len());
    let mut rest = body;
    while let Some(i) = rest.find(&needle) {
        let end = i + needle.len();
        let whole = !rest[end..].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        out.push_str(&rest[..i]);
        if whole {
            out.push_str("attachment:");
            out.push_str(to);
        } else {
            out.push_str(&needle);
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// A new note made from a template, as Trilium does: its text, icon, tags,
/// labels and attachments, and a copy of every note below it (a note met
/// twice below it, a clone, is cloned in the copy too). `title`: none or
/// empty takes the template's.
pub fn create_from_template(conn: &Connection, template: &str, parent: Option<&str>, index: Option<usize>, title: Option<&str>, by: &str, now: i64) -> R<NoteRow> {
    tx(conn, |c| {
        let tpl = get_live(c, template)?;
        let title = title.map(str::trim).filter(|t| !t.is_empty()).map_or_else(|| tpl.title.clone(), str::to_string);
        let root = copy_one(c, &tpl, CopyPlace { parent, index, prefix: None }, title, by, now)?;
        // Template note → its copy; the copies (a new note may sit below the template itself).
        let mut copied: HashMap<String, String> = HashMap::from([(tpl.id.clone(), root.id.clone())]);
        let mut made: HashSet<String> = HashSet::from([root.id.clone()]);
        // Level by level, so a clone is first copied where the template shows it first.
        let mut queue = std::collections::VecDeque::from([(tpl.id.clone(), root.id.clone())]);
        while let Some((from, to)) = queue.pop_front() {
            for k in children(c, Some(&from))? {
                if made.contains(&k.note.id) {
                    continue;
                }
                if let Some(existing) = copied.get(&k.note.id) {
                    match clone_to(c, existing, Some(&to), None, k.entry.prefix.as_deref()) {
                        Ok(_) | Err(NotebookError::Exists | NotebookError::Cycle) => {}
                        Err(e) => return Err(e),
                    }
                    continue;
                }
                if copied.len() >= MAX_TEMPLATE_NOTES {
                    return Err(NotebookError::Invalid("The template has too many notes below it"));
                }
                let src = get(c, &k.note.id)?;
                let n = copy_one(c, &src, CopyPlace { parent: Some(&to), index: None, prefix: k.entry.prefix.as_deref() }, src.title.clone(), by, now)?;
                copied.insert(src.id.clone(), n.id.clone());
                made.insert(n.id.clone());
                queue.push_back((src.id, n.id));
            }
        }
        get(c, &root.id)
    })
}

// ---------------------------------------------------------------------------
// Attachments
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct AttachmentRow {
    pub id: String,
    pub note_id: String,
    pub name: String,
    pub mime: String,
    pub size: i64,
    pub sha256: String,
    pub created_at: i64,
    pub created_by: String,
}

fn attachment_row(r: &rusqlite::Row) -> rusqlite::Result<AttachmentRow> {
    Ok(AttachmentRow {
        id: r.get(0)?,
        note_id: r.get(1)?,
        name: r.get(2)?,
        mime: r.get(3)?,
        size: r.get(4)?,
        sha256: r.get(5)?,
        created_at: r.get(6)?,
        created_by: r.get(7)?,
    })
}

const ATT_COLS: &str = "id, note_id, name, mime, size, sha256, created_at, created_by";

/// A new attachment: its bytes are the blob `sha256`, placed in the store already.
#[derive(Debug, Clone, Copy)]
pub struct NewAttachment<'a> {
    pub note: &'a str,
    /// A given id (an import's links name it already).
    pub id: Option<&'a str>,
    pub name: &'a str,
    pub mime: &'a str,
    pub sha256: &'a str,
    pub size: u64,
    pub by: &'a str,
}

/// Record an attachment, checked against the quota when its blob is new.
pub fn add_attachment(conn: &Connection, a: NewAttachment, quota: Option<u64>, now: i64) -> R<AttachmentRow> {
    tx(conn, |c| {
        get_live(c, a.note)?;
        crate::files::db::use_blob(c, a.sha256, a.size, quota, now)?;
        let id = a.id.map(str::to_string).unwrap_or_else(new_id);
        c.execute(
            "INSERT INTO note_attachments (id, note_id, name, mime, size, sha256, created_at, created_by) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![id, a.note, a.name, a.mime, a.size as i64, a.sha256, now, a.by],
        )?;
        attachment(c, &id)
    })
}

pub fn attachment(conn: &Connection, id: &str) -> R<AttachmentRow> {
    conn.query_row(&format!("SELECT {ATT_COLS} FROM note_attachments WHERE id = ?1"), [id], attachment_row).optional()?.ok_or(NotebookError::NotFound)
}

pub fn attachments_of(conn: &Connection, note: &str) -> R<Vec<AttachmentRow>> {
    let mut stmt = conn.prepare(&format!("SELECT {ATT_COLS} FROM note_attachments WHERE note_id = ?1 ORDER BY created_at, id"))?;
    let rows = stmt.query_map([note], attachment_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// Delete an attachment. Returns the blobs to remove.
pub fn delete_attachment(conn: &Connection, id: &str) -> R<Vec<String>> {
    tx(conn, |c| {
        let a = attachment(c, id)?;
        get_live(c, &a.note_id)?;
        c.execute("DELETE FROM note_attachments WHERE id = ?1", [id])?;
        Ok(crate::files::db::release(c, &[a.sha256])?)
    })
}

// ---------------------------------------------------------------------------
// Journal
// ---------------------------------------------------------------------------

pub const JOURNAL_KEY: &str = "journal_root";

/// A day as `YYYY-MM-DD`, checked.
pub fn parse_date(date: &str) -> R<chrono::NaiveDate> {
    chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").map_err(|_| NotebookError::Invalid("Not a date (YYYY-MM-DD)"))
}

fn meta(conn: &Connection, key: &str) -> R<Option<String>> {
    Ok(conn.query_row("SELECT value FROM notebook_meta WHERE key = ?1", [key], |r| r.get(0)).optional()?)
}

pub fn set_meta(conn: &Connection, key: &str, value: &str) -> R<()> {
    conn.execute("INSERT INTO notebook_meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", params![key, value])?;
    Ok(())
}

/// The live note `key` names, if any.
fn mapped(conn: &Connection, key: &str) -> R<Option<String>> {
    let id: Option<String> = conn.query_row("SELECT note_id FROM notebook_dates WHERE key = ?1", [key], |r| r.get(0)).optional()?;
    Ok(match id {
        Some(id) if get(conn, &id).is_ok_and(|n| n.trashed_at.is_none()) => Some(id),
        _ => None,
    })
}

fn map_date(conn: &Connection, key: &str, note: &str) -> R<()> {
    conn.execute("INSERT INTO notebook_dates (key, note_id) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET note_id = excluded.note_id", params![key, note])?;
    Ok(())
}

/// The note a date key (`2026`, `2026-12`, `2026-12-16`) maps to, when it is
/// not in the trash.
pub fn date_key_note(conn: &Connection, key: &str) -> R<Option<String>> {
    mapped(conn, key)
}

/// The journal's top note, when there is one (not in the trash).
pub fn journal_root_id(conn: &Connection) -> R<Option<String>> {
    Ok(meta(conn, JOURNAL_KEY)?.filter(|id| get(conn, id).is_ok_and(|n| n.trashed_at.is_none())))
}

/// The journal's top note (`Journal`), made when there is none (or it is in
/// the trash).
pub fn journal_root(conn: &Connection, title: &str, now: i64) -> R<String> {
    if let Some(id) = meta(conn, JOURNAL_KEY)?
        && get(conn, &id).is_ok_and(|n| n.trashed_at.is_none())
    {
        return Ok(id);
    }
    let n = create(conn, &NewNote { title: title.to_string(), by: "web".into(), ..Default::default() }, now)?;
    set_meta(conn, JOURNAL_KEY, &n.id)?;
    Ok(n.id)
}

/// The day note of `date` when there is one.
pub fn day_note(conn: &Connection, date: &str) -> R<Option<NoteRow>> {
    parse_date(date)?;
    mapped(conn, date)?.map(|id| get(conn, &id)).transpose()
}

/// Titles of the journal's levels: the year, the month ("12 - December"),
/// the day ("16 - Wednesday"), as Trilium names them.
pub fn day_titles(d: chrono::NaiveDate) -> (String, String, String) {
    use chrono::Datelike;
    (d.format("%Y").to_string(), format!("{:02} - {}", d.month(), d.format("%B")), format!("{:02} - {}", d.day(), d.format("%A")))
}

/// The day note of `date`, made (with its year and month notes under the
/// journal's top note) when there is none; from the day template when a
/// note is marked as that ([`DAY_TEMPLATE`]).
pub fn day_note_or_create(conn: &Connection, date: &str, journal_title: &str, by: &str, now: i64) -> R<(NoteRow, bool)> {
    day_note_or_create_with(conn, date, journal_title, by, now, true)
}

/// [`day_note_or_create`], a new day note made from the day template only
/// when `template` (an agent's is not when the template has hidden parts).
pub fn day_note_or_create_with(conn: &Connection, date: &str, journal_title: &str, by: &str, now: i64, template: bool) -> R<(NoteRow, bool)> {
    let d = parse_date(date)?;
    tx(conn, |c| {
        if let Some(id) = mapped(c, date)? {
            return Ok((get(c, &id)?, false));
        }
        let (yt, mt, dt) = day_titles(d);
        let year_key = &date[..4];
        let month_key = &date[..7];
        let year = match mapped(c, year_key)? {
            Some(id) => id,
            None => {
                let root = journal_root(c, journal_title, now)?;
                let index = date_position(c, &root, year_key)?;
                let n = create(c, &NewNote { parent: Some(root), index, title: yt, by: by.to_string(), ..Default::default() }, now)?;
                map_date(c, year_key, &n.id)?;
                n.id
            }
        };
        let month = match mapped(c, month_key)? {
            Some(id) => id,
            None => {
                let index = date_position(c, &year, month_key)?;
                let n = create(c, &NewNote { parent: Some(year), index, title: mt, by: by.to_string(), ..Default::default() }, now)?;
                map_date(c, month_key, &n.id)?;
                n.id
            }
        };
        let index = date_position(c, &month, date)?;
        // A day template marked: the new day note is made from it.
        let n = match day_template(c)?.filter(|_| template) {
            Some(tpl) => create_from_template(c, &tpl, Some(&month), index, Some(&dt), by, now)?,
            None => create(c, &NewNote { parent: Some(month), index, title: dt, by: by.to_string(), ..Default::default() }, now)?,
        };
        map_date(c, date, &n.id)?;
        Ok((n, true))
    })
}

/// Where a new year, month or day note goes below `parent`: before the
/// first one of a later date of the same kind, so the journal stays in date
/// order (as Trilium's sorted calendar) when a day before the last one is
/// added; at the end when there is none.
fn date_position(conn: &Connection, parent: &str, key: &str) -> R<Option<usize>> {
    let mut stmt = conn.prepare(
        "SELECT (SELECT d.key FROM notebook_dates d WHERE d.note_id = t.note_id AND length(d.key) = ?2 LIMIT 1)
         FROM note_tree t JOIN notes n ON n.id = t.note_id
         WHERE t.parent_id = ?1 AND n.trashed_at IS NULL ORDER BY t.position, t.id",
    )?;
    let keys = stmt.query_map(params![parent, key.len() as i64], |r| r.get::<_, Option<String>>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(keys.iter().position(|k| k.as_deref().is_some_and(|k| k > key)))
}

/// Map a date key to an existing note (an import's `dateNote` labels).
pub fn set_date_note(conn: &Connection, key: &str, note: &str) -> R<()> {
    map_date(conn, key, note)
}

/// Days between `from` and `to` (inclusive) that have a day note.
pub fn days_with_notes(conn: &Connection, from: &str, to: &str) -> R<Vec<(String, String)>> {
    parse_date(from)?;
    parse_date(to)?;
    let mut stmt = conn.prepare(
        "SELECT d.key, d.note_id FROM notebook_dates d JOIN notes n ON n.id = d.note_id
         WHERE length(d.key) = 10 AND d.key >= ?1 AND d.key <= ?2 AND n.trashed_at IS NULL ORDER BY d.key",
    )?;
    let rows = stmt.query_map(params![from, to], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// The date a note is the day note of.
pub fn date_of(conn: &Connection, note: &str) -> R<Option<String>> {
    Ok(conn.query_row("SELECT key FROM notebook_dates WHERE note_id = ?1 AND length(key) = 10 LIMIT 1", [note], |r| r.get(0)).optional()?)
}

// ---------------------------------------------------------------------------
// Maintenance and the search index's view
// ---------------------------------------------------------------------------

#[derive(Debug, Default, PartialEq)]
pub struct Maintained {
    pub revisions: usize,
    pub purged: usize,
    pub blobs: Vec<String>,
    /// Notes cleaned of theme colours ([`strip_theme_colours()`]).
    pub colours: usize,
}

/// Set once the notes imported before theme colours were dropped have been
/// cleaned of them.
pub const THEME_COLOURS_KEY: &str = "theme_colours_cleaned";

/// Drop theme colours ([`sanitize::is_theme_colour`]) from every
/// note that has them, once per notebook: what the Trilium import kept
/// before it dropped them itself. What was there is kept first as a pinned
/// `colours` revision; the note keeps its modified time (nobody edited it)
/// and gets a new etag, so an open editor sees the change.
pub fn strip_theme_colours(conn: &Connection, now: i64) -> R<usize> {
    if meta(conn, THEME_COLOURS_KEY)?.is_some() {
        return Ok(0);
    }
    let mut stmt = conn.prepare(
        "SELECT id FROM notes WHERE protected = 0 AND kind = 'text' AND body LIKE '%style%'",
    )?;
    let ids: Vec<String> = stmt.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    tx(conn, |c| {
        let mut done = 0;
        for id in &ids {
            let cur = get(c, id)?;
            let std::borrow::Cow::Owned(clean) = sanitize::strip_theme_colours(&cur.body) else { continue };
            let rid = add_revision(c, &cur, "markdown", &cur.modified_by, "colours", now)?;
            c.execute("UPDATE note_revisions SET pinned = 1 WHERE id = ?1", [rid])?;
            c.execute("UPDATE notes SET body = ?2, etag = ?3 WHERE id = ?1", params![id, clean, new_etag()])?;
            done += 1;
        }
        set_meta(c, THEME_COLOURS_KEY, &now.to_string())?;
        Ok(done)
    })
}

/// Conflict revisions (stale saves) kept per note, the newest.
pub const MAX_CONFLICTS: usize = 20;
/// Days a conflict revision is kept (unless pinned).
pub const CONFLICT_DAYS: i64 = 30;

/// Which of a note's conflict revisions (newest first) go: those older than
/// [`CONFLICT_DAYS`] and those beyond the newest [`MAX_CONFLICTS`]. Unlike
/// Files, where a conflict version stays until the file goes, a note's
/// conflicts age out: a tab left open on an old copy can make one with
/// every autosave, and a month is long enough to notice one.
fn conflicts_to_prune(conflicts: &[RevisionRow], now: i64) -> Vec<i64> {
    let day = crate::files::retention::DAY;
    conflicts.iter().enumerate().filter(|(rank, r)| *rank >= MAX_CONFLICTS || now - r.created_at >= CONFLICT_DAYS * day).map(|(_, r)| r.id).collect()
}

/// Prune old revisions (as Files versions) and delete what has been in the
/// trash for `crate::files::retention::TRASH_DAYS`.
pub fn maintain(conn: &Connection, now: i64) -> R<Maintained> {
    use crate::files::retention;
    let mut stmt = conn.prepare("SELECT DISTINCT note_id FROM note_revisions")?;
    let notes: Vec<String> = stmt.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    let mut drop = Vec::new();
    for n in notes {
        let (conflicts, saves): (Vec<RevisionRow>, Vec<RevisionRow>) = revisions(conn, &n)?.into_iter().partition(|r| r.reason == "conflict" && !r.pinned);
        drop.extend(conflicts_to_prune(&conflicts, now));
        let revs: Vec<crate::files::db::VersionRow> = saves
            .into_iter()
            .map(|r| crate::files::db::VersionRow {
                id: r.id,
                file_id: 0,
                sha256: String::new(),
                size: 0,
                created_at: r.created_at,
                created_by: r.created_by,
                note: None,
                pinned: r.pinned || r.format != "markdown",
                conflict: false,
                base_version_id: None,
            })
            .collect();
        drop.extend(retention::prune_plan(&revs, None, now));
    }
    tx(conn, |c| {
        for id in &drop {
            c.execute("DELETE FROM note_revisions WHERE id = ?1", [id])?;
        }
        Ok(())
    })?;
    let mut stmt = conn.prepare("SELECT id FROM notes WHERE trashed_by = id AND trashed_at < ?1")?;
    let old: Vec<String> = stmt.query_map([now - retention::TRASH_DAYS * retention::DAY], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    let blobs = purge(conn, &old)?;
    let colours = strip_theme_colours(conn, now)?;
    Ok(Maintained { revisions: drop.len(), purged: old.len(), blobs, colours })
}

/// What the search index holds of a note.
#[derive(Debug, Clone, PartialEq)]
pub struct IndexDoc {
    pub id: String,
    pub title: String,
    pub body: String,
    pub tags: Vec<String>,
    pub modified_at: i64,
}

/// Live, unprotected notes and their signature (etag and tag ids): what
/// the index should hold.
pub fn index_sigs(conn: &Connection) -> R<HashMap<String, String>> {
    let mut stmt = conn.prepare(
        "SELECT n.id, n.etag || '|' || COALESCE((SELECT group_concat(tag_id, ',') FROM (SELECT tag_id FROM note_tags WHERE note_id = n.id ORDER BY tag_id)), '')
         FROM notes n WHERE n.trashed_at IS NULL AND n.protected = 0",
    )?;
    let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<HashMap<_, _>>>()?;
    Ok(rows)
}

pub fn index_docs(conn: &Connection, ids: &[String]) -> R<Vec<IndexDoc>> {
    let tags = tags_of(conn, ids)?;
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        let Ok(n) = get(conn, id) else { continue };
        out.push(IndexDoc {
            id: n.id.clone(),
            title: n.title,
            body: n.body,
            tags: tags.get(id).map(|t| t.iter().map(|t| t.name.clone()).collect()).unwrap_or_default(),
            modified_at: n.modified_at,
        });
    }
    Ok(out)
}
