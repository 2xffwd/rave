//! Notebook tools (`notes.read`, `notes.write`; only with Notes on, see
//! `super::offered`): agents list, search and read the user's notes, make
//! new ones, change them and add to the day's note. Notes the user marked
//! hidden from agents, everything below them and protected notes are
//! invisible here: never listed, found or read, and a write to one is
//! refused as if it were not there. Every agent write keeps what was there
//! as a revision first. Note text may be pasted from anywhere: results are
//! wrapped as untrusted data.

use std::collections::HashSet;

use serde::Deserialize;
use serde_json::{Value, json};

use super::{ToolCtx, ToolDef, ToolError, ToolOutput, cut, untrusted};
use crate::auth::app_tokens::{SCOPE_NOTES_READ, SCOPE_NOTES_WRITE};
use crate::notebook::db::{self as ndb, NotebookError};
use crate::routes;

/// Most characters of a body per get_note call.
pub(super) const MAX_BODY_CHARS: usize = 100_000;
/// Most children per list_notes call.
const MAX_ITEMS: usize = 200;
/// Children per list_notes call when the agent gives no limit.
const DEFAULT_ITEMS: usize = 100;
/// Longest text an agent writes at once.
const MAX_WRITE: usize = 512 * 1024;

const NOT_FOUND: &str = "No note with that id (list_notes or search_notes give the ids)";

pub(super) const LIST: ToolDef = ToolDef {
    name: "list_notes",
    title: "List notes",
    scope: SCOPE_NOTES_READ,
    needs_login: false,
    read_only: true,
    description: "List the notes below a note in the user's notebook (Rave's Notes: a tree of Markdown notes where a \
note can sit in several places), in their order; without parent_id the notes at the top. Rows: id, title, icon (an emoji, when \
the note has one), kind (text or code), children (how many notes are below it), places (more than 1: the same note is \
also elsewhere), modified, tags, template (true: the user uses it as a template). A page at a time: total is how many there are, and more (true) with next_offset says to call again for the rest. Use get_note to read one.",
    schema: || {
        json!({ "type": "object", "properties": {
            "parent_id": { "type": "string", "description": "The note whose children to list; none: the top" },
            "limit": { "type": "integer", "minimum": 1, "maximum": MAX_ITEMS, "default": DEFAULT_ITEMS },
            "offset": { "type": "integer", "minimum": 0, "default": 0 }
        } })
    },
};

pub(super) const SEARCH: ToolDef = ToolDef {
    name: "search_notes",
    title: "Search notes",
    scope: SCOPE_NOTES_READ,
    needs_login: false,
    read_only: true,
    description: "Search the user's notes: words (all must be in the title, the text or the tags; title matches \
first), \"quoted phrases\" as one word, title:<word> (the title only), tag:<name> (or #name) and -tag:<name>. An empty \
query lists the notes changed last. Rows: id, title, icon, path (the notes above it), snippet of the text, tags, modified.",
    schema: || {
        json!({ "type": "object", "properties": {
            "query": { "type": "string" },
            "limit": { "type": "integer", "minimum": 1, "maximum": 50, "default": 20 },
            "offset": { "type": "integer", "minimum": 0, "default": 0 }
        }, "required": ["query"] })
    },
};

pub(super) const GET: ToolDef = ToolDef {
    name: "get_note",
    title: "Read a note",
    scope: SCOPE_NOTES_READ,
    needs_login: false,
    read_only: true,
    description: "A note: title, icon (an emoji, when it has one), kind, its Markdown text (links to other notes are [label](note:<id>) or [[Title]]; \
pictures and files ![name](attachment:<id>)), etag (give it to update_note), tags, its places (the path of notes above \
each), the notes that link to it (backlinks), its attachments' names, and for a day note its date. Long text comes in \
pages: offset and max_chars (in characters); body_truncated and next_offset say there is more.",
    schema: || {
        json!({ "type": "object", "properties": {
            "note_id": { "type": "string" },
            "offset": { "type": "integer", "minimum": 0, "default": 0 },
            "max_chars": { "type": "integer", "minimum": 100, "maximum": MAX_BODY_CHARS, "default": 20000 }
        }, "required": ["note_id"] })
    },
};

pub(super) const GET_DAY: ToolDef = ToolDef {
    name: "get_day_note",
    title: "Read a day's note",
    scope: SCOPE_NOTES_READ,
    needs_login: false,
    read_only: true,
    description: "The journal's note for a day (date YYYY-MM-DD), as get_note gives it, or that there is none \
(add_to_day_note makes it, with notes.write).",
    schema: || json!({ "type": "object", "properties": { "date": { "type": "string", "description": "YYYY-MM-DD" } }, "required": ["date"] }),
};

pub(super) const CREATE: ToolDef = ToolDef {
    name: "create_note",
    title: "Create a note",
    scope: SCOPE_NOTES_WRITE,
    needs_login: false,
    read_only: false,
    description: "Create a note in the user's notebook: below parent_id (a note's id) or at the top without it, as the \
last child. text is Markdown (GFM: headings, lists, - [ ] tasks, tables, code); link other notes with \
[label](note:<id>) or [[Title]]. tags: the user's tags by name (they must exist). template_id: make it from one of the \
user's templates (a note list_notes marks template: its text, icon and the notes below it are copied; text is not used \
then, an empty title takes the template's). The note is marked as made by an agent. Only when the user has asked for it.",
    schema: || {
        json!({ "type": "object", "properties": {
            "title": { "type": "string", "maxLength": 500 },
            "text": { "type": "string", "description": "The note's Markdown text" },
            "parent_id": { "type": "string", "description": "The note to create it below; none: the top" },
            "tags": { "type": "array", "items": { "type": "string" }, "maxItems": 20 },
            "template_id": { "type": "string", "description": "A template's note id: the new note is a copy of it" }
        }, "required": ["title"] })
    },
};

pub(super) const UPDATE: ToolDef = ToolDef {
    name: "update_note",
    title: "Change a note",
    scope: SCOPE_NOTES_WRITE,
    needs_login: false,
    read_only: false,
    description: "Change a note: a new title, a new text (all of it, Markdown), or append (text added at the end, on a \
line of its own after a blank line; not with text). A new title or text needs the etag get_note gave: when the note \
changed since, the change is refused (read it again). Never send back a text get_note cut (body_truncated): read every \
page and send the whole text, or use append; a text that is only the start of the note's text is refused unless \
truncate is true (you mean to cut the end). What the note was is kept as a revision the user can restore. Only when the \
user has asked for it.",
    schema: || {
        json!({ "type": "object", "properties": {
            "note_id": { "type": "string" },
            "etag": { "type": "string", "description": "From get_note; needed with title or text" },
            "title": { "type": "string", "maxLength": 500 },
            "text": { "type": "string", "description": "The whole new Markdown text" },
            "append": { "type": "string", "description": "Text added at the end; not with text" },
            "truncate": { "type": "boolean", "default": false, "description": "The new text is meant to drop the end of the old one" }
        }, "required": ["note_id"] })
    },
};

pub(super) const ADD_TO_DAY: ToolDef = ToolDef {
    name: "add_to_day_note",
    title: "Add to a day's note",
    scope: SCOPE_NOTES_WRITE,
    needs_login: false,
    read_only: false,
    description: "Add Markdown text at the end of the journal's note for a day (date YYYY-MM-DD, default today in the \
user's time zone), making the day note (and its year and month notes) when there is none. Good for a daily summary. Only \
when the user has asked for it.",
    schema: || {
        json!({ "type": "object", "properties": {
            "date": { "type": "string", "description": "YYYY-MM-DD; none: today" },
            "text": { "type": "string" }
        }, "required": ["text"] })
    },
};

fn time(secs: i64) -> Value {
    chrono::DateTime::from_timestamp(secs, 0).map_or(Value::Null, |t| json!(t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)))
}

fn by(ctx: &ToolCtx) -> String {
    format!("mcp:{}", ctx.token.id)
}

/// Run `f` on the user's database with the ids agents may not see.
async fn notes_db<T, F>(ctx: &ToolCtx, f: F) -> Result<T, ToolError>
where
    T: Send + 'static,
    F: FnOnce(&rusqlite::Connection, &HashSet<String>) -> ndb::R<T> + Send + 'static,
{
    crate::db::pool::with_user_db(&ctx.services.db_pool_manager, &ctx.session.user_hash, move |c| {
        Ok(ndb::hidden_ids(c).and_then(|hidden| f(c, &hidden)))
    })
    .await
    .map_err(|e| {
        tracing::warn!(error = %e, "MCP notes tool: database error");
        ToolError::from("Rave could not read its database")
    })?
    .map_err(notes_error)
}

fn notes_error(e: NotebookError) -> ToolError {
    match e {
        NotebookError::NotFound | NotebookError::Trashed => ToolError::from(NOT_FOUND),
        NotebookError::Conflict(_) => ToolError::from("Refused: the note changed since you read it (its etag is not the current one). Read it again with get_note."),
        NotebookError::Invalid(why) => ToolError::from(why),
        NotebookError::TooLarge => ToolError::from("The text is too long for a note"),
        NotebookError::OverQuota => ToolError::from("The user's storage is full"),
        NotebookError::Cycle | NotebookError::Exists | NotebookError::NotInTrash => ToolError::from("Refused"),
        NotebookError::Db(_) => ToolError::from("Rave could not do this (internal error)"),
    }
}

/// A note an agent may see: live, not hidden, not protected.
fn visible(c: &rusqlite::Connection, hidden: &HashSet<String>, id: &str) -> ndb::R<ndb::NoteRow> {
    if !crate::notebook::valid_id(id) || hidden.contains(id) {
        return Err(NotebookError::NotFound);
    }
    ndb::get_live(c, id)
}

/// A route's failure as the agent sees it: Rave's own reason for a refusal,
/// but no internal error's text (as [`super::answer`] does).
fn route_error(e: crate::error::AppError) -> ToolError {
    let status = e.status_code();
    if status.is_server_error() && status.as_u16() != 503 {
        tracing::warn!(error = %e, "MCP notes tool: route failed");
        return ToolError::from("Rave could not do this (internal error)");
    }
    ToolError::from(e.to_string())
}

fn check_text(t: &str) -> Result<(), ToolError> {
    if t.len() > MAX_WRITE {
        return Err(format!("The text is too long (at most {} KB at once)", MAX_WRITE / 1024).into());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// list_notes, search_notes
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub(super) struct ListArgs {
    parent_id: Option<String>,
    limit: Option<usize>,
    offset: Option<usize>,
}

pub(super) async fn list_notes(ctx: &ToolCtx, a: ListArgs) -> Result<ToolOutput, ToolError> {
    let parent = a.parent_id.filter(|p| !p.trim().is_empty() && p != "root");
    let (offset, limit) = (a.offset.unwrap_or(0), a.limit.unwrap_or(DEFAULT_ITEMS).clamp(1, MAX_ITEMS));
    let (rows, total) = notes_db(ctx, move |c, hidden| {
        if let Some(p) = &parent {
            visible(c, hidden, p)?;
        }
        let all: Vec<ndb::Child> = ndb::children(c, parent.as_deref())?.into_iter().filter(|k| !hidden.contains(&k.note.id)).collect();
        let total = all.len();
        let kids: Vec<ndb::Child> = all.into_iter().skip(offset).take(limit).collect();
        let ids: Vec<String> = kids.iter().map(|k| k.note.id.clone()).collect();
        let mut tags = ndb::tags_of(c, &ids)?;
        let mut icons = ndb::icons_of(c, &ids)?;
        let templates: HashSet<String> = ndb::templates(c)?.into_iter().map(|(n, _)| n.id).collect();
        let rows = kids
            .into_iter()
            .map(|k| {
                let t: Vec<String> = tags.remove(&k.note.id).unwrap_or_default().into_iter().map(|t| t.name).collect();
                let mut v = json!({
                    "id": k.note.id, "title": k.note.title, "icon": icons.remove(&k.note.id), "kind": k.note.kind, "children": k.children,
                    "places": k.places, "modified": time(k.note.modified_at), "tags": t, "prefix": k.entry.prefix,
                });
                if templates.contains(&k.note.id) {
                    v["template"] = json!(true);
                }
                v
            })
            .collect::<Vec<_>>();
        Ok((rows, total))
    })
    .await?;
    let n = rows.len();
    // Never cut silently: the agent is told there is more and where it goes on.
    let mut data = json!({ "notes": rows, "total": total, "offset": offset, "more": offset + n < total });
    if offset + n < total {
        data["next_offset"] = json!(offset + n);
    }
    let summary = if offset + n < total { format!("{n} of {total} notes (more: call again with offset {}):", offset + n) } else { format!("{n} of {total} notes:") };
    Ok(ToolOutput { text: untrusted(&summary, &data), count: Some(n as i64), detail: None })
}

#[derive(Deserialize)]
pub(super) struct SearchArgs {
    query: String,
    limit: Option<u32>,
    offset: Option<u32>,
}

pub(super) async fn search_notes(ctx: &ToolCtx, a: SearchArgs) -> Result<ToolOutput, ToolError> {
    let limit = a.limit.unwrap_or(20).clamp(1, 50);
    let r = routes::notebook::search_notes(&ctx.services, &ctx.session, &a.query, a.offset.unwrap_or(0), limit, false)
        .await
        .map_err(|_| ToolError::from("Rave could not search the notes"))?;
    let rows: Vec<Value> = r
        .items
        .iter()
        .map(|n| {
            json!({
                "id": n.id, "title": n.title, "icon": n.icon, "path": n.path, "snippet": n.snippet, "modified": time(n.modified_at),
                "tags": n.tags.iter().map(|t| t.name.clone()).collect::<Vec<_>>(),
            })
        })
        .collect();
    let count = rows.len() as i64;
    Ok(ToolOutput { text: untrusted(&format!("{} notes match ({} shown):", r.total, count), &json!(rows)), count: Some(count), detail: None })
}

// ---------------------------------------------------------------------------
// get_note, get_day_note
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub(super) struct GetArgs {
    note_id: String,
    offset: Option<usize>,
    max_chars: Option<usize>,
}

/// A note as agents see it: the body's page, backlinks they may see.
fn note_view(c: &rusqlite::Connection, hidden: &HashSet<String>, n: ndb::NoteRow, offset: usize, max: usize) -> ndb::R<Value> {
    let total = n.body.chars().count();
    let start: String = n.body.chars().skip(offset).collect();
    let (body, more) = cut(&start, max);
    let tags: Vec<String> = ndb::tags_of(c, std::slice::from_ref(&n.id))?.remove(&n.id).unwrap_or_default().into_iter().map(|t| t.name).collect();
    let places: Vec<Value> = ndb::paths(c, &n.id)?
        .into_iter()
        .map(|(_, path)| json!(path.into_iter().filter(|(id, _)| !hidden.contains(id)).map(|(_, t)| t).collect::<Vec<_>>().join(" / ")))
        .collect();
    let backlinks: Vec<Value> = ndb::backlinks(c, &n.id)?.into_iter().filter(|b| !hidden.contains(&b.id)).map(|b| json!({ "id": b.id, "title": b.title })).collect();
    let attachments: Vec<Value> = ndb::attachments_of(c, &n.id)?.into_iter().map(|a| json!({ "id": a.id, "name": a.name, "mime": a.mime, "size": a.size })).collect();
    let icon = ndb::icon_of(&ndb::attributes(c, &n.id)?);
    let mut v = json!({
        "id": n.id, "title": n.title, "icon": icon, "kind": n.kind, "lang": n.lang, "source_type": n.source_type, "etag": n.etag, "text": body,
        "created": time(n.created_at), "modified": time(n.modified_at),
        "modified_by": if n.modified_by.starts_with("mcp:") { "agent" } else { n.modified_by.as_str() },
        "tags": tags, "places": places, "backlinks": backlinks, "attachments": attachments, "day": ndb::date_of(c, &n.id)?,
    });
    if more || offset > 0 {
        v["body_chars"] = json!(total);
        v["offset"] = json!(offset);
    }
    if more {
        v["body_truncated"] = json!(true);
        v["next_offset"] = json!(offset + max);
    }
    Ok(v)
}

pub(super) async fn get_note(ctx: &ToolCtx, a: GetArgs) -> Result<ToolOutput, ToolError> {
    let (offset, max) = (a.offset.unwrap_or(0), a.max_chars.unwrap_or(20_000).clamp(100, MAX_BODY_CHARS));
    let v = notes_db(ctx, move |c, hidden| {
        let n = visible(c, hidden, &a.note_id)?;
        note_view(c, hidden, n, offset, max)
    })
    .await?;
    Ok(ToolOutput { text: untrusted("The note:", &v), count: Some(1), detail: Some(json!({ "note_id": v["id"] })) })
}

#[derive(Deserialize)]
pub(super) struct DayArgs {
    date: String,
}

pub(super) async fn get_day_note(ctx: &ToolCtx, a: DayArgs) -> Result<ToolOutput, ToolError> {
    let v = notes_db(ctx, move |c, hidden| match ndb::day_note(c, &a.date)? {
        Some(n) if !hidden.contains(&n.id) && n.trashed_at.is_none() => note_view(c, hidden, n, 0, 20_000).map(Some),
        _ => Ok(None),
    })
    .await?;
    match v {
        Some(v) => Ok(ToolOutput { text: untrusted("The day's note:", &v), count: Some(1), detail: None }),
        None => Ok(ToolOutput { text: "There is no note for that day.".into(), count: Some(0), detail: None }),
    }
}

// ---------------------------------------------------------------------------
// create_note, update_note, add_to_day_note
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub(super) struct CreateArgs {
    title: String,
    text: Option<String>,
    parent_id: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
    template_id: Option<String>,
}

/// Tag ids for names (or ids); an unknown one is refused with the names there are.
async fn tag_ids(ctx: &ToolCtx, names: Vec<String>) -> Result<Vec<String>, ToolError> {
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let all = super::user_db(ctx, crate::db::tags::all_tags).await?;
    let mut out = Vec::new();
    for n in &names {
        match all.iter().find(|t| t.id == *n || t.name.eq_ignore_ascii_case(n.trim())) {
            Some(t) => out.push(t.id.clone()),
            None => {
                let known: Vec<&str> = all.iter().map(|t| t.name.as_str()).collect();
                return Err(ToolError::quoting("Refused: no tag of that name. The user's tags:", json!({ "unknown": n, "tags": known })));
            }
        }
    }
    Ok(out)
}

pub(super) async fn create_note(ctx: &ToolCtx, a: CreateArgs) -> Result<ToolOutput, ToolError> {
    let text = a.text.unwrap_or_default();
    check_text(&text)?;
    let parent = a.parent_id.filter(|p| !p.trim().is_empty() && p != "root");
    if let Some(p) = parent.clone() {
        notes_db(ctx, move |c, hidden| visible(c, hidden, &p).map(|_| ())).await?;
    }
    let template = a.template_id.filter(|t| !t.trim().is_empty());
    if let Some(t) = template.clone() {
        // Only a template the agent may see, and nothing hidden below it comes along.
        notes_db(ctx, move |c, hidden| {
            visible(c, hidden, &t)?;
            if !ndb::has_label(c, &t, ndb::TEMPLATE)? {
                return Err(NotebookError::Invalid("That note is not a template"));
            }
            if ndb::subtree(c, &t)?.iter().any(|id| hidden.contains(id)) {
                return Err(NotebookError::Invalid("That template has notes hidden from agents"));
            }
            Ok(())
        })
        .await?;
    }
    let tags = tag_ids(ctx, a.tags).await?;
    let body = routes::notebook::CreateNoteBody { parent_id: parent, title: a.title, body: Some(text), tags: Some(tags), template_id: template, ..Default::default() };
    let d = routes::notebook::create_note(&ctx.services, &ctx.session, body, by(ctx)).await.map_err(route_error)?;
    let v = json!({ "id": d.id, "title": d.title, "etag": d.etag, "places": d.places.iter().map(|p| p.path.iter().map(|c| c.title.clone()).collect::<Vec<_>>().join(" / ")).collect::<Vec<_>>() });
    Ok(ToolOutput { text: untrusted("Note created:", &v), count: Some(1), detail: Some(json!({ "note_id": d.id })) })
}

#[derive(Deserialize)]
pub(super) struct UpdateArgs {
    note_id: String,
    etag: Option<String>,
    title: Option<String>,
    text: Option<String>,
    append: Option<String>,
    #[serde(default)]
    truncate: bool,
}

/// Whether `text` is only the start of `stored` (what a cut read shows,
/// maybe with a cut marker after it) while `stored` goes on: written back,
/// it would lose the rest.
pub(super) fn is_cut_text(text: &str, stored: &str) -> bool {
    let mut given = text.trim_end();
    for marker in ["[...]", "[…]", "...", "…"] {
        if let Some(rest) = given.strip_suffix(marker) {
            given = rest.trim_end();
            break;
        }
    }
    !given.is_empty() && given.len() < stored.trim_end().len() && stored.starts_with(given) && !stored[given.len()..].trim().is_empty()
}

pub(super) async fn update_note(ctx: &ToolCtx, a: UpdateArgs) -> Result<ToolOutput, ToolError> {
    if a.text.is_some() && a.append.is_some() {
        return Err("append goes without text".into());
    }
    if a.title.is_none() && a.text.is_none() && a.append.is_none() {
        return Err("Give title, text or append".into());
    }
    if (a.title.is_some() || a.text.is_some()) && a.etag.as_deref().is_none_or(|e| e.trim().is_empty()) {
        return Err("A new title or text needs the etag get_note gave".into());
    }
    for t in [&a.text, &a.append].into_iter().flatten() {
        check_text(t)?;
    }
    let id = a.note_id.clone();
    let stored = notes_db(ctx, move |c, hidden| visible(c, hidden, &id).map(|n| n.body)).await?;
    if let Some(text) = &a.text
        && !a.truncate
        && is_cut_text(text, &stored)
    {
        return Err(format!(
            "Refused: this text is only the start of the note's text, which is longer ({} characters); writing it back would \
cut the rest. Read every page with get_note (offset, next_offset) and send the whole text, use append, or set truncate \
when you mean to drop the end.",
            stored.chars().count()
        )
        .into());
    }
    let who = by(ctx);
    let id = a.note_id.clone();
    let d = if let Some(more) = a.append {
        let n = notes_db(ctx, move |c, hidden| {
            visible(c, hidden, &id)?;
            ndb::append(c, &id, more.trim_end(), &who, Some("agent"), crate::notebook::now())
        })
        .await?;
        routes::notebook::publish(&ctx.services, &ctx.session, vec![n.id.clone()]).await;
        n
    } else {
        let change = ndb::NoteChange { title: a.title, body: a.text, if_match: a.etag, by: who, snapshot: Some("agent"), ..Default::default() };
        let n = notes_db(ctx, move |c, hidden| {
            visible(c, hidden, &id)?;
            ndb::update(c, &id, &change, crate::notebook::now())
        })
        .await?;
        routes::notebook::publish(&ctx.services, &ctx.session, vec![n.id.clone()]).await;
        n
    };
    let v = json!({ "id": d.id, "title": d.title, "etag": d.etag, "chars": d.body.chars().count() });
    Ok(ToolOutput { text: untrusted("Note changed:", &v), count: Some(1), detail: Some(json!({ "note_id": d.id })) })
}

#[derive(Deserialize)]
pub(super) struct AddDayArgs {
    date: Option<String>,
    text: String,
}

pub(super) async fn add_to_day_note(ctx: &ToolCtx, a: AddDayArgs) -> Result<ToolOutput, ToolError> {
    check_text(&a.text)?;
    if a.text.trim().is_empty() {
        return Err("Give some text".into());
    }
    let date = match a.date.filter(|d| !d.trim().is_empty()) {
        Some(d) => d,
        // The user's today (the calendar's time zone), not the server's.
        None => chrono::Utc::now().with_timezone(&super::user_zone(ctx, None).await?).format("%Y-%m-%d").to_string(),
    };
    let (who, d, text) = (by(ctx), date.clone(), a.text);
    // All in one go on the user's database, so what is checked is what is written.
    let n = notes_db(ctx, move |c, hidden| {
        ndb::parse_date(&d)?;
        // The journal (or the year or month) hidden from agents: as if there
        // were nothing to write to.
        if ndb::journal_root_id(c)?.is_some_and(|j| hidden.contains(&j)) {
            return Err(NotebookError::Invalid("The user's journal is hidden from agents"));
        }
        for key in [&d[..4], &d[..7], &d[..]] {
            if ndb::date_key_note(c, key)?.is_some_and(|id| hidden.contains(&id)) {
                return Err(NotebookError::Invalid("The note of that day (or its month or year) is hidden from agents"));
            }
        }
        // A new day note is a copy of the day template, unless something of
        // it is hidden from agents: then a plain one, so nothing hidden is
        // copied where the agent sees it.
        let template_ok = match ndb::day_template(c)? {
            Some(t) => !hidden.contains(&t) && !ndb::subtree(c, &t)?.iter().any(|id| hidden.contains(id)),
            None => true,
        };
        let (day, _) = ndb::day_note_or_create_with(c, &d, routes::notebook::JOURNAL, &who, crate::notebook::now(), template_ok)?;
        // Looked at again as it is now, before writing to it.
        visible(c, &ndb::hidden_ids(c)?, &day.id)?;
        ndb::append(c, &day.id, text.trim_end(), &who, Some("agent"), crate::notebook::now())
    })
    .await?;
    routes::notebook::publish(&ctx.services, &ctx.session, vec![n.id.clone()]).await;
    let v = json!({ "id": n.id, "title": n.title, "date": date, "etag": n.etag });
    Ok(ToolOutput { text: untrusted("Added to the day's note:", &v), count: Some(1), detail: Some(json!({ "note_id": n.id })) })
}

#[cfg(test)]
mod tests {
    use super::{is_cut_text, route_error};
    use crate::error::AppError;

    #[test]
    fn internal_errors_are_not_shown_to_agents() {
        assert_eq!(route_error(AppError::InternalError("disk /srv/x failed".into())).message, "Rave could not do this (internal error)");
        assert!(route_error(AppError::BadRequest("Title too long".into())).message.contains("Title too long"));
    }

    #[test]
    fn cut_text_is_recognised() {
        let stored = "Line one\nLine two\nLine three\n";
        assert!(is_cut_text("Line one\nLine two", stored));
        assert!(is_cut_text("Line one\nLine two …", stored));
        assert!(!is_cut_text(stored, stored));
        assert!(!is_cut_text("Line one\nLine two\nLine three", stored), "only trailing space differs");
        assert!(!is_cut_text("Something else", stored));
        assert!(!is_cut_text("Line one\nLine two\nLine three\nLine four", stored), "longer is fine");
    }
}
