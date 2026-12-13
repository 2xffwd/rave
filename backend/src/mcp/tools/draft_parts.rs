//! HTML and attachments in AI agents' drafts (`create_draft`, `draft_reply`;
//! docs/mcp.md "Drafts"). The HTML an agent writes is sanitized here, on the
//! server (the agent is not Rave's editor), with the rules the web app's
//! `sanitizeHtml` uses for HTML it puts into its own pages: no scripts, event
//! handlers, forms, frames, `<style>` or `<link>`; inline styles stay. Links
//! and images only to the web (http, https) and mailto:, never relative, so
//! no `cid:` or Rave URL (`/api/inline/...`) brings other mail's images in.
//!
//! Files go on the draft as the compose window puts them there
//! (`routes::attachments::stage_files`), so the user sees them when opening
//! the draft and Send (or `send_draft`, through the Outbox) sends them: files
//! from the user's mail (a message's attachment, by folder, uid and the id or
//! file name `get_message` lists; needs mail.read) and small files given
//! inline as base64.

use std::collections::{HashMap, HashSet};

use base64::Engine;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{ToolCtx, ToolError, message_detail, require_folder};
use crate::auth::app_tokens::{SCOPE_MAIL_READ, has_scope};
use crate::routes;
use crate::routes::attachments::{MAX_ATTACHMENT_SIZE, NewDraftFile};

/// Most files on one agent's draft.
pub const MAX_ATTACHMENTS: usize = 20;
/// Largest file given inline (decoded); a tool call is at most 1 MB.
pub const MAX_INLINE_FILE: usize = 512 * 1024;
/// Inline files of one call together (decoded).
pub const MAX_INLINE_TOTAL: usize = 700 * 1024;
/// All files of one draft together: what one file of the compose window may be.
pub const MAX_FILES_TOTAL: usize = MAX_ATTACHMENT_SIZE;
/// Longest HTML body an agent may give (characters, before sanitizing).
pub const MAX_DRAFT_HTML: usize = 200_000;

/// One file for the draft: from the user's mail (`folder`, `uid` and
/// `attachment_id` or `filename`) or inline (`filename`, `content_type`,
/// `base64`).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttachmentArg {
    folder: Option<String>,
    uid: Option<u32>,
    /// A string as get_message gives it; a number is taken too.
    attachment_id: Option<Value>,
    filename: Option<String>,
    content_type: Option<String>,
    base64: Option<String>,
}

/// The schema of the `attachments` argument.
pub fn attachments_schema() -> Value {
    json!({
        "type": "array",
        "maxItems": MAX_ATTACHMENTS,
        "description": format!("Files to attach (at most {MAX_ATTACHMENTS}, {} MB together). Either a file from the user's mail: \
folder, uid and attachment_id (or filename) as get_message lists the message's attachments (needs the scope mail.read). Or a \
small file given inline: filename, content_type (e.g. text/csv; default application/octet-stream) and base64 (at most {} KB \
each, {} KB together).", MAX_FILES_TOTAL / (1024 * 1024), MAX_INLINE_FILE / 1024, MAX_INLINE_TOTAL / 1024),
        "items": { "type": "object", "properties": {
            "folder": { "type": "string", "description": "From mail: the message's folder" },
            "uid": { "type": "integer", "description": "From mail: the message's uid" },
            "attachment_id": { "type": "string", "description": "From mail: the attachment's id from get_message" },
            "filename": { "type": "string", "description": "Inline: the file's name. From mail: picks the attachment by name when attachment_id is left out" },
            "content_type": { "type": "string", "description": "Inline: the file's type" },
            "base64": { "type": "string", "description": "Inline: the file's content, base64" }
        } }
    })
}

/// Agent HTML made safe for a draft (see the module comment).
pub fn sanitize_html(html: &str) -> String {
    ammonia::Builder::default()
        .add_tags(["font"])
        .add_tag_attributes("font", ["color", "face", "size"])
        .add_tag_attributes("table", ["width", "border", "cellpadding", "cellspacing", "align"])
        .add_tag_attributes("td", ["width", "align", "valign"])
        .add_tag_attributes("th", ["width", "align", "valign"])
        .add_generic_attributes(["style", "dir"])
        .url_schemes(HashSet::from(["http", "https", "mailto"]))
        .url_relative(ammonia::UrlRelative::Deny)
        .clean(html)
        .to_string()
}

/// The agent's HTML, sanitized; refused when too long, or when it still
/// names Rave's inline-image URLs (in a style or text: Send would attach the
/// image they name).
pub fn clean_html(html: &str) -> Result<String, ToolError> {
    if html.chars().count() > MAX_DRAFT_HTML {
        return Err(format!("The HTML may be at most {MAX_DRAFT_HTML} characters").into());
    }
    let clean = sanitize_html(html);
    if clean.contains("/api/inline/") {
        return Err("The HTML refers to Rave's own image URLs (/api/inline/...); leave them out".into());
    }
    Ok(clean)
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The original quoted below an HTML reply, as the web's reply quote looks
/// (`buildReplyQuoteHtml`), with the original's text (not its HTML, which
/// would bring its remote and inline images along).
pub fn quote_html(text: &str, from: &str, date: &str) -> String {
    let (text, truncated) = super::cut(text, 20_000);
    let mut lines: Vec<String> = text.split('\n').map(|l| escape(l.strip_suffix('\r').unwrap_or(l))).collect();
    if truncated {
        lines.push("[…]".into());
    }
    format!(
        "<p>On {}, {} wrote:</p><blockquote style=\"margin:0 0 0 0.8ex;border-left:1px solid #ccc;padding-left:1ex\">{}</blockquote>",
        escape(date),
        escape(from),
        lines.join("<br>")
    )
}

/// A file name an agent gives: one name (no folders), no control characters.
fn check_filename(name: &str) -> Result<String, ToolError> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 255 {
        return Err("Each inline file needs a filename of at most 255 characters".into());
    }
    if name == "." || name == ".." || name.contains(['/', '\\']) || name.chars().any(char::is_control) {
        return Err("A filename is one name: no folders (/ or \\), no control characters".into());
    }
    Ok(name.to_string())
}

/// A MIME type as `type/subtype` (no parameters), lower-cased.
fn check_content_type(ct: Option<&str>) -> Result<String, ToolError> {
    let ct = ct.map(str::trim).filter(|c| !c.is_empty()).unwrap_or("application/octet-stream").to_ascii_lowercase();
    let token = |s: &str| {
        !s.is_empty() && s.len() <= 100 && s.chars().all(|c| c.is_ascii_alphanumeric() || "!#$&^_.+-".contains(c))
    };
    match ct.split_once('/') {
        Some((t, sub)) if token(t) && token(sub) => Ok(ct),
        _ => Err("content_type must be a type such as text/plain or application/pdf".into()),
    }
}

/// The name a file from mail gets on the draft: as the download names it
/// (no control characters), without any folder part.
fn mail_filename(raw: Option<&str>, index: usize) -> String {
    let name: String = raw.unwrap_or("").chars().filter(|c| !c.is_control()).collect();
    let name = name.rsplit(['/', '\\']).next().unwrap_or("").trim().to_string();
    if name.is_empty() || name == "." || name == ".." { format!("attachment_{index}") } else { name }
}

/// A message's attachments as get_message lists them: (id, filename, content
/// type) of those not shown in the text.
fn listed(detail: &Value) -> Vec<(String, Option<String>, String)> {
    detail["attachments"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter(|x| !x["inline"].as_bool().unwrap_or(false))
                .map(|x| {
                    (
                        x["id"].as_str().unwrap_or("").to_string(),
                        x["filename"].as_str().map(str::to_string),
                        x["content_type"].as_str().unwrap_or("").to_string(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// What to take from one message.
enum Pick {
    Id(String),
    Name(String),
}

/// The files for a draft: `forward` (a message's attachments, as a forward
/// takes them: not the images in its text, not a PGP signature) first, then
/// `args` in order. Checks scopes, names, types and sizes before anything is
/// written.
pub async fn collect(ctx: &ToolCtx, forward: Option<(&str, u32, &Value)>, args: Vec<AttachmentArg>) -> Result<Vec<NewDraftFile>, ToolError> {
    if args.len() > MAX_ATTACHMENTS {
        return Err(format!("At most {MAX_ATTACHMENTS} attachments").into());
    }
    let from_mail = forward.is_some() || args.iter().any(|a| a.base64.is_none());
    if from_mail && !has_scope(&ctx.token.scope, SCOPE_MAIL_READ) {
        return Err("Attaching files from the user's mail reads that mail, which needs the scope mail.read as well (this token \
does not have it). Give the files inline (filename, content_type, base64), or create a token with mail.read."
            .into());
    }

    // Each file in order: from mail (folder, uid, which) or inline (ready).
    enum Item {
        Mail(String, u32, Pick),
        Inline(NewDraftFile),
    }
    let mut items = Vec::new();
    if let Some((folder, uid, detail)) = forward {
        for (id, _, ct) in listed(detail) {
            if !ct.eq_ignore_ascii_case("application/pgp-signature") {
                items.push(Item::Mail(folder.to_string(), uid, Pick::Id(id)));
            }
        }
    }
    let mut inline_total = 0usize;
    for a in args {
        if let Some(b64) = a.base64 {
            if a.folder.is_some() || a.uid.is_some() || a.attachment_id.is_some() {
                return Err("An attachment is either from mail (folder, uid, attachment_id) or inline (base64), not both".into());
            }
            let filename = check_filename(a.filename.as_deref().unwrap_or(""))?;
            let content_type = check_content_type(a.content_type.as_deref())?;
            let b64: String = b64.chars().filter(|c| !c.is_ascii_whitespace()).collect();
            if b64.len() / 4 * 3 > MAX_INLINE_FILE + 3 {
                return Err(format!("An inline file may be at most {} KB", MAX_INLINE_FILE / 1024).into());
            }
            let data = base64::engine::general_purpose::STANDARD
                .decode(b64.as_bytes())
                .map_err(|_| ToolError::from(format!("The base64 of {filename} does not decode")))?;
            if data.len() > MAX_INLINE_FILE {
                return Err(format!("An inline file may be at most {} KB", MAX_INLINE_FILE / 1024).into());
            }
            inline_total += data.len();
            if inline_total > MAX_INLINE_TOTAL {
                return Err(format!("Inline files may be at most {} KB together", MAX_INLINE_TOTAL / 1024).into());
            }
            items.push(Item::Inline(NewDraftFile { filename, content_type, data }));
        } else {
            let (Some(folder), Some(uid)) = (a.folder, a.uid) else {
                return Err("Each attachment needs folder and uid (a file from mail) or filename and base64 (an inline file)".into());
            };
            if a.content_type.is_some() {
                return Err("content_type is only for inline files; a file from mail keeps its own".into());
            }
            let pick = match (a.attachment_id, a.filename) {
                (Some(Value::String(id)), _) => Pick::Id(id),
                (Some(Value::Number(n)), _) => Pick::Id(n.to_string()),
                (Some(_), _) => return Err("attachment_id is the id get_message gives, e.g. \"0\"".into()),
                (None, Some(name)) => Pick::Name(name),
                (None, None) => return Err("Give the attachment's attachment_id (or filename) as get_message lists it".into()),
            };
            items.push(Item::Mail(folder, uid, pick));
        }
    }
    if items.len() > MAX_ATTACHMENTS {
        return Err(format!("At most {MAX_ATTACHMENTS} attachments (the forwarded ones included)").into());
    }

    // Each message read once: what get_message lists, and its files.
    let mut messages: HashMap<(String, u32), (Value, crate::imap::types::ImapMessageBody)> = HashMap::new();
    let mut files = Vec::new();
    let mut total = 0usize;
    for item in items {
        let file = match item {
            Item::Inline(f) => f,
            Item::Mail(folder, uid, pick) => {
                let key = (folder.clone(), uid);
                if !messages.contains_key(&key) {
                    require_folder(ctx, &folder).await?;
                    let detail = message_detail(ctx, &folder, uid).await?;
                    let creds = routes::messages::build_creds(&ctx.session);
                    let body = ctx
                        .services
                        .imap_client
                        .fetch_body(&creds, &folder, uid)
                        .await
                        .map_err(|_| ToolError::from("Rave could not read the message's attachments from the mail server"))?;
                    messages.insert(key.clone(), (detail, body));
                }
                let (detail, body) = &messages[&key];
                let shown = listed(detail);
                let id = match pick {
                    Pick::Id(id) => id,
                    Pick::Name(name) => {
                        let hits: Vec<&String> = shown.iter().filter(|(_, n, _)| n.as_deref() == Some(name.as_str())).map(|(id, _, _)| id).collect();
                        match hits.as_slice() {
                            [one] => (*one).clone(),
                            [] => {
                                let names: Vec<&Option<String>> = shown.iter().map(|(_, n, _)| n).collect();
                                return Err(ToolError::quoting(
                                    "The message has no attachment of that name. Its attachments (names from the mail):",
                                    json!({ "asked_for": name, "attachments": names }),
                                ));
                            }
                            _ => return Err("Several attachments have that name: give attachment_id from get_message".into()),
                        }
                    }
                };
                if !shown.iter().any(|(i, _, _)| *i == id) {
                    return Err(ToolError::quoting(
                        "No attachment with that id on the message (get_message lists them):",
                        json!({ "folder": folder, "uid": uid, "attachment_id": id }),
                    ));
                }
                let index: usize = id.parse().map_err(|_| ToolError::from("Not an attachment id"))?;
                let Some(att) = body.attachments.get(index) else {
                    return Err("The attachment is no longer on the message".into());
                };
                if att.data.len() > MAX_ATTACHMENT_SIZE {
                    return Err(ToolError::quoting(
                        format!("A file over {} MB cannot go on a draft:", MAX_ATTACHMENT_SIZE / (1024 * 1024)),
                        json!({ "filename": att.filename }),
                    ));
                }
                let filename = mail_filename(att.filename.as_deref(), index);
                let content_type = routes::messages::attachment_content_type(&att.content_type, Some(&filename), &att.data);
                NewDraftFile { filename, content_type, data: att.data.clone() }
            }
        };
        total += file.data.len();
        if total > MAX_FILES_TOTAL {
            return Err(format!("The attachments may be at most {} MB together", MAX_FILES_TOTAL / (1024 * 1024)).into());
        }
        files.push(file);
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_loses_scripts_handlers_and_foreign_urls() {
        let dirty = r#"<p style="color:red" onclick="x()">Hi <b>Bob</b></p><script>alert(1)</script><style>body{}</style>
<a href="javascript:alert(1)">j</a><a href="https://example.com/x">w</a><img src="cid:logo@x"><img src="/api/inline/abc/1/x.png">
<iframe src="https://example.com"></iframe><form><input name="p"></form><font color="blue">f</font>"#;
        let clean = sanitize_html(dirty);
        for gone in ["script", "alert", "onclick", "<style", "javascript:", "cid:", "/api/inline", "iframe", "<form", "<input"] {
            assert!(!clean.contains(gone), "{gone} left in {clean}");
        }
        for kept in [r#"style="color:red""#, "<b>Bob</b>", "https://example.com/x", r#"<font color="blue">"#] {
            assert!(clean.contains(kept), "{kept} missing from {clean}");
        }
    }

    #[test]
    fn filenames_and_types_are_checked() {
        assert_eq!(check_filename(" report.csv ").unwrap(), "report.csv");
        for bad in ["", "..", "../x", "a/b", "a\\b", "a\nb"] {
            assert!(check_filename(bad).is_err(), "{bad:?}");
        }
        assert_eq!(check_content_type(None).unwrap(), "application/octet-stream");
        assert_eq!(check_content_type(Some("Text/CSV")).unwrap(), "text/csv");
        for bad in ["text", "text/plain; charset=x", "a/b\r\nX: y", "/x"] {
            assert!(check_content_type(Some(bad)).is_err(), "{bad:?}");
        }
        assert_eq!(mail_filename(Some("../../etc/passwd"), 0), "passwd");
        assert_eq!(mail_filename(Some("\u{1}"), 2), "attachment_2");
    }

    #[test]
    fn the_html_quote_is_escaped_text() {
        let q = quote_html("<b>x</b>\r\nline 2", "bob@example.com", "2026-11-02");
        assert!(q.contains("&lt;b&gt;x&lt;/b&gt;<br>line 2"), "{q}");
        assert!(q.starts_with("<p>On 2026-11-02, bob@example.com wrote:</p><blockquote"), "{q}");
    }
}
