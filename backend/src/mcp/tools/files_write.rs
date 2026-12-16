//! Files tools that change without removing (`files.write`, issue #117):
//! a new folder, a new small text file, moving or renaming, tags. They run
//! the Files routes, so the web sees the change at once (realtime event)
//! and the text index follows. Nothing is ever deleted, trashed or
//! overwritten: a new file whose name is taken gets a numbered name, and
//! the user's existing files only move, get a new name or tags.

use axum::Json;
use axum::extract::Path;
use axum::Extension;
use serde::Deserialize;
use serde_json::{Value, json};

use super::files::files_db;
use super::{ToolCtx, ToolDef, ToolError, ToolOutput, answer, untrusted, user_db};
use crate::auth::app_tokens::SCOPE_FILES_WRITE;
use crate::files::db as fdb;
use crate::routes;

/// Largest text file an agent writes, in bytes.
pub(super) const MAX_TEXT_FILE: usize = 256 * 1024;
/// Most tags one call adds or removes.
const MAX_TAGS: usize = 20;

pub(super) const CREATE_FOLDER: ToolDef = ToolDef {
    name: "create_folder",
    title: "Create a folder",
    scope: SCOPE_FILES_WRITE,
    needs_login: false,
    read_only: false,
    description: "Create a folder in the user's Files: in parent_id (a folder's id from list_files), or at the top of \
My files without it. A name already used in that folder is refused. Only when the user has asked for it.",
    schema: || {
        json!({ "type": "object", "properties": {
            "name": { "type": "string", "maxLength": 255 },
            "parent_id": { "type": "integer", "minimum": 1, "description": "The folder to create it in; none: the top of My files" }
        }, "required": ["name"] })
    },
};

pub(super) const CREATE_TEXT_FILE: ToolDef = ToolDef {
    name: "create_text_file",
    title: "Save a text file",
    scope: SCOPE_FILES_WRITE,
    needs_login: false,
    read_only: false,
    description: "Save text as a new file in the user's Files (at most 256 KB). Only plain text and data files, by the \
name's extension: .txt, .text, .log, .md, .markdown, .csv, .tsv, .json, .yaml, .yml, .toml, .ics, .vcf, or none (plain \
text); any other name is refused. In folder_id, or at the top of My files. It never \
replaces a file: when the name is taken the new file gets a numbered name (the result gives it). Its version is marked \
as made by an agent. Only when the user has asked for it.",
    schema: || {
        json!({ "type": "object", "properties": {
            "name": { "type": "string", "maxLength": 255, "description": "The file's name, e.g. summary.md" },
            "text": { "type": "string", "description": "The file's content (UTF-8)" },
            "folder_id": { "type": "integer", "minimum": 1, "description": "The folder to save it in; none: the top of My files" }
        }, "required": ["name", "text"] })
    },
};

pub(super) const MOVE_FILE: ToolDef = ToolDef {
    name: "move_file",
    title: "Move or rename a file",
    scope: SCOPE_FILES_WRITE,
    needs_login: false,
    read_only: false,
    description: "Move a file or folder (with what is in it) to another folder, rename it, or both. folder_id: the \
folder to move it into, or null for the top of My files; leave it out to keep it where it is. name: a new name. An item \
in the trash, a name already used in the target folder, and a folder into itself are refused. Only when the user has \
asked for it.",
    schema: || {
        json!({ "type": "object", "properties": {
            "file_id": { "type": "integer", "minimum": 1 },
            "folder_id": { "type": ["integer", "null"], "minimum": 1, "description": "The folder to move it into; null: the top of My files; absent: stays" },
            "name": { "type": "string", "maxLength": 255, "description": "A new name" }
        }, "required": ["file_id"] })
    },
};

pub(super) const ADD_TAGS: ToolDef = ToolDef {
    name: "add_file_tags",
    title: "Tag a file",
    scope: SCOPE_FILES_WRITE,
    needs_login: false,
    read_only: false,
    description: "Add tags to a file or folder. Tags are the user's (the same as on mail), by name or id; they must \
exist: an unknown name is refused with the names there are. Only when the user has asked for it.",
    schema: tags_schema,
};

pub(super) const REMOVE_TAGS: ToolDef = ToolDef {
    name: "remove_file_tags",
    title: "Untag a file",
    scope: SCOPE_FILES_WRITE,
    needs_login: false,
    read_only: false,
    description: "Remove tags from a file or folder (by name or id). The tags themselves stay. Only when the user has \
asked for it.",
    schema: tags_schema,
};

fn tags_schema() -> Value {
    json!({ "type": "object", "properties": {
        "file_id": { "type": "integer", "minimum": 1 },
        "tags": { "type": "array", "items": { "type": "string" }, "minItems": 1, "maxItems": MAX_TAGS, "description": "Tag names or ids" }
    }, "required": ["file_id", "tags"] })
}

/// The file as the routes answered it, for the agent.
fn file_result(v: &Value) -> Value {
    let tags: Vec<&str> = v["tags"].as_array().map(|t| t.iter().filter_map(|t| t["name"].as_str()).collect()).unwrap_or_default();
    json!({ "id": v["id"], "name": v["name"], "kind": v["kind"], "parent_id": v["parent_id"], "tags": tags })
}

fn done(summary: &str, v: &Value) -> ToolOutput {
    ToolOutput {
        text: untrusted(summary, &file_result(v)),
        count: Some(1),
        detail: Some(json!({ "file_id": v["id"], "name": v["name"] })),
    }
}

/// A name the routes check again; here only for a clear message.
fn check_name(name: &str) -> Result<(), ToolError> {
    if name.trim().is_empty() {
        return Err("Give a name".into());
    }
    if name.chars().count() > 255 {
        return Err("The name is too long (at most 255 characters)".into());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// create_folder
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub(super) struct FolderArgs {
    name: String,
    parent_id: Option<i64>,
}

pub(super) async fn create_folder(ctx: &ToolCtx, a: FolderArgs) -> Result<ToolOutput, ToolError> {
    check_name(&a.name)?;
    let body = routes::files::CreateFolderBody { parent_id: a.parent_id, name: a.name };
    let v = answer(routes::files::create_folder(Extension(ctx.session.clone()), ctx.services.clone(), Json(body)).await).await?;
    Ok(done("Folder created:", &v))
}

// ---------------------------------------------------------------------------
// create_text_file
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub(super) struct TextFileArgs {
    name: String,
    text: String,
    folder_id: Option<i64>,
}

/// The plain text and data formats an agent may save, by extension, and
/// their types. Only these: a name that a system runs or follows when it is
/// opened (.cmd, .scr, .reg, .vbs, .ps1, .url, .desktop, .html, ...) is
/// refused even when its content is text, since drag-out puts the file on
/// the desktop under that name. Left out on purpose: .xml (a browser runs
/// the scripts of an XHTML document opened from disk), .ini (desktop.ini
/// changes a Windows folder), .svg, .sh.
const TEXT_TYPES: &[(&str, &str)] = &[
    ("txt", "text/plain"),
    ("text", "text/plain"),
    ("log", "text/plain"),
    ("md", "text/markdown"),
    ("markdown", "text/markdown"),
    ("csv", "text/csv"),
    ("tsv", "text/tab-separated-values"),
    ("json", "application/json"),
    ("yaml", "application/yaml"),
    ("yml", "application/yaml"),
    ("toml", "application/toml"),
    ("ics", "text/calendar"),
    ("vcf", "text/vcard"),
];

/// The content type of a text file named `name` (an extension of
/// [`TEXT_TYPES`], or none: plain text), or `None` for any other name.
fn text_mime(name: &str) -> Option<String> {
    let name = name.trim();
    // A hidden file (.bashrc, .htaccess) is not a document the user asked for.
    if name.starts_with('.') {
        return None;
    }
    let Some((_, ext)) = name.rsplit_once('.') else { return Some("text/plain".into()) };
    let ext = ext.to_ascii_lowercase();
    TEXT_TYPES.iter().find(|(e, _)| *e == ext).map(|(_, mime)| (*mime).to_string())
}

pub(super) async fn create_text_file(ctx: &ToolCtx, a: TextFileArgs) -> Result<ToolOutput, ToolError> {
    check_name(&a.name)?;
    if a.text.len() > MAX_TEXT_FILE {
        return Err(format!("The text is too long for a file an agent saves (at most {} KB)", MAX_TEXT_FILE / 1024).into());
    }
    let mime = text_mime(&a.name).ok_or_else(|| {
        ToolError::from(
            "create_text_file saves plain text and data files only: give the name one of the extensions .txt, .text, .log, .md, \
.markdown, .csv, .tsv, .json, .yaml, .yml, .toml, .ics, .vcf (or none, for plain text)",
        )
    })?;
    let by = format!("mcp:{}", ctx.token.id);
    let v = answer(routes::files::save_agent_file(&ctx.services, &ctx.session, a.folder_id, &a.name, mime, a.text.into_bytes(), by).await).await?;
    let summary = if v["name"].as_str() == Some(a.name.trim()) { "File saved:" } else { "File saved (the name was taken, so it got a new one):" };
    Ok(done(summary, &v))
}

// ---------------------------------------------------------------------------
// move_file
// ---------------------------------------------------------------------------

fn some_parent<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<i64>>, D::Error> {
    Ok(Some(Option::<i64>::deserialize(d)?))
}

#[derive(Deserialize)]
pub(super) struct MoveArgs {
    file_id: i64,
    #[serde(default, deserialize_with = "some_parent")]
    folder_id: Option<Option<i64>>,
    name: Option<String>,
}

pub(super) async fn move_file(ctx: &ToolCtx, a: MoveArgs) -> Result<ToolOutput, ToolError> {
    if a.folder_id.is_none() && a.name.is_none() {
        return Err("Give folder_id (null for the top of My files), name, or both".into());
    }
    if let Some(n) = &a.name {
        check_name(n)?;
    }
    // Moving something in the trash would bring it back by the side door.
    let id = a.file_id;
    files_db(ctx, move |c| fdb::get_live(c, id)).await?;
    let body = routes::files::PatchFileBody { name: a.name, parent_id: a.folder_id };
    let v = answer(routes::files::patch(Extension(ctx.session.clone()), ctx.services.clone(), Path(id.to_string()), Json(body)).await).await?;
    Ok(done("Moved:", &v))
}

// ---------------------------------------------------------------------------
// add_file_tags, remove_file_tags
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub(super) struct TagArgs {
    file_id: i64,
    tags: Vec<String>,
}

pub(super) async fn file_tags(ctx: &ToolCtx, a: TagArgs, add: bool) -> Result<ToolOutput, ToolError> {
    if a.tags.is_empty() || a.tags.len() > MAX_TAGS {
        return Err(format!("Give 1 to {MAX_TAGS} tags").into());
    }
    let all = user_db(ctx, crate::db::tags::all_tags).await?;
    let mut ids = Vec::new();
    let mut unknown = Vec::new();
    for asked in &a.tags {
        let wanted = asked.trim().to_lowercase();
        match all.iter().find(|t| t.id == asked.trim() || t.name.to_lowercase() == wanted) {
            Some(t) => ids.push(t.id.clone()),
            None => unknown.push(asked.clone()),
        }
    }
    if !unknown.is_empty() {
        let names: Vec<&str> = all.iter().map(|t| t.name.as_str()).collect();
        return Err(ToolError::quoting(
            "No tag of that name; agents use the user's existing tags (listed below). The user creates new ones in Rave.",
            json!({ "unknown": unknown, "tags": names }),
        ));
    }
    let id = a.file_id;
    files_db(ctx, move |c| fdb::get(c, id)).await?;
    ids.dedup();
    let mut last = Value::Null;
    for tag in ids {
        let (s, svc, path) = (ctx.session.clone(), ctx.services.clone(), Path((id.to_string(), tag)));
        let r = if add { routes::files::add_tag(Extension(s), svc, path).await } else { routes::files::remove_tag(Extension(s), svc, path).await };
        last = answer(r).await?;
    }
    Ok(done(if add { "Tagged:" } else { "Untagged:" }, &last))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_text_names_are_saved_as_text() {
        assert_eq!(text_mime("notes.txt").as_deref(), Some("text/plain"));
        assert_eq!(text_mime("summary.md").as_deref(), Some("text/markdown"));
        assert_eq!(text_mime("data.csv").as_deref(), Some("text/csv"));
        assert_eq!(text_mime("data.json").as_deref(), Some("application/json"));
        assert_eq!(text_mime("README").as_deref(), Some("text/plain"));
        assert_eq!(text_mime("Notes.TXT").as_deref(), Some("text/plain"));
        assert_eq!(text_mime("config.yml").as_deref(), Some("application/yaml"));
        assert_eq!(text_mime("anna.vcf").as_deref(), Some("text/vcard"));
        assert_eq!(text_mime("report.docx"), None);
        assert_eq!(text_mime("photo.jpg"), None);
    }

    #[test]
    fn names_a_system_runs_or_follows_are_refused() {
        for name in [
            "Setup.cmd", "run.bat", "Invoice 2026.scr", "fix.reg", "a.vbs", "a.js", "a.ps1", "open.url", "app.desktop", "page.html",
            "page.htm", "image.svg", "feed.xml", "desktop.ini", "x.sh", "x.command", "x.wsf", "x.lnk", "x.hta", "x.jar", "a.txt.exe",
            "notes.md.cmd", ".bashrc", ".htaccess",
        ] {
            assert_eq!(text_mime(name), None, "{name}");
        }
    }
}
