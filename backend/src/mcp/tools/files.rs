//! Files tools (`files.read`, issue #117): agents list, search and read the
//! user's own files (`crate::files`, `routes::files`): a folder, Recent and
//! the trash, the Files search with its operators, a file's details
//! (versions, tags, the mail it was saved from), the text Rave read from it
//! for the search, and the bytes of small files. Only with `FILES_ENABLED`
//! (`super::offered`). File names and contents come from anyone who sent
//! the user a file: everything is wrapped as untrusted data.

use axum::Extension;
use axum::extract::Query;
use base64::Engine;
use rusqlite::Connection;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{ToolCtx, ToolDef, ToolError, ToolOutput, answer, cut, untrusted};
use crate::auth::app_tokens::{self, SCOPE_FILES_READ, SCOPE_MAIL_READ};
use crate::files::db::{self as fdb, FileRow, FilesError, VersionRow};
use crate::files::{kinds, store};
use crate::routes;

/// Most items one list_files or search_files call returns.
pub(super) const MAX_ITEMS: u32 = 200;
/// Most search results per call.
const MAX_SEARCH: u32 = 50;
/// Recent: the files changed last, as the web's Recent shows them.
const RECENT: usize = 50;
/// Most characters of a file's text per read_file_text call.
pub(super) const MAX_TEXT_CHARS: usize = 50_000;
/// Largest file get_file_content returns (its base64 is a third more; the
/// whole result stays under `super::MAX_DATA_BYTES`).
pub(super) const MAX_CONTENT_BYTES: u64 = 100 * 1024;
/// Most versions get_file lists.
const MAX_VERSIONS: usize = 50;

const NOT_FOUND: &str = "No file or folder with that id (list_files or search_files give the ids)";

pub(super) const LIST: ToolDef = ToolDef {
    name: "list_files",
    title: "List files",
    scope: SCOPE_FILES_READ,
    needs_login: false,
    read_only: true,
    description: "List the user's files (Rave's Files: their own files and folders, saved mail attachments, \
uploads). place folder (default): a folder's items, folders first (folder_id from an earlier result; none: the top of My \
files), sorted by name, modified, size or type, paged with offset. place recent: the files changed last, anywhere. place \
trash: what the user put in the trash, newest first. Rows: id, name, kind (file or folder), type (docs, sheets, slides, \
pdf, images, other), size in bytes, mime, modified, path (the folders it is in), tags, source (upload, attachment: saved \
from mail, chat, editor, import, new). Use get_file for details, read_file_text for a file's text.",
    schema: || {
        json!({ "type": "object", "properties": {
            "place": { "type": "string", "enum": ["folder", "recent", "trash"], "default": "folder" },
            "folder_id": { "type": "integer", "minimum": 1, "description": "The folder to list (place folder); none: the top of My files" },
            "sort": { "type": "string", "enum": ["name", "modified", "size", "type"], "default": "name" },
            "order": { "type": "string", "enum": ["asc", "desc"], "default": "asc" },
            "limit": { "type": "integer", "minimum": 1, "maximum": MAX_ITEMS, "default": 100 },
            "offset": { "type": "integer", "minimum": 0, "default": 0 }
        } })
    },
};

pub(super) const SEARCH: ToolDef = ToolDef {
    name: "search_files",
    title: "Search files",
    scope: SCOPE_FILES_READ,
    needs_login: false,
    read_only: true,
    description: "Search the user's files with the same query syntax as Rave's Files search: words (all must be in \
the file's name or in the text Rave read from it: PDFs, Office documents, text, and pictures when the server reads them), \
name:<words> (the name only), content:<words> (the text only), tag:<name> and -tag:<name>, \
type:docs|sheets|slides|pdf|images|other (and -type:), in:<folder name or path> (in:trash searches the trash), \
from:<sender> (files saved from mail), larger:/smaller: (500k, 10M, 1G), after:/before: (2026-12-01, 2026-12, 2026, today, \
last-week). Name matches come first, newest first, then text matches, best first, with a snippet of the text. An empty \
query lists every file and folder, newest change first. A file's text is read in the background a little after it is \
added: a new file is found by its name at first. Paged with offset.",
    schema: || {
        json!({ "type": "object", "properties": {
            "query": { "type": "string", "description": "Search query" },
            "limit": { "type": "integer", "minimum": 1, "maximum": MAX_SEARCH, "default": 20 },
            "offset": { "type": "integer", "minimum": 0, "default": 0 }
        }, "required": ["query"] })
    },
};

pub(super) const GET: ToolDef = ToolDef {
    name: "get_file",
    title: "Read a file's details",
    scope: SCOPE_FILES_READ,
    needs_login: false,
    read_only: true,
    description: "A file's or folder's details: name, type, size, mime, created and modified, path (its folders, \
with their ids), tags, whether it is in the trash, its versions (newest first: id, size, created, by whom: web, android, \
an agent (mcp), import; pinned, conflict, current), whether Rave has read its text (text: ready, pending, none), and \
where it came from: for a file saved from mail, the message (folder and uid for get_message, its subject, sender and \
date; only with the scope mail.read as well).",
    schema: || json!({ "type": "object", "properties": { "file_id": { "type": "integer", "minimum": 1 } }, "required": ["file_id"] }),
};

pub(super) const READ_TEXT: ToolDef = ToolDef {
    name: "read_file_text",
    title: "Read a file's text",
    scope: SCOPE_FILES_READ,
    needs_login: false,
    read_only: true,
    description: "The text Rave read from a file for its search (PDF, Office documents, text files, pictures when the \
server reads them): only text, never the file itself, and of its current version. Long text comes in pages: offset (in \
characters) and max_chars; next_offset in the result reads on. An error when the file has no text (a type Rave does not \
read, or nothing in it) or its text is not read yet (try again in a while).",
    schema: || {
        json!({ "type": "object", "properties": {
            "file_id": { "type": "integer", "minimum": 1 },
            "offset": { "type": "integer", "minimum": 0, "default": 0 },
            "max_chars": { "type": "integer", "minimum": 100, "maximum": MAX_TEXT_CHARS, "default": 20000 }
        }, "required": ["file_id"] })
    },
};

pub(super) const CONTENT: ToolDef = ToolDef {
    name: "get_file_content",
    title: "Read a small file",
    scope: SCOPE_FILES_READ,
    needs_login: false,
    read_only: true,
    description: "A small file's bytes (at most 100 KB): as text when it is UTF-8 text (encoding utf-8), else as \
base64 (encoding base64), with its name, mime and size. version_id (from get_file) reads an older version. A larger file \
is not returned: the result says where it is in My files, for the user to open in Rave; read_file_text gives the text of \
most documents. Prefer read_file_text for documents.",
    schema: || {
        json!({ "type": "object", "properties": {
            "file_id": { "type": "integer", "minimum": 1 },
            "version_id": { "type": "integer", "minimum": 1, "description": "An older version (get_file lists them); none: the current one" }
        }, "required": ["file_id"] })
    },
};

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn files_error(e: FilesError) -> ToolError {
    match e {
        FilesError::NotFound => NOT_FOUND.into(),
        FilesError::NotAFolder => "That id is a file, not a folder".into(),
        FilesError::Trashed => "It is in the trash (list_files with place trash shows the trash)".into(),
        FilesError::BadName(_) => "This name cannot be used for a file or folder".into(),
        FilesError::Exists(_) => "An item of that name is already in the folder".into(),
        FilesError::Cycle => "A folder cannot go into itself".into(),
        FilesError::NotInTrash => "Not in the trash".into(),
        FilesError::OverQuota => "The user's files are at their quota".into(),
        FilesError::TooLarge => "The file is too large".into(),
        FilesError::Db(e) => {
            tracing::warn!(error = %e, "MCP files tool: database error");
            "Rave could not read its database".into()
        }
    }
}

/// Run `f` on the user's database.
pub(super) async fn files_db<T, F>(ctx: &ToolCtx, f: F) -> Result<T, ToolError>
where
    T: Send + 'static,
    F: FnOnce(&Connection) -> fdb::R<T> + Send + 'static,
{
    crate::db::pool::with_user_db(&ctx.services.db_pool_manager, &ctx.session.user_hash, move |c| Ok(f(c)))
        .await
        .map_err(|e| {
            tracing::warn!(error = %e, "MCP files tool: database error");
            ToolError::from("Rave could not read its database")
        })?
        .map_err(files_error)
}

fn time(secs: i64) -> Value {
    chrono::DateTime::from_timestamp(secs, 0).map_or(Value::Null, |t| json!(t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)))
}

/// A file's or folder's type, as the `type:` filter names it.
fn type_of(f: &FileRow) -> &'static str {
    if f.is_folder() { "folder" } else { kinds::kind_of(&f.name, &f.mime) }
}

/// The kind of source (`attachment`, `upload`, ...) without its details.
fn source_kind(source: &str) -> &str {
    source.split_once(':').map_or(source, |(k, _)| k)
}

/// `attachment:<folder>/<uid>/<part>` (the folder may hold `/`).
fn mail_source(source: &str) -> Option<(String, u32, String)> {
    let rest = source.strip_prefix("attachment:")?;
    let mut parts = rest.rsplitn(3, '/');
    let (part, uid, folder) = (parts.next()?, parts.next()?.parse().ok()?, parts.next()?);
    Some((folder.to_string(), uid, part.to_string()))
}

/// A row as agents see it; `path` is the folders it is in.
pub(super) fn row_view(f: &FileRow, tags: &[String], path: Option<&str>) -> Value {
    let mut v = json!({
        "id": f.id,
        "name": f.name,
        "kind": f.kind,
        "type": type_of(f),
        "modified": time(f.modified_at),
        "tags": tags,
        "source": source_kind(&f.source),
    });
    if !f.is_folder() {
        v["size"] = json!(f.size);
        v["mime"] = json!(f.mime);
    }
    if let Some(p) = path {
        v["path"] = json!(p);
    }
    if f.trashed_at.is_some() {
        v["trashed"] = time(f.trashed_at.unwrap_or_default());
    }
    v
}

/// The folders each row is in (`Projects/Specs`; empty at the top).
fn paths_of(all: &[FileRow]) -> std::collections::HashMap<i64, String> {
    routes::files::paths(all)
}

fn tag_names(tags: &mut std::collections::HashMap<i64, Vec<crate::db::tags::MessageTag>>, id: i64) -> Vec<String> {
    tags.remove(&id).unwrap_or_default().into_iter().map(|t| t.name).collect()
}

fn page_info(total: usize, offset: usize, shown: usize) -> Value {
    let next = offset + shown;
    if next < total { json!(next) } else { Value::Null }
}

// ---------------------------------------------------------------------------
// list_files
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub(super) struct ListArgs {
    place: Option<String>,
    folder_id: Option<i64>,
    sort: Option<String>,
    order: Option<String>,
    limit: Option<u32>,
    offset: Option<u32>,
}

pub(super) async fn list_files(ctx: &ToolCtx, a: ListArgs) -> Result<ToolOutput, ToolError> {
    let limit = a.limit.unwrap_or(100).clamp(1, MAX_ITEMS);
    let offset = a.offset.unwrap_or(0);
    match a.place.as_deref().unwrap_or("folder") {
        "folder" => list_folder(ctx, a.folder_id, a.sort.as_deref(), a.order.as_deref(), offset, limit).await,
        place @ ("recent" | "trash") => {
            if a.folder_id.is_some() {
                return Err(format!("folder_id is for place folder, not {place}").into());
            }
            list_elsewhere(ctx, place == "trash", offset as usize, limit as usize).await
        }
        other => Err(format!("place is folder, recent or trash, not {other}").into()),
    }
}

async fn list_folder(ctx: &ToolCtx, folder: Option<i64>, sort: Option<&str>, order: Option<&str>, offset: u32, limit: u32) -> Result<ToolOutput, ToolError> {
    let sort = fdb::Sort::parse(sort).ok_or_else(|| ToolError::from("sort is name, modified, size or type"))?;
    let desc = match order {
        None | Some("asc") => false,
        Some("desc") => true,
        Some(_) => return Err("order is asc or desc".into()),
    };
    let (data, shown) = files_db(ctx, move |c| {
        let parent = fdb::live_folder(c, folder)?;
        let path: Vec<Value> = match parent {
            Some(id) => fdb::path_of(c, id)?.into_iter().map(|f| json!({ "id": f.id, "name": f.name })).collect(),
            None => Vec::new(),
        };
        let here = path.iter().filter_map(|p| p["name"].as_str()).collect::<Vec<_>>().join("/");
        let (rows, total) = fdb::list_children(c, parent, sort, desc, offset, limit)?;
        let mut tags = fdb::tags_of(c, &rows.iter().map(|f| f.id).collect::<Vec<_>>())?;
        let items: Vec<Value> = rows.iter().map(|f| row_view(f, &tag_names(&mut tags, f.id), None)).collect();
        let shown = items.len();
        let data = json!({
            "folder": parent.map_or(json!({ "id": null, "path": "" }), |id| json!({ "id": id, "path": here })),
            "folder_path": path,
            "items": items,
            "total": total,
            "next_offset": page_info(usize::try_from(total).unwrap_or(0), offset as usize, shown),
        });
        Ok((data, shown))
    })
    .await?;
    let summary = format!("{shown} items of the folder (names come from files other people may have sent):");
    Ok(ToolOutput { text: untrusted(&summary, &data), count: Some(shown as i64), detail: None })
}

/// Recent (files changed last, anywhere) or the trash.
async fn list_elsewhere(ctx: &ToolCtx, trash: bool, offset: usize, limit: usize) -> Result<ToolOutput, ToolError> {
    let (data, shown) = files_db(ctx, move |c| {
        let all = fdb::all(c)?;
        let paths = paths_of(&all);
        let mut tags = fdb::all_tags(c)?;
        let mut rows: Vec<&FileRow> = if trash {
            // As the web's trash: what was deleted, not what is inside a deleted folder.
            let mut r: Vec<&FileRow> = all.iter().filter(|f| f.trashed_by == Some(f.id)).collect();
            r.sort_by(|a, b| b.trashed_at.cmp(&a.trashed_at).then(b.id.cmp(&a.id)));
            r
        } else {
            let mut r: Vec<&FileRow> = all.iter().filter(|f| f.trashed_at.is_none() && !f.is_folder()).collect();
            r.sort_by(|a, b| b.modified_at.cmp(&a.modified_at).then(b.id.cmp(&a.id)));
            r.truncate(RECENT);
            r
        };
        let total = rows.len();
        rows = rows.into_iter().skip(offset).take(limit).collect();
        let items: Vec<Value> = rows.iter().map(|f| row_view(f, &tag_names(&mut tags, f.id), paths.get(&f.id).map(String::as_str))).collect();
        let shown = items.len();
        Ok((json!({ "items": items, "total": total, "next_offset": page_info(total, offset, shown) }), shown))
    })
    .await?;
    let what = if trash { "in the trash" } else { "changed last (Recent)" };
    let summary = format!("{shown} files {what} (names come from files other people may have sent):");
    Ok(ToolOutput { text: untrusted(&summary, &data), count: Some(shown as i64), detail: None })
}

// ---------------------------------------------------------------------------
// search_files
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub(super) struct SearchArgs {
    query: String,
    limit: Option<u32>,
    offset: Option<u32>,
}

pub(super) async fn search_files(ctx: &ToolCtx, a: SearchArgs) -> Result<ToolOutput, ToolError> {
    let limit = a.limit.unwrap_or(20).clamp(1, MAX_SEARCH);
    let offset = a.offset.unwrap_or(0);
    let q = routes::files::FileSearchQuery { q: a.query, offset: Some(offset), limit: Some(limit) };
    let found = answer(routes::files::search(Extension(ctx.session.clone()), ctx.services.clone(), Query(q)).await).await?;
    let items: Vec<Value> = found["items"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|i| {
                    let mut v = json!({
                        "id": i["id"],
                        "name": i["name"],
                        "kind": i["kind"],
                        "type": i["file_type"],
                        "modified": time(i["modified_at"].as_i64().unwrap_or(0)),
                        "path": i["path"],
                        "tags": i["tags"].as_array().map(|t| t.iter().filter_map(|t| t["name"].as_str()).collect::<Vec<_>>()).unwrap_or_default(),
                        "source": i["source"],
                    });
                    if i["kind"] == "file" {
                        v["size"] = i["size"].clone();
                        v["mime"] = i["mime"].clone();
                    }
                    if let Some(s) = i["snippet"].as_str() {
                        v["snippet"] = json!(s);
                    }
                    if !i["trashed_at"].is_null() {
                        v["trashed"] = time(i["trashed_at"].as_i64().unwrap_or(0));
                    }
                    v
                })
                .collect()
        })
        .unwrap_or_default();
    let total = found["total"].as_u64().unwrap_or(0) as usize;
    let shown = items.len();
    let data = json!({ "items": items, "total": total, "next_offset": page_info(total, offset as usize, shown) });
    let summary = format!("{shown} of {total} matching files and folders:");
    Ok(ToolOutput { text: untrusted(&summary, &data), count: Some(shown as i64), detail: None })
}

// ---------------------------------------------------------------------------
// get_file
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub(super) struct FileArgs {
    file_id: i64,
}

/// What the Files index has of a file's current content (`sha`): `ready`
/// (with its text), `pending` (not read yet) or `none` (no text).
fn text_state(ctx: &ToolCtx, f: &FileRow, sha: Option<&str>) -> (&'static str, Option<String>) {
    if f.is_folder() {
        return ("none", None);
    }
    let engine = &ctx.services.search_engine;
    if !engine.has_files_index(&ctx.session.user_hash) {
        return ("pending", None);
    }
    let Ok(ix) = engine.open_files_index(&ctx.session.user_hash) else { return ("pending", None) };
    match ix.get(f.id) {
        // Not this content yet: the index catches up in the background.
        Some(d) if sha.is_some_and(|s| s != d.sha) => ("pending", None),
        Some(d) if d.state == crate::search::files::DONE && !d.text.is_empty() => ("ready", Some(d.text)),
        Some(d) if d.state == crate::search::files::NONE || d.state == crate::search::files::DONE => ("none", None),
        Some(_) | None if f.trashed_at.is_some() => ("none", None),
        _ => ("pending", None),
    }
}

fn version_view(v: &VersionRow, current: Option<i64>) -> Value {
    let by = if v.created_by.starts_with("mcp:") { "agent" } else { v.created_by.as_str() };
    json!({
        "id": v.id,
        "size": v.size,
        "created": time(v.created_at),
        "created_by": by,
        "note": v.note,
        "pinned": v.pinned,
        "conflict": v.conflict,
        "current": Some(v.id) == current,
    })
}

pub(super) async fn get_file(ctx: &ToolCtx, a: FileArgs) -> Result<ToolOutput, ToolError> {
    let id = a.file_id;
    let (f, path, tags, versions) = files_db(ctx, move |c| {
        let f = fdb::get(c, id)?;
        let mut path = fdb::path_of(c, id)?;
        path.pop();
        let tags: Vec<String> = fdb::tags_of(c, &[id])?.remove(&id).unwrap_or_default().into_iter().map(|t| t.name).collect();
        let versions = if f.is_folder() { Vec::new() } else { fdb::versions(c, id)? };
        Ok((f, path, tags, versions))
    })
    .await?;
    let sha = versions.iter().find(|v| Some(v.id) == f.current_version_id).map(|v| v.sha256.clone());
    let (text, _) = text_state(ctx, &f, sha.as_deref());
    let here = path.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join("/");
    let mut data = row_view(&f, &tags, Some(&here));
    data["created"] = time(f.created_at);
    data["folders"] = json!(path.iter().map(|p| json!({ "id": p.id, "name": p.name })).collect::<Vec<_>>());
    if !f.is_folder() {
        data["text"] = json!(text);
        data["versions"] = json!(versions.iter().take(MAX_VERSIONS).map(|v| version_view(v, f.current_version_id)).collect::<Vec<_>>());
        data["version_count"] = json!(versions.len());
    }
    if let Some((folder, uid, part)) = mail_source(&f.source) {
        data["from_mail"] = if app_tokens::has_scope(&ctx.token.scope, SCOPE_MAIL_READ) {
            let (fo, u) = (folder.clone(), uid);
            let msg = super::user_db(ctx, move |c| crate::db::messages::get_single_message(c, &fo, u)).await.ok().flatten();
            let mut m = json!({ "folder": folder, "uid": uid, "attachment": part });
            if let Some(msg) = msg {
                m["subject"] = json!(msg.subject);
                m["from"] = json!({ "name": msg.from_name, "address": msg.from_address });
                m["date"] = json!(msg.date);
            } else {
                m["note"] = json!("The message is no longer in that folder (moved or deleted); search_mail may find it.");
            }
            m
        } else {
            json!({ "note": "Saved from a mail attachment; which message needs the scope mail.read as well." })
        };
    }
    Ok(ToolOutput { text: untrusted("The file's details:", &data), count: Some(1), detail: None })
}

// ---------------------------------------------------------------------------
// read_file_text
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub(super) struct TextArgs {
    file_id: i64,
    offset: Option<usize>,
    max_chars: Option<usize>,
}

pub(super) async fn read_file_text(ctx: &ToolCtx, a: TextArgs) -> Result<ToolOutput, ToolError> {
    let max = a.max_chars.unwrap_or(20_000).clamp(100, MAX_TEXT_CHARS);
    let offset = a.offset.unwrap_or(0);
    let id = a.file_id;
    let (f, sha) = files_db(ctx, move |c| {
        let f = fdb::get(c, id)?;
        let sha = match f.current_version_id {
            Some(v) => Some(fdb::version(c, id, v)?.sha256),
            None => None,
        };
        Ok((f, sha))
    })
    .await?;
    if f.is_folder() {
        return Err("That is a folder; list_files lists what is in it".into());
    }
    let text = match text_state(ctx, &f, sha.as_deref()) {
        ("ready", Some(t)) => t,
        ("pending", _) => {
            return Err("Rave has not read this file's text yet (it is read in the background after a change); try again in a while.".into());
        }
        _ => {
            return Err("Rave has no text for this file: a type it does not read (an archive, a video, ...), or nothing readable in it. \
get_file_content returns a small file's bytes."
                .into());
        }
    };
    let total = text.chars().count();
    if offset > total {
        return Err(format!("offset is past the end of the text ({total} characters)").into());
    }
    let rest: String = text.chars().skip(offset).collect();
    let (part, more) = cut(&rest, max);
    let shown = part.chars().count();
    let data = json!({
        "file_id": f.id,
        "name": f.name,
        "text": part,
        "offset": offset,
        "chars": total,
        "next_offset": if more { json!(offset + shown) } else { Value::Null },
    });
    Ok(ToolOutput { text: untrusted("The file's text:", &data), count: Some(1), detail: None })
}

// ---------------------------------------------------------------------------
// get_file_content
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub(super) struct ContentArgs {
    file_id: i64,
    version_id: Option<i64>,
}

pub(super) async fn get_file_content(ctx: &ToolCtx, a: ContentArgs) -> Result<ToolOutput, ToolError> {
    let id = a.file_id;
    let asked = a.version_id;
    let (f, v, path) = files_db(ctx, move |c| {
        let f = fdb::get(c, id)?;
        let v = match asked.or(f.current_version_id) {
            Some(vid) if !f.is_folder() => Some(fdb::version(c, id, vid)?),
            _ => None,
        };
        let mut path = fdb::path_of(c, id)?;
        path.pop();
        Ok((f, v, path.into_iter().map(|p| p.name).collect::<Vec<_>>().join("/")))
    })
    .await?;
    let Some(v) = v else {
        return Err(if f.is_folder() { "That is a folder; list_files lists what is in it" } else { NOT_FOUND }.into());
    };
    let size = u64::try_from(v.size).unwrap_or(0);
    let pointer = |size: u64| {
        let data = json!({ "file_id": f.id, "name": f.name, "size": size, "mime": f.mime, "path": path, "too_large": true });
        let summary = format!(
            "The file is too large to return here (more than {} KB). Its text, if it has some, comes from read_file_text; \
the user can open the file in Rave under Files, in the folder given as path.",
            MAX_CONTENT_BYTES / 1024
        );
        ToolOutput { text: untrusted(&summary, &data), count: Some(0), detail: None }
    };
    if size > MAX_CONTENT_BYTES {
        return Ok(pointer(size));
    }
    if ctx.services.db_pool_manager.gate().is_deleted(&ctx.session.user_hash) {
        return Err("This user's data is being removed".into());
    }
    let st = store::Store::of(&ctx.services.config, &ctx.session.user_hash).ok_or_else(|| ToolError::from("Not a user"))?;
    if crate::files::check_placement(&ctx.services.config, &ctx.services.db_pool_manager, &ctx.session.user_hash).await.is_err() {
        return Err("The user's files are not available right now (the server's file storage needs an administrator's attention)".into());
    }
    let bytes = tokio::fs::read(st.blob_path(&v.sha256)).await.map_err(|e| {
        tracing::error!(file = id, error = %e, "MCP get_file_content: a version's blob is missing");
        ToolError::from("Rave could not read the file's content")
    })?;
    let mut data = json!({
        "file_id": f.id,
        "version_id": v.id,
        "current": Some(v.id) == f.current_version_id,
        "name": f.name,
        "mime": f.mime,
        "size": bytes.len(),
    });
    match String::from_utf8(bytes) {
        Ok(text) if !text.contains('\0') => {
            data["encoding"] = json!("utf-8");
            data["content"] = json!(text);
        }
        Ok(text) => {
            data["encoding"] = json!("base64");
            data["content"] = json!(base64::engine::general_purpose::STANDARD.encode(text.as_bytes()));
        }
        Err(e) => {
            data["encoding"] = json!("base64");
            data["content"] = json!(base64::engine::general_purpose::STANDARD.encode(e.as_bytes()));
        }
    }
    // Text that escapes long in JSON (control characters) could still not fit.
    if data.to_string().len() > super::MAX_DATA_BYTES - 1_000 {
        return Ok(pointer(size));
    }
    Ok(ToolOutput { text: untrusted("The file's content:", &data), count: Some(1), detail: None })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mail_sources_are_parsed_with_slashes_in_the_folder() {
        assert_eq!(mail_source("attachment:Work/Projects/42/2.1"), Some(("Work/Projects".into(), 42, "2.1".into())));
        assert_eq!(mail_source("attachment:INBOX/7/1"), Some(("INBOX".into(), 7, "1".into())));
        assert_eq!(mail_source("upload"), None);
        assert_eq!(mail_source("attachment:INBOX/x/1"), None);
        assert_eq!(source_kind("attachment:INBOX/7/1"), "attachment");
        assert_eq!(source_kind("chat:main/!r:example.com/$e"), "chat");
        assert_eq!(source_kind("upload"), "upload");
    }

    #[test]
    fn content_fits_a_result() {
        // base64 of the largest content, with room for the rest of the result.
        assert!(MAX_CONTENT_BYTES.div_ceil(3) * 4 + 2_000 < super::super::MAX_DATA_BYTES as u64);
    }
}
