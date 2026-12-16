//! `DEMO_MODE`: a public demo where anyone signs in to one shared, made-up
//! mailbox (deploy/demo). Visitors are assumed hostile, so the demo is closed
//! by default and opened route by route:
//!
//! - [`AppConfig::apply_demo_mode`](crate::config::AppConfig::apply_demo_mode)
//!   switches off every feature that reaches other servers (other accounts,
//!   OAuth, sending through other servers, the image proxy, push relays) or
//!   changes the account (password, administration, two-step verification).
//! - [`guard`] lets through only the changes listed in [`WRITES`]: anything
//!   else that is not a GET (uploads, imports, key and push registration,
//!   every route added later) is refused with 403 `DEMO_MODE`. Reads are open
//!   except those in [`READS_REFUSED`] (other visitors' sessions and devices,
//!   lookups on other servers, exports as mbox). It also caps request bodies, limits sends,
//!   new drafts, searches and other changes per client address, and lets the
//!   pages be framed by `DEMO_FRAME_ANCESTORS`.
//!   Changes are counted per client and over all clients together; text
//!   fields are capped at [`MAX_FIELD`] bytes (bodies at [`MAX_BODY_FIELD`])
//!   and the tables visitors fill at [`ROW_CAPS`] rows.
//! - [`DemoSink`] stands in for SMTP: a message "sent" is delivered over LMTP
//!   to recipients in the demo login's own domain (on the demo's Dovecot) and
//!   dropped for everyone else, so no mail ever leaves. What it delivers is
//!   plain text from the demo identity, marked as a visitor's.
//! - Files (with `FILES_ENABLED`, as the demo runs): browsing and opening
//!   the seeded files, folders, rename, move, trash and restore, tags and
//!   versions; no uploads, new versions, *Save to Files* or emptying the
//!   trash. `DEMO_SEEDING` (set by `demo.sh seed` only) lets the seed upload
//!   its example files. The document editors (`OFFICE_EDITOR_URL`) open
//!   files read-only: every route that would keep what they hand back (a
//!   new version, a new document, an upload as *Save as*, a picture edit, a
//!   saved attachment or chat file) is refused here, whatever the editor or
//!   the web does. Imports (Drive, Takeout) are refused too.
//! - `/privacy.html` is the demo's own privacy text ([`PRIVACY_PAGE`]).
//! - Chat (feature `matrix`, against the demo's own internal homeserver):
//!   reading, and in the joined (seeded) rooms text messages, replies,
//!   threads, edits, reactions, read markers and per-room notification
//!   settings, counted as [`Class::Chat`]. Refused: uploads (pictures, voice,
//!   files, custom-emoji reactions), joining, leaving and new chats with
//!   anyone (`chat/direct`, `chat/new`, `chat/people`, `chat/address`),
//!   turning chat off, every bridge route, an
//!   external Matrix account (and `MATRIX_EXTERNAL` stops the start, see
//!   [`chat_env_problem`]), key recovery and verification, and pictures
//!   from any other homeserver.

use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{FromRequestParts, Request};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::config::{AppConfig, DemoConfig};
use crate::smtp::client::{SendableMessage, SmtpClient, SmtpCredentials, SmtpError};

/// The error code of everything the demo refuses.
pub const DEMO_MODE: &str = "DEMO_MODE";
/// A demo rate limit or size cap.
pub const DEMO_LIMIT: &str = "DEMO_LIMIT";

/// What a change counts against.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Class {
    /// Any other change.
    Write,
    /// A message leaves (into the sink): send, send later, invitation answers.
    Send,
    /// A draft saved (only new drafts count; the body is capped).
    Draft,
    Search,
    /// A chat message: sent, edited or forwarded.
    Chat,
}

/// The changes the demo allows: method, path below `/api` with `*` for one
/// segment, and what they count against. Everything else that is not a read
/// is refused. Not here on purpose: uploads (draft attachments, contacts and
/// calendar imports, the share target), other accounts, sending through other
/// servers, calendar subscriptions (they fetch URLs), PGP keys, push
/// subscriptions, two-step verification, app tokens,
/// password change, signing other sessions out, administration, rebuilding
/// the search index, unsubscribing (it would contact the sender's server),
/// signing in with a password (the demo signs in through `auth/demo`), new or
/// deleted identities (and [`identity_change_refused`] keeps the name and
/// address of the existing ones), and the jobs that run over many messages
/// (merge, restore as a folder, archive a folder as tags, resume, and the
/// actions of "Select all N matching" with their undo).
const WRITES: &[(Method, &str, Class)] = &[
    (Method::POST, "auth/demo", Class::Write),
    (Method::POST, "auth/logout", Class::Write),
    (Method::DELETE, "auth/accounts/*", Class::Write),
    (Method::POST, "folders", Class::Write),
    (Method::PATCH, "folders/*", Class::Write),
    (Method::DELETE, "folders/*", Class::Write),
    (Method::PATCH, "folders/*/subscribe", Class::Write),
    (Method::POST, "folders/*/mark-all-read", Class::Write),
    (Method::POST, "folders/mark-all-read", Class::Write),
    (Method::POST, "messages/by-message-id", Class::Write),
    (Method::POST, "messages/*/*/report-spam", Class::Write),
    (Method::POST, "messages/*/*/report-ham", Class::Write),
    (Method::PATCH, "messages/*/*/flags", Class::Write),
    (Method::PATCH, "messages/*/flags/bulk", Class::Write),
    (Method::POST, "messages/move", Class::Write),
    (Method::POST, "messages/move/bulk", Class::Write),
    (Method::DELETE, "messages/*/*", Class::Write),
    (Method::POST, "messages/*/delete/bulk", Class::Write),
    (Method::POST, "messages/*/*/invite", Class::Send),
    (Method::POST, "messages/send", Class::Send),
    (Method::POST, "snooze", Class::Write),
    (Method::POST, "snooze/unsnooze", Class::Write),
    (Method::POST, "outbox", Class::Send),
    (Method::DELETE, "outbox/*", Class::Write),
    (Method::POST, "outbox/*/retry", Class::Send),
    (Method::POST, "outbox/*/send-now", Class::Send),
    (Method::POST, "drafts/reply-for", Class::Write),
    (Method::POST, "drafts/*", Class::Draft),
    (Method::DELETE, "drafts/*", Class::Write),
    (Method::DELETE, "drafts/*/attachments/*", Class::Write),
    (Method::POST, "search", Class::Search),
    (Method::POST, "search/recent", Class::Write),
    (Method::POST, "search/recent/remove", Class::Write),
    (Method::POST, "search/saved", Class::Write),
    (Method::PUT, "search/saved/*", Class::Write),
    (Method::DELETE, "search/saved/*", Class::Write),
    (Method::POST, "templates", Class::Write),
    (Method::PUT, "templates/*", Class::Write),
    (Method::DELETE, "templates/*", Class::Write),
    (Method::POST, "contact-groups", Class::Write),
    (Method::PUT, "contact-groups/*", Class::Write),
    (Method::DELETE, "contact-groups/*", Class::Write),
    (Method::POST, "contact-groups/*/members", Class::Write),
    (Method::DELETE, "contact-groups/*/members/*", Class::Write),
    (Method::POST, "tags", Class::Write),
    (Method::PUT, "tags/*", Class::Write),
    (Method::DELETE, "tags/*", Class::Write),
    (Method::POST, "tags/*/messages", Class::Write),
    (Method::POST, "tags/*/messages/bulk", Class::Write),
    (Method::DELETE, "tags/*/messages/*/*", Class::Write),
    // "Select all N matching" may count; its actions run over many messages (refused).
    (Method::POST, "bulk-jobs/count", Class::Search),
    (Method::POST, "tag-jobs/*/cancel", Class::Write),
    (Method::DELETE, "tag-jobs/*", Class::Write),
    (Method::POST, "contacts", Class::Write),
    (Method::DELETE, "contacts/*", Class::Write),
    // Duplicates: the demo's own contacts merged, dismissed and undone.
    (Method::POST, "contacts/duplicates/dismiss", Class::Write),
    (Method::DELETE, "contacts/duplicates/dismiss", Class::Write),
    (Method::POST, "contacts/merge", Class::Write),
    (Method::POST, "contacts/merge/all", Class::Write),
    (Method::POST, "contacts/link", Class::Write),
    (Method::PUT, "contacts/*/favorite", Class::Write),
    (Method::DELETE, "contacts/people/*", Class::Write),
    (Method::PUT, "contacts/people/*/primary", Class::Write),
    (Method::POST, "contacts/merges/*/undo", Class::Write),
    (Method::PUT, "contacts/settings", Class::Write),
    (Method::POST, "contacts/chat-suggestions/link", Class::Write),
    (Method::POST, "contacts/chat-suggestions/dismiss", Class::Write),
    (Method::DELETE, "contacts/chat-suggestions/dismiss", Class::Write),
    (Method::POST, "contacts/chat-links/*/undo", Class::Write),
    (Method::PUT, "identities/*", Class::Write),
    (Method::PUT, "settings/display", Class::Write),
    // An example account's dot colour in the inbox (nothing reaches its server).
    (Method::PUT, "fetch-accounts/*/colour", Class::Write),
    (Method::PUT, "settings/notifications", Class::Write),
    (Method::PUT, "settings/vacation", Class::Write),
    (Method::POST, "tasks", Class::Write),
    (Method::PATCH, "tasks/*", Class::Write),
    (Method::DELETE, "tasks/*", Class::Write),
    (Method::POST, "tasks/lists", Class::Write),
    (Method::PUT, "tasks/lists/*", Class::Write),
    (Method::DELETE, "tasks/lists/*", Class::Write),
    (Method::PUT, "tasks/lists/*/board", Class::Write),
    (Method::PUT, "tasks/*/place", Class::Write),
    // Labels, milestones, *Archive done as release* and comments of those
    // lists (Rave's own comments; a shared board's would be chat messages,
    // but the demo has no shared boards).
    (Method::PUT, "tasks/lists/*/labels", Class::Write),
    (Method::PUT, "tasks/lists/*/milestones", Class::Write),
    (Method::POST, "tasks/lists/*/release", Class::Write),
    (Method::POST, "tasks/*/comments", Class::Write),
    (Method::DELETE, "tasks/*/comments/*", Class::Write),
    (Method::POST, "calendar/events", Class::Write),
    (Method::PUT, "calendar/events/*", Class::Write),
    (Method::DELETE, "calendar/events/*", Class::Write),
    (Method::POST, "calendar/events/*/respond", Class::Send),
    (Method::PUT, "calendar/settings", Class::Write),
    (Method::POST, "calendar/meeting-templates", Class::Write),
    (Method::DELETE, "calendar/meeting-templates/*", Class::Write),
    (Method::PUT, "calendar/stickers/*", Class::Write),
    (Method::DELETE, "calendar/stickers/*", Class::Write),
    (Method::POST, "filters", Class::Write),
    (Method::PUT, "filters/*", Class::Write),
    (Method::DELETE, "filters/*", Class::Write),
    (Method::POST, "filters/apply", Class::Write),
    (Method::POST, "filters/junk-sender", Class::Write),
    (Method::POST, "account/export-notice/dismiss", Class::Write),
    // Chat (see the module comment). Turning chat on for the demo login on
    // the demo's own homeserver: the seed does it once; later it is a no-op.
    (Method::POST, "chat/connect/internal", Class::Write),
    (Method::POST, "chat/rooms/*/messages", Class::Chat),
    (Method::PUT, "chat/rooms/*/events/*", Class::Chat),
    (Method::DELETE, "chat/rooms/*/events/*", Class::Write),
    (Method::POST, "chat/rooms/*/events/*/forward", Class::Chat),
    (Method::POST, "chat/rooms/*/events/*/reactions", Class::Write),
    (Method::DELETE, "chat/rooms/*/events/*/reactions", Class::Write),
    (Method::POST, "chat/rooms/*/events/*/follow", Class::Write),
    (Method::POST, "chat/rooms/*/read", Class::Write),
    (Method::PUT, "chat/rooms/*/typing", Class::Write),
    (Method::POST, "chat/rooms/*/unread", Class::Write),
    (Method::PUT, "chat/rooms/*/notify", Class::Write),
    (Method::POST, "chat/read-all", Class::Write),
    (Method::POST, "chat/viewing", Class::Write),
    (Method::PUT, "chat/saved", Class::Write),
    (Method::DELETE, "chat/saved", Class::Write),
    // Naming a chat person after a contact (the contacts are the demo's own).
    (Method::PUT, "chat/links", Class::Write),
    // Files: folders, rename, move, trash and restore, tags and versions of
    // the seeded files. Not uploads or saves (new bytes: `files`,
    // `files/new`, `files/*/content`, `.../save-to-files`) nor emptying the
    // trash.
    (Method::POST, "files/folders", Class::Write),
    (Method::PATCH, "files/*", Class::Write),
    (Method::DELETE, "files/*", Class::Write),
    (Method::POST, "files/*/restore", Class::Write),
    (Method::POST, "files/*/versions/*/restore", Class::Write),
    (Method::PUT, "files/*/versions/*/pin", Class::Write),
    (Method::PUT, "files/*/tags/*", Class::Write),
    (Method::DELETE, "files/*/tags/*", Class::Write),
];

/// Largest upload `demo.sh seed` sends while `DEMO_SEEDING` lets it fill
/// Files (one generated example file a request).
const SEED_UPLOAD_MAX: usize = 16 * 1024 * 1024;

/// Reads the demo refuses (path prefixes below `/api`): the shared account's
/// sessions and push devices would show other visitors' addresses and
/// browsers; the rest reaches other servers or belongs to refused features.
const READS_REFUSED: &[&str] = &[
    "auth/sessions",
    "admin",
    "push",
    "fetch-accounts",
    "calendar/google",
    // Subscribing fetches URLs from the server.
    "calendar/subscriptions",
    // CalDAV accounts sign in to other servers.
    "calendar/caldav",
    "pgp/wkd",
    "mfa/passkeys",
    "mfa/second-factor",
    "tokens",
    // Webhooks post to addresses visitors would type.
    "webhooks",
    "badge",
    "img",
    // Sender images are looked up on other servers.
    "avatars",
    "link",
    "identities/smtp",
    // Chat: the bridges (network sign-ins), and connecting an external
    // Matrix account (device-code status, the OAuth callback).
    "chat/bridges",
    "chat/connect",
    // Export as mbox: a whole folder pulled through the shared server.
    "export",
];

/// Longest text value in a change (JSON string), in bytes, except
/// [`BODY_FIELDS`].
const MAX_FIELD: usize = 1024;
/// Longest body-like text value (a template, signature, description, ...).
const MAX_BODY_FIELD: usize = 8 * 1024;
/// JSON keys whose values are bodies (see [`MAX_BODY_FIELD`]).
const BODY_FIELDS: &[&str] = &[
    "body", "body_html", "bodyHtml", "html", "text", "signature_html", "signatureHtml", "description", "notes", "attendees",
    // A chat message's HTML (its `body` is the plain text).
    "formatted",
];

/// Most rows visitors can make, all together, per table: (method, path
/// pattern, table, cap). The seed stays well below each.
const ROW_CAPS: &[(Method, &str, &str, i64)] = &[
    (Method::POST, "contacts", "contacts", 200),
    (Method::POST, "tags", "tags", 50),
    (Method::POST, "calendar/events", "calendar_events", 150),
    (Method::POST, "tasks", "tasks", 300),
    (Method::POST, "tasks/lists", "task_lists", 20),
    (Method::POST, "tasks/*/comments", "task_comments", 300),
    (Method::POST, "filters", "filter_rules", 20),
    (Method::POST, "contact-groups", "contact_groups", 20),
    (Method::POST, "contact-groups/*/members", "contact_group_members", 300),
    (Method::POST, "templates", "templates", 20),
    (Method::POST, "search/saved", "saved_searches", 20),
    (Method::POST, "calendar/meeting-templates", "meeting_templates", 20),
    (Method::PUT, "calendar/stickers/*", "calendar_stickers", 100),
    (Method::POST, "folders", "folders", 60),
    (Method::PUT, "chat/links", "chat_contact_links", 100),
    (Method::POST, "files/folders", "files", 300),
    (Method::POST, "files/*/versions/*/restore", "file_versions", 500),
    (Method::POST, "contacts/chat-suggestions/link", "chat_contact_links", 100),
    (Method::POST, "contacts/chat-suggestions/dismiss", "chat_link_dismissals", 100),
];

/// Shared state of [`guard`]: the settings and the rate counters.
pub struct DemoState {
    config: DemoConfig,
    frame_ancestors: Option<HeaderValue>,
    limiter: Limiter,
    /// The demo login's data directory name (its database).
    user_hash: String,
    /// The demo homeserver's name (`MATRIX_SERVER_NAME`): chat pictures come
    /// from it only.
    chat_server: Option<String>,
}

impl DemoState {
    /// `None` outside DEMO_MODE.
    pub fn new(config: &AppConfig) -> Option<Arc<Self>> {
        if !config.demo.mode {
            return None;
        }
        let list = frame_ancestors(&config.demo.frame_ancestors).unwrap_or_default();
        let frame_ancestors = (!list.is_empty())
            .then(|| HeaderValue::from_str(&format!("frame-ancestors 'self' {}", list.join(" "))).ok())
            .flatten();
        let user_hash = config.user_hash(config.demo.user.as_deref().unwrap_or_default());
        let chat_server = std::env::var("MATRIX_SERVER_NAME").ok().map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty());
        Some(Arc::new(Self { config: config.demo.clone(), frame_ancestors, limiter: Limiter::default(), user_hash, chat_server }))
    }

    /// The CSP directive for the pages: `'self'` and DEMO_FRAME_ANCESTORS.
    pub fn frame_ancestors_directive(&self) -> Option<&str> {
        self.frame_ancestors.as_ref().and_then(|v| v.to_str().ok())
    }
}

/// DEMO_FRAME_ANCESTORS as CSP sources: `https://host[:port]` (or
/// `http://localhost[:port]`, for trying it), separated by spaces or commas.
pub fn frame_ancestors(raw: &str) -> Result<Vec<String>, String> {
    raw.split([' ', ',']).filter(|s| !s.is_empty()).map(|origin| {
        let bad = || format!("DEMO_FRAME_ANCESTORS: `{origin}` is not an origin like https://docs.example.com");
        let (scheme, rest) = origin.split_once("://").ok_or_else(bad)?;
        let (host, port) = match rest.rsplit_once(':') {
            Some((h, p)) if !p.is_empty() && p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit()) => (h, Some(p)),
            _ => (rest, None),
        };
        let host_ok = !host.is_empty()
            && host.len() <= 253
            && host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
            && !host.starts_with(['.', '-']);
        let local = matches!(host, "localhost" | "127.0.0.1");
        if !host_ok || !(scheme == "https" || (scheme == "http" && local)) {
            return Err(bad());
        }
        Ok(match port {
            Some(p) => format!("{scheme}://{host}:{p}"),
            None => format!("{scheme}://{host}"),
        })
    }).collect()
}

fn refuse(status: StatusCode, code: &str, message: &str) -> Response {
    let body = serde_json::json!({ "error": { "code": code, "message": message, "status": status.as_u16() } });
    (status, [(header::CONTENT_TYPE, "application/json")], body.to_string()).into_response()
}

fn refused() -> Response {
    refuse(StatusCode::FORBIDDEN, DEMO_MODE, "Not available in the demo")
}

/// Whether `path` (segments) matches `pattern` (`*` is one segment).
fn matches(pattern: &str, path: &[&str]) -> bool {
    let p: Vec<&str> = pattern.split('/').collect();
    p.len() == path.len() && p.iter().zip(path).all(|(a, b)| *a == "*" || a == b)
}

/// What a change below `/api` counts against; `None`: refused.
fn write_class(method: &Method, path: &[&str]) -> Option<Class> {
    WRITES.iter().find(|(m, p, _)| m == method && matches(p, path)).map(|(_, _, c)| *c)
}

/// Reads let through below a refused prefix: the list of connected accounts
/// (the seed's examples, see [`DemoAccount`]; nothing under it that looks
/// up or signs in to another server).
const READS_ALLOWED: &[&str] = &["fetch-accounts"];

fn read_refused(path: &[&str]) -> bool {
    if READS_ALLOWED.iter().any(|p| matches(p, path)) {
        return false;
    }
    READS_REFUSED.iter().any(|prefix| {
        let p: Vec<&str> = prefix.split('/').collect();
        path.len() >= p.len() && p.iter().zip(path).all(|(a, b)| a == b)
    })
}

/// Whether a JSON body has a text value over its cap ([`MAX_FIELD`], or
/// [`MAX_BODY_FIELD`] for [`BODY_FIELDS`]). Returns the offending key.
fn oversized_field(value: &serde_json::Value) -> Option<String> {
    fn walk(v: &serde_json::Value, key: &str) -> Option<String> {
        match v {
            serde_json::Value::String(s) => {
                let cap = if BODY_FIELDS.contains(&key) { MAX_BODY_FIELD } else { MAX_FIELD };
                (s.len() > cap).then(|| key.to_string())
            }
            serde_json::Value::Array(a) => a.iter().find_map(|x| walk(x, key)),
            serde_json::Value::Object(o) => o.iter().find_map(|(k, x)| walk(x, k)),
            _ => None,
        }
    }
    walk(value, "")
}

/// Longest reaction key in the demo, in bytes: an emoji sequence or a short
/// text, never a custom emoji (an `mxc://` picture).
const MAX_REACTION_KEY: usize = 64;

/// Checks on a chat change's body. `Some(response)`: refused. Reactions are
/// emoji or short text only: a custom emoji is a picture (`mxc://`), which
/// may live on another homeserver and would be an upload by other means.
fn chat_change_refused(method: &Method, path: &[&str], body: Option<&serde_json::Value>) -> Option<Response> {
    if *method == Method::POST && matches("chat/rooms/*/events/*/reactions", path) {
        let key = body.and_then(|b| b.get("key")).and_then(|k| k.as_str()).unwrap_or_default();
        if key.trim_start().to_ascii_lowercase().starts_with("mxc:") {
            return Some(refused());
        }
        if key.len() > MAX_REACTION_KEY {
            return Some(refuse(StatusCode::PAYLOAD_TOO_LARGE, DEMO_LIMIT, "Too long for the demo"));
        }
    }
    None
}

/// Whether a read of a chat picture is refused: `GET chat/avatar?mxc=` only
/// for pictures on the demo's own homeserver (`server`), so nothing makes
/// the homeserver (or Rave) fetch from another one. Without a homeserver
/// name every picture is refused.
fn chat_avatar_refused(path: &[&str], query: Option<&str>, server: Option<&str>) -> bool {
    if path != ["chat", "avatar"] {
        return false;
    }
    let Some(server) = server else { return true };
    let mxc = query
        .into_iter()
        .flat_map(|q| url::form_urlencoded::parse(q.as_bytes()))
        .filter(|(k, _)| k == "mxc")
        .map(|(_, v)| v.into_owned())
        .collect::<Vec<_>>();
    let [mxc] = &mxc[..] else { return true };
    let host = mxc.strip_prefix("mxc://").and_then(|rest| rest.split_once('/')).map(|(host, _)| host.to_ascii_lowercase());
    host.as_deref() != Some(server)
}

/// Chat settings that DEMO_MODE cannot run with: an external Matrix account
/// (`MATRIX_EXTERNAL`) signs in to other homeservers, and
/// `MATRIX_ALLOWED_PRIVATE_HOSTS` opens addresses for it. `env` looks up a
/// variable. `Some(message)`: the server must not start.
pub fn chat_env_problem(env: impl Fn(&str) -> Option<String>) -> Option<String> {
    let set = |k: &str| env(k).map(|v| v.trim().to_ascii_lowercase()).filter(|v| !v.is_empty());
    if set("MATRIX_EXTERNAL").is_some_and(|v| matches!(v.as_str(), "on" | "true" | "yes" | "1")) {
        return Some("DEMO_MODE cannot run with MATRIX_EXTERNAL on (external Matrix accounts reach other servers)".into());
    }
    if set("MATRIX_ALLOWED_PRIVATE_HOSTS").is_some() {
        return Some("DEMO_MODE cannot run with MATRIX_ALLOWED_PRIVATE_HOSTS".into());
    }
    if let Some(mode) = set("MATRIX_MODE")
        && mode != "internal"
    {
        return Some(format!("DEMO_MODE runs chat only with MATRIX_MODE=internal, not `{mode}`"));
    }
    None
}

/// The row cap for a change that adds a row: (table, cap).
fn row_cap(method: &Method, path: &[&str]) -> Option<(&'static str, i64)> {
    ROW_CAPS.iter().find(|(m, p, _, _)| m == method && matches(p, path)).map(|(_, _, t, c)| (*t, *c))
}

/// Whether a change to the identity `id` would change its display name or
/// address (visitors may change its signature and Reply-To only: the name
/// and address are on every message the demo delivers).
fn identity_change_refused(conn: &rusqlite::Connection, id: &str, body: &serde_json::Value) -> bool {
    let Ok(id) = id.parse::<i64>() else { return false };
    let Ok(Some(current)) = crate::db::identities::get_identity(conn, id) else { return false };
    let differs = |key: &str, now: &str| body.get(key).and_then(|v| v.as_str()).is_some_and(|v| v.trim() != now.trim());
    differs("display_name", &current.display_name) || differs("email", &current.email)
}

/// Checks that need the demo account's database: the row caps and identity
/// changes. `Some(response)`: refused.
async fn database_checks(
    state: &DemoState,
    parts: &axum::http::request::Parts,
    path: &[&str],
    body: Option<&serde_json::Value>,
) -> Option<Response> {
    let cap = row_cap(&parts.method, path);
    let identity = (parts.method == Method::PUT && path.len() == 2 && path[0] == "identities").then(|| path[1].to_string());
    if cap.is_none() && identity.is_none() {
        return None;
    }
    let pool = parts.extensions.get::<Arc<crate::db::pool::DbPoolManager>>()?.clone();
    let body = body.cloned().unwrap_or(serde_json::Value::Null);
    let verdict = crate::db::pool::with_user_db(&pool, &state.user_hash, move |conn| {
        if let Some((table, cap)) = cap {
            // `table` is one of ROW_CAPS' constants.
            let n: i64 = conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0)).unwrap_or(0);
            if n >= cap {
                return Ok(Some(refuse(StatusCode::FORBIDDEN, DEMO_LIMIT, &format!("The demo keeps at most {cap} of these; delete some first"))));
            }
        }
        if let Some(id) = identity
            && identity_change_refused(conn, &id, &body)
        {
            return Ok(Some(refuse(StatusCode::FORBIDDEN, DEMO_MODE, "The demo identity's name and address cannot be changed")));
        }
        Ok(None)
    })
    .await;
    verdict.unwrap_or(None)
}

/// The demo's privacy text, served at `/privacy.html` in DEMO_MODE.
pub const PRIVACY_PAGE: &str = include_str!("demo_privacy.html");

fn privacy_page(state: &DemoState) -> Response {
    let frame = state.frame_ancestors_directive().unwrap_or("frame-ancestors 'self'");
    let csp = format!("default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'; {frame}");
    let mut resp = (StatusCode::OK, [(header::CONTENT_TYPE, "text/html; charset=utf-8")], PRIVACY_PAGE).into_response();
    if let Ok(v) = HeaderValue::from_str(&csp) {
        resp.headers_mut().insert(header::CONTENT_SECURITY_POLICY, v);
    }
    resp
}

/// Middleware for the whole app in DEMO_MODE (see the module comment).
pub async fn guard(state: Arc<DemoState>, req: Request, next: Next) -> Response {
    let raw_path = req.uri().path().to_string();
    let segments: Vec<&str> = raw_path.split('/').filter(|s| !s.is_empty()).collect();
    let api = segments.first() == Some(&"api");
    let read = matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS);

    // The Android share sheet posts files; there is nothing else outside /api to refuse.
    if segments.first() == Some(&"share-target") {
        return refused();
    }
    if read && segments == ["privacy.html"] {
        return privacy_page(&state);
    }

    let mut req = req;
    if api {
        let path = &segments[1..];
        if read {
            if read_refused(path) || chat_avatar_refused(path, req.uri().query(), state.chat_server.as_deref()) {
                return refused();
            }
        } else {
            // `demo.sh seed` uploads the example files (DEMO_SEEDING).
            let seed_upload = state.config.seeding && *req.method() == Method::POST && path == ["files"];
            let Some(class) = write_class(req.method(), path).or(seed_upload.then_some(Class::Write)) else {
                return refused();
            };
            let (mut parts, body) = req.into_parts();
            let crate::routes::ClientIp(ip) = crate::routes::ClientIp::from_request_parts(&mut parts, &()).await.unwrap_or_else(|e| match e {});

            // The body, read up to the cap (also without a Content-Length).
            let cap = if seed_upload {
                SEED_UPLOAD_MAX
            } else if matches!(class, Class::Send | Class::Draft) {
                state.config.max_message_kb.min(state.config.max_body_kb) as usize * 1024
            } else {
                state.config.max_body_kb as usize * 1024
            };
            let bytes = match axum::body::to_bytes(body, cap).await {
                Ok(b) => b,
                Err(_) => return refuse(StatusCode::PAYLOAD_TOO_LARGE, DEMO_LIMIT, "Too large for the demo"),
            };

            // Text fields of ordinary changes are short (bodies a little longer).
            let json: Option<serde_json::Value> = serde_json::from_slice(&bytes).ok();
            if matches!(class, Class::Write | Class::Chat)
                && let Some(key) = json.as_ref().and_then(oversized_field)
            {
                tracing::debug!(%key, "Demo: field too long");
                return refuse(StatusCode::PAYLOAD_TOO_LARGE, DEMO_LIMIT, "Too long for the demo");
            }

            if let Some(resp) = chat_change_refused(&parts.method, path, json.as_ref()) {
                return resp;
            }

            let draft = (class == Class::Draft && path.len() == 2).then(|| path[1].to_string());
            if let Err(retry) = state.limiter.check(&state.config, ip, class, draft, Instant::now()) {
                let mut resp = refuse(StatusCode::TOO_MANY_REQUESTS, DEMO_LIMIT, "Demo limit reached; try again later");
                if let Ok(v) = HeaderValue::from_str(&retry.as_secs().max(1).to_string()) {
                    resp.headers_mut().insert(header::RETRY_AFTER, v);
                }
                return resp;
            }
            if let Some(resp) = database_checks(&state, &parts, path, json.as_ref()).await {
                return resp;
            }
            req = Request::from_parts(parts, Body::from(bytes));
        }
    } else if !read {
        return refused();
    }

    let mut resp = next.run(req).await;
    let headers = resp.headers_mut();

    // Framing: only by DEMO_FRAME_ANCESTORS (the page CSP has them, see
    // csp.rs); a page without a CSP still gets the directive.
    if !api {
        headers.remove(header::X_FRAME_OPTIONS);
        if !headers.contains_key(header::CONTENT_SECURITY_POLICY) {
            let v = state.frame_ancestors.clone().unwrap_or(HeaderValue::from_static("frame-ancestors 'self'"));
            headers.insert(header::CONTENT_SECURITY_POLICY, v);
        }
    }

    // Cookies for a frame on another site (DEMO_COOKIE_SAMESITE).
    let samesite = state.config.cookie_samesite.trim().to_ascii_lowercase();
    if samesite != "strict" {
        let cookies: Vec<HeaderValue> = headers.get_all(header::SET_COOKIE).iter().cloned().collect();
        if !cookies.is_empty() {
            headers.remove(header::SET_COOKIE);
            for c in cookies {
                let rewritten = c.to_str().map(|s| rewrite_cookie(s, &samesite)).ok().and_then(|s| HeaderValue::from_str(&s).ok());
                headers.append(header::SET_COOKIE, rewritten.unwrap_or(c));
            }
        }
    }
    resp
}

/// A Set-Cookie value with `SameSite=Lax`, or `SameSite=None; Secure;
/// Partitioned` (CHIPS: kept per top-level site, so browsers that block
/// third-party cookies still keep it for the framing page).
fn rewrite_cookie(cookie: &str, samesite: &str) -> String {
    let attrs: Vec<&str> = cookie
        .split(';')
        .map(str::trim)
        .filter(|a| {
            let l = a.to_ascii_lowercase();
            !l.starts_with("samesite") && l != "secure" && l != "partitioned"
        })
        .collect();
    let mut out = attrs.join("; ");
    match samesite {
        "none" => out.push_str("; Secure; SameSite=None; Partitioned"),
        _ => {
            if cookie.to_ascii_lowercase().split(';').any(|a| a.trim() == "secure") {
                out.push_str("; Secure");
            }
            out.push_str("; SameSite=Lax");
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Rate limits
// ---------------------------------------------------------------------------

/// Most client keys counted at once. Past it, new clients share one
/// overflow count until a prune (at most every [`PRUNE_EVERY`]) makes room,
/// so a flood of addresses neither grows the table nor locks everyone out.
const MAX_KEYS: usize = 50_000;
const PRUNE_EVERY: Duration = Duration::from_secs(60);

/// Who a count is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Who {
    /// An IPv4 address or an IPv6 /56.
    Client(IpAddr),
    /// New clients while the table is full.
    Overflow,
    /// Every client together.
    All,
}

/// Times of the counted changes (and the draft ids) per client and class.
type Window = VecDeque<(Instant, Option<String>)>;

#[derive(Default)]
struct Windows {
    map: HashMap<(Who, Class), Window>,
    last_prune: Option<Instant>,
}

/// Sliding-window counters per client and over all clients.
#[derive(Default)]
struct Limiter {
    inner: Mutex<Windows>,
}

/// The key of a client: an IPv4 address, or the /56 of an IPv6 address (a
/// home or small site gets a /56 or a /48; per /64 one connection could
/// count as 256 clients).
fn client_key(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V4(_) => ip,
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return IpAddr::V4(v4);
            }
            let s = v6.segments();
            IpAddr::V6(std::net::Ipv6Addr::new(s[0], s[1], s[2], s[3] & 0xff00, 0, 0, 0, 0))
        }
    }
}

/// Drop what fell out of the window; `Err(time to wait)` when `limit` is
/// reached. A draft already counted in the window is free (`Ok(false)`).
fn room(q: &mut Window, window: Duration, limit: usize, draft: Option<&String>, now: Instant) -> Result<bool, Duration> {
    while q.front().is_some_and(|(t, _)| now.duration_since(*t) >= window) {
        q.pop_front();
    }
    if let Some(id) = draft
        && q.iter().any(|(_, d)| d.as_ref() == Some(id))
    {
        return Ok(false);
    }
    if q.len() >= limit {
        let oldest = q.front().map(|(t, _)| *t).unwrap_or(now);
        return Err(window.saturating_sub(now.duration_since(oldest)).max(Duration::from_secs(1)));
    }
    Ok(true)
}

impl Limiter {
    /// Count one change for the client and for everyone, or `Err(time to
    /// wait)` when either is at its limit. A draft counts only the first time
    /// its id is seen in the window (autosave saves it again and again).
    fn check(&self, cfg: &DemoConfig, ip: IpAddr, class: Class, draft: Option<String>, now: Instant) -> Result<(), Duration> {
        let (limit, window) = match class {
            Class::Write => (cfg.writes_per_minute, Duration::from_secs(60)),
            Class::Send => (cfg.sends_per_hour, Duration::from_secs(3600)),
            Class::Draft => (cfg.drafts_per_hour, Duration::from_secs(3600)),
            Class::Search => (cfg.searches_per_minute, Duration::from_secs(60)),
            Class::Chat => (cfg.chat_sends_per_hour, Duration::from_secs(3600)),
        };
        let limit = limit as usize;
        let global = limit.saturating_mul(cfg.global_factor.max(1) as usize);
        let mut w = self.inner.lock().unwrap_or_else(|e| e.into_inner());

        let mut who = Who::Client(client_key(ip));
        if !w.map.contains_key(&(who, class)) && w.map.len() >= MAX_KEYS {
            if w.last_prune.is_none_or(|t| now.duration_since(t) >= PRUNE_EVERY) {
                w.last_prune = Some(now);
                w.map.retain(|(k, _), q| {
                    !matches!(k, Who::Client(_)) || q.back().is_some_and(|(t, _)| now.duration_since(*t) < Duration::from_secs(3600))
                });
            }
            if w.map.len() >= MAX_KEYS {
                who = Who::Overflow;
            }
        }
        let own_limit = if who == Who::Overflow { global } else { limit };

        let mine = w.map.entry((who, class)).or_default();
        if !room(mine, window, own_limit, draft.as_ref(), now)? {
            return Ok(());
        }
        let all = w.map.entry((Who::All, class)).or_default();
        room(all, window, global, None, now)?;
        all.push_back((now, None));
        w.map.entry((who, class)).or_default().push_back((now, draft));
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Sign-in
// ---------------------------------------------------------------------------

/// Body of `POST /api/auth/demo`.
#[derive(serde::Deserialize, Default)]
pub struct DemoLoginRequest {
    pub browser_id: Option<String>,
}

/// `POST /api/auth/demo`: sign in to the shared demo account (DEMO_USER)
/// without typing. 404 outside DEMO_MODE.
pub async fn demo_login(
    services: crate::routes::AppServices,
    client: crate::routes::sessions::Client,
    secure: crate::routes::SecureCookies,
    body: Option<axum::Json<DemoLoginRequest>>,
) -> Response {
    let demo = &services.config.demo;
    let (true, Some(user), Some(password)) = (demo.mode, demo.user.clone(), demo.password.clone()) else {
        return refuse(StatusCode::NOT_FOUND, "NOT_FOUND", "Not found");
    };
    // Only a browser this server knows (one of ours, still here); any other
    // id gets a new browser, as without one.
    let browser_id = body
        .and_then(|b| b.0.browser_id)
        .filter(|id| crate::auth::session::SessionStore::valid_browser_id(id) && services.store.browser_exists(id));
    // Sign-ins need no password here: keep the number of sessions bounded.
    let trimmed = services.store.trim_to(demo.max_sessions.saturating_sub(1));
    if trimmed > 0 {
        tracing::info!(trimmed, "Demo: signed out the least recently used sessions");
    }
    let request = crate::routes::auth::LoginRequest {
        email: user,
        password,
        remember: false,
        imap_host: None,
        imap_port: None,
        imap_tls: None,
        smtp_host: None,
        smtp_port: None,
        smtp_tls: None,
        browser_id,
        totp_code: None,
        passkey_assertion: None,
    };
    crate::routes::auth::login(services, client, secure, axum::Json(request)).await
}

// ---------------------------------------------------------------------------
// Example connected accounts
// ---------------------------------------------------------------------------

/// An example connected account of the demo login (`DEMO_ACCOUNTS`): its
/// mail is in the seed mailbox, addressed to it, so the inbox shows it as
/// its own entry. It is stored switched off with no password and is never
/// fetched (other accounts are off in DEMO_MODE, see
/// [`AppConfig::apply_demo_mode`](crate::config::AppConfig::apply_demo_mode)).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DemoAccount {
    pub name: String,
    pub address: String,
    /// "password", "google" or "microsoft" (the icon it is shown with).
    pub auth: String,
    pub host: String,
}

impl DemoAccount {
    /// `name|address|auth|host` entries separated by `;` (blank: none).
    pub fn parse_list(raw: &str) -> Result<Vec<DemoAccount>, String> {
        raw.split(';')
            .map(str::trim)
            .filter(|e| !e.is_empty())
            .map(|entry| {
                let fields: Vec<&str> = entry.split('|').map(str::trim).collect();
                let [name, address, auth, host] = fields[..] else {
                    return Err(format!("DEMO_ACCOUNTS: `{entry}` is not name|address|auth|host"));
                };
                let plain = |s: &str| !s.is_empty() && s.len() <= 200 && !s.chars().any(|c| c.is_control());
                if !plain(name) || !plain(host) || address.parse::<lettre::Address>().is_err() {
                    return Err(format!("DEMO_ACCOUNTS: `{entry}` needs a name, an address and a host"));
                }
                if !matches!(auth, "password" | "google" | "microsoft") {
                    return Err(format!("DEMO_ACCOUNTS: auth must be password, google or microsoft, not `{auth}`"));
                }
                Ok(DemoAccount { name: name.into(), address: address.into(), auth: auth.into(), host: host.into() })
            })
            .collect()
    }
}

/// The demo login's first sign-in: add the example accounts, each with an
/// identity of its address named `display_name`. Nothing when the login has
/// connected accounts already. Returns how many were added.
pub fn add_example_accounts(
    conn: &rusqlite::Connection,
    accounts: &[DemoAccount],
    local_login: &str,
    display_name: &str,
    now: i64,
) -> Result<usize, String> {
    use crate::db::fetch_accounts::{insert_account, list_accounts, AccountFields};
    if accounts.is_empty() || !list_accounts(conn)?.is_empty() {
        return Ok(0);
    }
    let tx = crate::db::write_tx(conn).map_err(|e| format!("Failed to add the demo accounts: {e}"))?;
    for a in accounts {
        let fields = AccountFields {
            name: a.name.clone(),
            host: a.host.clone(),
            port: 993,
            security: "tls".into(),
            username: a.address.clone(),
            auth: a.auth.clone(),
            fetch_spam: false,
            // Never fetched: off here too, whatever the server's settings.
            enabled: false,
            apply_filters: false,
            cleanup_days: None,
            backfill_days: None,
            local_login: local_login.into(),
            deliver_folder: None,
            mirror_deletes: None,
        };
        let id = insert_account(&tx, &fields, &[], now)?;
        crate::db::identities::ensure_account_identity(&tx, id, &a.address, display_name)?;
    }
    // Inbox mail already cached is classified again (the sync worker's backfill).
    let names: Vec<&str> = accounts.iter().map(|a| a.name.as_str()).collect();
    crate::fetch::source::reclassify(&tx, &names)?;
    tx.commit().map_err(|e| format!("Failed to add the demo accounts: {e}"))?;
    Ok(accounts.len())
}

// ---------------------------------------------------------------------------
// Outgoing mail
// ---------------------------------------------------------------------------

/// Most local deliveries for one message.
const MAX_LOCAL_RECIPIENTS: usize = 5;

/// Subject prefix of what visitors send into the shared mailbox.
const VISITOR_SUBJECT: &str = "[Demo visitor] ";

/// The demo's "SMTP server": delivers over LMTP (LMTP_HOST) to recipients in
/// the demo login's domain and drops everything else. It opens no other
/// connection, whatever the message or the credentials say. What it delivers
/// is rewritten ([`DemoSink::visitor_copy`]): it lands in a mailbox every
/// visitor reads.
pub struct DemoSink {
    lmtp: Option<(String, u16)>,
    local_domain: String,
    /// `DEMO_NAME <DEMO_USER>`.
    from: String,
}

impl DemoSink {
    pub fn new(config: &AppConfig) -> Self {
        let local_domain = config
            .demo
            .user
            .as_deref()
            .and_then(|u| u.rsplit_once('@'))
            .map(|(_, d)| d.to_ascii_lowercase())
            .unwrap_or_default();
        let user = config.demo.user.clone().unwrap_or_default();
        let name = config.demo.name.as_deref().map(str::trim).filter(|n| !n.is_empty());
        let from = match (name, user.parse::<lettre::Address>()) {
            (Some(name), Ok(addr)) => lettre::message::Mailbox::new(Some(name.to_string()), addr).to_string(),
            _ => user,
        };
        Self { lmtp: config.lmtp_host.clone().map(|h| (h, config.lmtp_port)), local_domain, from }
    }

    /// The message as it is delivered into the shared mailbox: from the demo
    /// identity whatever the visitor chose, the subject marked, plain text
    /// only (no HTML, so no remote or `data:` images, no styling), without
    /// attachments.
    fn visitor_copy(&self, message: &SendableMessage) -> SendableMessage {
        let text = if message.text_body.trim().is_empty() {
            message.html_body.as_deref().map(crate::snippet::html_to_text).unwrap_or_default()
        } else {
            message.text_body.clone()
        };
        let subject = message.subject.strip_prefix(VISITOR_SUBJECT).unwrap_or(&message.subject);
        SendableMessage {
            from: self.from.clone(),
            subject: format!("{VISITOR_SUBJECT}{subject}"),
            text_body: text,
            html_body: None,
            attachments: vec![],
            reply_to: None,
            pgp: None,
            ..message.clone()
        }
    }

    /// The bare addresses of the recipients that stay here.
    fn local_recipients(&self, message: &SendableMessage) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for raw in message.to.iter().chain(&message.cc).chain(&message.bcc) {
            let Ok(mb) = raw.parse::<lettre::message::Mailbox>() else { continue };
            let addr = mb.email.to_string().to_ascii_lowercase();
            if !self.local_domain.is_empty() && mb.email.domain().eq_ignore_ascii_case(&self.local_domain) && !out.contains(&addr) {
                out.push(addr);
            }
        }
        out.truncate(MAX_LOCAL_RECIPIENTS);
        out
    }
}

#[async_trait::async_trait]
impl SmtpClient for DemoSink {
    async fn send_message(&self, _creds: &SmtpCredentials, message: &SendableMessage) -> Result<String, SmtpError> {
        let from: lettre::message::Mailbox = message.from.parse().map_err(|_| SmtpError::InvalidAddress(message.from.clone()))?;
        for addr in message.to.iter().chain(&message.cc).chain(&message.bcc) {
            addr.parse::<lettre::message::Mailbox>().map_err(|_| SmtpError::InvalidAddress(addr.clone()))?;
        }
        let message_id = format!("<{}.demo@{}>", uuid::Uuid::new_v4(), from.email.domain());
        let local = self.local_recipients(message);
        if let Some((host, port)) = &self.lmtp
            && !local.is_empty()
        {
            let copy = self.visitor_copy(message);
            let bytes = crate::routes::send::build_rfc822_bytes(&copy, &message_id).map_err(SmtpError::SendFailed)?;
            let sender = copy.from.parse::<lettre::message::Mailbox>().map(|m| m.email.to_string()).unwrap_or_else(|_| from.email.to_string());
            for rcpt in &local {
                match crate::fetch::lmtp::deliver(host, *port, &sender, rcpt, &bytes).await {
                    Ok(outcome) => tracing::info!(?outcome, "Demo: delivered locally"),
                    Err(e) => tracing::warn!(error = %e, "Demo: local delivery failed"),
                }
            }
        }
        let dropped = message.to.len() + message.cc.len() + message.bcc.len() - local.len();
        tracing::info!(local = local.len(), dropped, "Demo: message sent into the sink");
        Ok(message_id)
    }

    async fn test_login(&self, _creds: &SmtpCredentials) -> Result<(), SmtpError> {
        Err(SmtpError::SendFailed("Not available in the demo".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> DemoConfig {
        DemoConfig { mode: true, ..Default::default() }
    }

    fn seg(p: &str) -> Vec<&str> {
        p.split('/').filter(|s| !s.is_empty()).collect()
    }

    #[test]
    fn example_accounts_are_parsed_strictly() {
        let list = DemoAccount::parse_list(" Gmail|a.b@gmail.example|google|imap.gmail.example ;Lumen & Pine | a@lumenpine.example | password | imap.lumenpine.example;").unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[1], DemoAccount { name: "Lumen & Pine".into(), address: "a@lumenpine.example".into(), auth: "password".into(), host: "imap.lumenpine.example".into() });
        assert!(DemoAccount::parse_list("").unwrap().is_empty());
        for bad in ["Gmail|a@b.example|google", "Gmail|not-an-address|google|h.example", "Gmail|a@b.example|oauth|h.example", "|a@b.example|password|h.example"] {
            assert!(DemoAccount::parse_list(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn example_accounts_are_added_once_switched_off_with_their_identities() {
        let conn = crate::db::pool::open_test_db();
        let list = DemoAccount::parse_list("Work|alex@work.example|password|imap.work.example").unwrap();
        // Inbox mail already cached as direct mail becomes unknown, to be classified again.
        crate::db::folders::upsert_folder(&conn, crate::db::folders::UpsertFolderParams { name: "INBOX", delimiter: Some("/"), parent: None, flags_csv: "", is_subscribed: true, total_count: 0, unread_count: 0, uid_validity: 1, highest_modseq: 0 }).unwrap();
        conn.execute("INSERT INTO messages (folder, uid, subject, date, fetched_from) VALUES ('INBOX', 1, 's', '', '')", []).unwrap();
        assert_eq!(add_example_accounts(&conn, &list, "alex@example.com", "Alex Morgan", 5).unwrap(), 1);
        assert_eq!(add_example_accounts(&conn, &list, "alex@example.com", "Alex Morgan", 6).unwrap(), 0, "only when there are none");
        let accounts = crate::db::fetch_accounts::list_accounts(&conn).unwrap();
        assert_eq!(accounts.len(), 1);
        assert!(!accounts[0].enabled && accounts[0].password_enc.is_empty() && accounts[0].delivers_into("INBOX"));
        assert!(!crate::db::fetch_accounts::has_enabled(&conn), "the fetcher would leave it alone even if it ran");
        let identity: (String, Option<i64>) = conn
            .query_row("SELECT display_name, account_id FROM identities WHERE email = 'alex@work.example'", [], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap();
        assert_eq!(identity, ("Alex Morgan".to_string(), Some(accounts[0].id)));
        let source: Option<String> = conn.query_row("SELECT fetched_from FROM messages WHERE uid = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(source, None);
    }

    #[test]
    fn only_listed_changes_are_allowed() {
        assert_eq!(write_class(&Method::POST, &seg("messages/send")), Some(Class::Send));
        assert_eq!(write_class(&Method::POST, &seg("drafts/abc")), Some(Class::Draft));
        assert_eq!(write_class(&Method::POST, &seg("drafts/abc/attachments")), None);
        assert_eq!(write_class(&Method::POST, &seg("contacts/import")), None);
        assert_eq!(write_class(&Method::POST, &seg("contacts/merge")), Some(Class::Write));
        assert_eq!(write_class(&Method::POST, &seg("contacts/merges/12/undo")), Some(Class::Write));
        assert_eq!(write_class(&Method::POST, &seg("contacts/chat-suggestions/link")), Some(Class::Write));
        assert_eq!(write_class(&Method::POST, &seg("contacts/chat-links/3/undo")), Some(Class::Write));
        assert_eq!(write_class(&Method::PUT, &seg("identities/3/smtp")), None);
        assert_eq!(write_class(&Method::POST, &seg("identities/smtp/test")), None);
        assert_eq!(write_class(&Method::POST, &seg("auth/sessions/sign-out-others")), None);
        assert_eq!(write_class(&Method::POST, &seg("something/new")), None);
        assert!(read_refused(&seg("auth/sessions")));
        assert!(read_refused(&seg("mfa/second-factor/keys")));
        assert_eq!(write_class(&Method::POST, &seg("mfa/second-factor/register/begin")), None);
        assert!(!read_refused(&seg("auth/session")));
        assert!(read_refused(&seg("fetch-accounts/autoconfig")));
        assert!(read_refused(&seg("fetch-accounts/3/import")));
        assert!(!read_refused(&seg("fetch-accounts")), "the example accounts are listed");
        assert_eq!(write_class(&Method::PUT, &seg("fetch-accounts/3/colour")), Some(Class::Write), "their colour can be picked");
        assert_eq!(write_class(&Method::PUT, &seg("fetch-accounts/3")), None);
        // Calendar subscriptions would fetch from other servers: refused, reads too.
        assert_eq!(write_class(&Method::POST, &seg("calendar/subscriptions")), None);
        assert_eq!(write_class(&Method::PUT, &seg("calendar/subscriptions/1")), None);
        assert_eq!(write_class(&Method::POST, &seg("calendar/subscriptions/1/refresh")), None);
        assert!(read_refused(&seg("calendar/subscriptions")));
        assert_eq!(write_class(&Method::POST, &seg("calendar/caldav")), None);
        assert_eq!(write_class(&Method::PUT, &seg("calendar/caldav/1/calendars/2")), None);
        assert!(read_refused(&seg("calendar/caldav")));
        assert!(!read_refused(&seg("folders")));
        // A message's source is mail the visitor can already read.
        assert!(!read_refused(&seg("messages/abc/42/raw")));
        // Export as mbox (many messages at once): refused, preparing and downloading.
        assert_eq!(write_class(&Method::POST, &seg("export/mbox")), None);
        assert!(read_refused(&seg("export/mbox/abc")));
        // Files: the seeded files can be browsed, opened and arranged; no new bytes.
        assert!(!read_refused(&seg("files")) && !read_refused(&seg("files/3/content")) && !read_refused(&seg("files/sources/mail-attachments")));
        assert_eq!(write_class(&Method::POST, &seg("files/folders")), Some(Class::Write));
        assert_eq!(write_class(&Method::PATCH, &seg("files/3")), Some(Class::Write));
        assert_eq!(write_class(&Method::DELETE, &seg("files/3")), Some(Class::Write));
        assert_eq!(write_class(&Method::POST, &seg("files/3/restore")), Some(Class::Write));
        assert_eq!(write_class(&Method::PUT, &seg("files/3/tags/t1")), Some(Class::Write));
        assert_eq!(write_class(&Method::PUT, &seg("files/3/versions/4/pin")), Some(Class::Write));
        assert_eq!(write_class(&Method::POST, &seg("files")), None, "uploads");
        assert_eq!(write_class(&Method::POST, &seg("files/new")), None, "new documents");
        assert_eq!(write_class(&Method::PUT, &seg("files/3/content")), None, "new versions");
        assert_eq!(write_class(&Method::POST, &seg("files/trash/empty")), None);
        assert_eq!(write_class(&Method::POST, &seg("messages/abc/1/attachments/0/save-to-files")), None);
        assert_eq!(write_class(&Method::POST, &seg("messages/abc/1/images/save-to-files")), None, "pictures in a mail's text");
        // The editors are read-only in the demo: nothing they hand back is kept.
        assert_eq!(write_class(&Method::POST, &seg("files/3/image-edit")), None, "picture edits");
        assert_eq!(write_class(&Method::POST, &seg("files/sources/chat-files/save")), None, "chat files saved to Files");
        // Imports bring outside data in.
        for p in ["files/import/drive", "files/import/takeout", "files/import/4/resume", "files/import/4/stop"] {
            assert_eq!(write_class(&Method::POST, &seg(p)), None, "{p}");
        }
        assert_eq!(write_class(&Method::DELETE, &seg("files/import/4")), None);
        assert_eq!(row_cap(&Method::POST, &seg("files/folders")), Some(("files", 300)));
                // Tasks of Rave's own work in the demo; CalDAV and Google task lists do not.
        assert_eq!(write_class(&Method::POST, &seg("tasks")), Some(Class::Write));
        assert_eq!(write_class(&Method::PATCH, &seg("tasks/abc")), Some(Class::Write));
        assert_eq!(write_class(&Method::DELETE, &seg("tasks/abc")), Some(Class::Write));
        assert_eq!(write_class(&Method::POST, &seg("tasks/lists")), Some(Class::Write));
        // Boards of those lists too (local state, cleared by the hourly reset).
        assert_eq!(write_class(&Method::PUT, &seg("tasks/lists/1/board")), Some(Class::Write));
        assert_eq!(write_class(&Method::PUT, &seg("tasks/abc/place")), Some(Class::Write));
        assert!(!read_refused(&seg("tasks/lists/1/board")));
        // Labels, milestones, the release and comments of those lists.
        assert_eq!(write_class(&Method::PUT, &seg("tasks/lists/1/labels")), Some(Class::Write));
        assert_eq!(write_class(&Method::PUT, &seg("tasks/lists/1/milestones")), Some(Class::Write));
        assert_eq!(write_class(&Method::POST, &seg("tasks/lists/1/release")), Some(Class::Write));
        assert_eq!(write_class(&Method::POST, &seg("tasks/abc/comments")), Some(Class::Write));
        assert_eq!(write_class(&Method::DELETE, &seg("tasks/abc/comments/c1")), Some(Class::Write));
        assert_eq!(row_cap(&Method::POST, &seg("tasks/abc/comments")), Some(("task_comments", 300)));
        assert!(!read_refused(&seg("tasks/abc/comments")) && !read_refused(&seg("tasks/abc/history")));
        // A card's chat thread and a shared board's notifications: shared boards only.
        assert_eq!(write_class(&Method::POST, &seg("tasks/abc/comments/thread")), None);
        assert_eq!(write_class(&Method::PUT, &seg("tasks/lists/1/notify")), None);
        assert!(!read_refused(&seg("tasks")) && !read_refused(&seg("tasks/lists")) && !read_refused(&seg("tasks/abc/mail")));
        assert_eq!(write_class(&Method::PUT, &seg("calendar/caldav/1/tasks")), None);
        assert_eq!(write_class(&Method::PUT, &seg("calendar/caldav/1/task-lists/2")), None);
        assert_eq!(write_class(&Method::PUT, &seg("tasks/google/1")), None);
        assert_eq!(write_class(&Method::PUT, &seg("tasks/google/1/lists/2")), None);
        // Shared boards would reach the chat server: all refused.
        assert_eq!(write_class(&Method::POST, &seg("tasks/boards")), None);
        assert_eq!(write_class(&Method::POST, &seg("tasks/boards/invites/r/join")), None);
        assert_eq!(write_class(&Method::POST, &seg("tasks/boards/invites/r/decline")), None);
        assert_eq!(write_class(&Method::POST, &seg("tasks/lists/1/members")), None);
        assert_eq!(write_class(&Method::PUT, &seg("tasks/lists/1/members/u")), None);
        assert_eq!(write_class(&Method::DELETE, &seg("tasks/lists/1/members/u")), None);
        assert_eq!(write_class(&Method::PUT, &seg("tasks/lists/1/sharing")), None);
        assert_eq!(write_class(&Method::POST, &seg("tasks/lists/1/leave")), None);
        assert_eq!(write_class(&Method::POST, &seg("tasks/lists/1/share")), None);
        // Google Contacts would reach Google: the switch is refused, its summary too.
        assert_eq!(write_class(&Method::PUT, &seg("contacts/google/1")), None);
        assert_eq!(write_class(&Method::DELETE, &seg("contacts/google/1/summary")), None);
    }

    #[test]
    fn chat_in_the_seeded_rooms_only() {
        // Reading and writing in joined rooms.
        assert_eq!(write_class(&Method::POST, &seg("chat/rooms/!r:chat.internal/messages")), Some(Class::Chat));
        assert_eq!(write_class(&Method::PUT, &seg("chat/rooms/!r:chat.internal/events/$e")), Some(Class::Chat), "an edit");
        assert_eq!(write_class(&Method::POST, &seg("chat/rooms/!r/events/$e/forward")), Some(Class::Chat));
        assert_eq!(write_class(&Method::DELETE, &seg("chat/rooms/!r/events/$e")), Some(Class::Write));
        for (m, p) in [
            (Method::POST, "chat/rooms/!r/events/$e/reactions"),
            (Method::DELETE, "chat/rooms/!r/events/$e/reactions"),
            (Method::POST, "chat/rooms/!r/events/$e/follow"),
            (Method::POST, "chat/rooms/!r/read"),
            (Method::PUT, "chat/rooms/!r/typing"),
            (Method::POST, "chat/rooms/!r/unread"),
            (Method::PUT, "chat/rooms/!r/notify"),
            (Method::POST, "chat/read-all"),
            (Method::POST, "chat/viewing"),
            (Method::PUT, "chat/saved"),
            (Method::DELETE, "chat/saved"),
            (Method::POST, "chat/connect/internal"),
        ] {
            assert_eq!(write_class(&m, &seg(p)), Some(Class::Write), "{m} {p}");
        }
        for p in ["chat/state", "chat/rooms", "chat/rooms/!r/timeline", "chat/rooms/!r/members", "chat/rooms/!r/media/$e", "chat/search", "chat/saved", "chat/crypto/state"] {
            assert!(!read_refused(&seg(p)), "{p}");
        }
        // Uploads, new rooms and DMs, joining and leaving, turning chat off.
        for (m, p) in [
            (Method::POST, "chat/rooms/!r/attachments"),
            (Method::POST, "chat/direct"),
            (Method::POST, "chat/new"),
            (Method::POST, "chat/people"),
            (Method::POST, "chat/address"),
            (Method::POST, "chat/address/join"),
            (Method::POST, "chat/bridges/whatsapp/people"),
            (Method::POST, "chat/bridges/whatsapp/chats"),
            (Method::POST, "chat/rooms/!r/join"),
            (Method::POST, "chat/rooms/!r/leave"),
            (Method::DELETE, "chat/connect"),
            (Method::POST, "chat/crypto/recover"),
            (Method::POST, "chat/crypto/verify"),
            // An external Matrix account.
            (Method::POST, "chat/connect/password"),
            (Method::POST, "chat/connect/discover"),
            (Method::POST, "chat/connect/oauth/start"),
            (Method::POST, "chat/connect/device-code"),
            (Method::DELETE, "chat/connect/device-code"),
            (Method::DELETE, "chat/connect/external"),
            // Bridges.
            (Method::POST, "chat/bridges/whatsapp/login"),
            (Method::POST, "chat/bridges/whatsapp/login/l1/input"),
            (Method::DELETE, "chat/bridges/whatsapp/login/l1"),
            (Method::DELETE, "chat/bridges/whatsapp/logins/u1"),
            // Agents (MCP is off in the demo; its chat.send with it).
            (Method::POST, "mcp"),
        ] {
            assert_eq!(write_class(&m, &seg(p)), None, "{m} {p}");
        }
        for p in ["chat/bridges", "chat/bridges/whatsapp/login", "chat/bridges/whatsapp/capabilities", "chat/connect/device-code", "chat/connect/oauth/callback"] {
            assert!(read_refused(&seg(p)), "{p}");
        }
    }

    #[test]
    fn chat_pictures_only_from_the_demo_homeserver() {
        let server = Some("chat.internal");
        let path = seg("chat/avatar");
        assert!(!chat_avatar_refused(&path, Some("account=main&mxc=mxc%3A%2F%2Fchat.internal%2Fabc&size=48"), server));
        assert!(!chat_avatar_refused(&path, Some("mxc=mxc://Chat.Internal/abc"), server));
        assert!(chat_avatar_refused(&path, Some("mxc=mxc%3A%2F%2Fmatrix.example.org%2Fabc"), server));
        assert!(chat_avatar_refused(&path, Some("mxc=mxc://chat.internal.example.org/abc"), server));
        assert!(chat_avatar_refused(&path, Some("mxc=mxc://chat.internal/a&mxc=mxc://matrix.example.org/b"), server), "one picture");
        assert!(chat_avatar_refused(&path, None, server));
        assert!(chat_avatar_refused(&path, Some("mxc=mxc://chat.internal/abc"), None), "no homeserver: none");
        assert!(!chat_avatar_refused(&seg("chat/rooms"), None, None), "other reads are not pictures");
    }

    #[test]
    fn chat_reactions_are_short_and_never_pictures() {
        let path = seg("chat/rooms/!r/events/$e/reactions");
        let react = |key: &str| chat_change_refused(&Method::POST, &path, Some(&serde_json::json!({ "key": key }))).map(|r| r.status());
        assert_eq!(react("👍"), None);
        assert_eq!(react("on it"), None);
        assert_eq!(react("mxc://chat.internal/emoji"), Some(StatusCode::FORBIDDEN));
        assert_eq!(react(" MXC://matrix.example.org/x"), Some(StatusCode::FORBIDDEN));
        assert_eq!(react(&"x".repeat(65)), Some(StatusCode::PAYLOAD_TOO_LARGE));
        assert_eq!(chat_change_refused(&Method::POST, &seg("chat/rooms/!r/messages"), Some(&serde_json::json!({ "body": "mxc://x/y" }))).map(|r| r.status()), None);
    }

    #[test]
    fn chat_settings_that_reach_outside_stop_the_start() {
        let env = |pairs: &'static [(&'static str, &'static str)]| move |k: &str| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string());
        assert_eq!(chat_env_problem(env(&[])), None);
        assert_eq!(chat_env_problem(env(&[("MATRIX_MODE", "internal"), ("MATRIX_EXTERNAL", "off")])), None);
        assert!(chat_env_problem(env(&[("MATRIX_MODE", "internal"), ("MATRIX_EXTERNAL", "on")])).is_some());
        assert!(chat_env_problem(env(&[("MATRIX_EXTERNAL", " True ")])).is_some());
        assert!(chat_env_problem(env(&[("MATRIX_ALLOWED_PRIVATE_HOSTS", "10.0.0.0/8")])).is_some());
        assert!(chat_env_problem(env(&[("MATRIX_MODE", "external")])).is_some());
    }

    #[test]
    fn chat_messages_have_their_own_count() {
        let mut c = cfg();
        c.chat_sends_per_hour = 2;
        let l = Limiter::default();
        let t = Instant::now();
        let a: IpAddr = "203.0.113.9".parse().unwrap();
        assert!(l.check(&c, a, Class::Chat, None, t).is_ok());
        assert!(l.check(&c, a, Class::Chat, None, t).is_ok());
        assert!(l.check(&c, a, Class::Chat, None, t).is_err());
        assert!(l.check(&c, a, Class::Send, None, t).is_ok(), "mail is counted apart");
        assert!(l.check(&c, a, Class::Chat, None, t + Duration::from_secs(3601)).is_ok());
    }

    #[test]
    fn heavy_tag_jobs_are_refused() {
        assert_eq!(write_class(&Method::PUT, &seg("tags/sidebar")), Some(Class::Write));
        // Merge, restore as folder, archive as tags and resuming a job run
        // over many messages: refused (DEMO_MODE).
        assert_eq!(write_class(&Method::POST, &seg("tags/t1/merge")), None);
        assert_eq!(write_class(&Method::POST, &seg("tags/t1/restore")), None);
        assert_eq!(write_class(&Method::POST, &seg("folders/f1/archive-as-tags")), None);
        // Emptying the trash or spam would leave the shared demo mailbox bare.
        assert_eq!(write_class(&Method::POST, &seg("folders/f1/empty")), None);
        assert_eq!(write_class(&Method::POST, &seg("folders/f1/mark-all-read")), Some(Class::Write));
        assert_eq!(write_class(&Method::POST, &seg("folders/mark-all-read")), Some(Class::Write));
        assert_eq!(write_class(&Method::POST, &seg("tag-jobs/j1/resume")), None);
        // "Select all N matching": counting is a search; the actions and their undo are refused.
        assert_eq!(write_class(&Method::POST, &seg("bulk-jobs/count")), Some(Class::Search));
        assert_eq!(write_class(&Method::POST, &seg("bulk-jobs")), None);
        assert_eq!(write_class(&Method::POST, &seg("tag-jobs/j1/undo")), None);
        // Stopping or dismissing a job is still fine.
        assert_eq!(write_class(&Method::POST, &seg("tag-jobs/j1/cancel")), Some(Class::Write));
        assert_eq!(write_class(&Method::DELETE, &seg("tag-jobs/j1")), Some(Class::Write));
    }

    #[test]
    fn frame_ancestors_are_plain_origins() {
        assert_eq!(frame_ancestors("https://docs.example.com, http://localhost:8099").unwrap(), vec!["https://docs.example.com", "http://localhost:8099"]);
        assert!(frame_ancestors("").unwrap().is_empty());
        for bad in ["*", "https://*.example.com", "http://docs.example.com", "https://a.example;script-src", "javascript:alert(1)", "https://"] {
            assert!(frame_ancestors(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn cookies_for_another_site() {
        let c = "rav_session_a=t; HttpOnly; SameSite=Strict; Path=/; Max-Age=60";
        assert_eq!(rewrite_cookie(c, "none"), "rav_session_a=t; HttpOnly; Path=/; Max-Age=60; Secure; SameSite=None; Partitioned");
        assert_eq!(rewrite_cookie("a=b; Secure; SameSite=Strict", "lax"), "a=b; Secure; SameSite=Lax");
    }

    #[tokio::test]
    async fn the_sink_keeps_mail_in_the_demo_domain() {
        let mut config: AppConfig = figment::Figment::new().extract().unwrap();
        config.demo = DemoConfig { mode: true, user: Some("alex@example.com".into()), ..Default::default() };
        let sink = DemoSink::new(&config);
        let creds = SmtpCredentials {
            host: "smtp.example.com".into(),
            connect_host: "smtp.example.com".into(),
            port: 587,
            tls: true,
            email: "alex@example.com".into(),
            password: "x".into(),
            tls_params: None,
            starttls: None,
            xoauth2: false,
        };
        let msg = SendableMessage {
            from: "alex@example.com".into(),
            to: vec!["Sam <sam@example.com>".into(), "someone@elsewhere.example".into()],
            cc: vec!["ALEX@Example.com".into()],
            bcc: vec!["x@example.org".into()],
            subject: "Hi".into(),
            text_body: "Hello".into(),
            html_body: None,
            in_reply_to: None,
            reply_to: None,
            references: None,
            attachments: vec![],
            auto_submitted: false,
            filter_forward: false,
            pgp: None,
            calendar: None,
        };
        assert_eq!(sink.local_recipients(&msg), vec!["sam@example.com", "alex@example.com"]);
        // What lands in the shared mailbox: from the demo identity, marked, plain text.
        let html = SendableMessage {
            from: "Someone Else <alex@example.com>".into(),
            text_body: String::new(),
            html_body: Some("<p>Hi <img src=\"data:image/png;base64,AAAA\"><b>there</b></p>".into()),
            ..msg.clone()
        };
        let copy = sink.visitor_copy(&html);
        assert_eq!(copy.from, "alex@example.com");
        assert_eq!(copy.subject, "[Demo visitor] Hi");
        assert!(copy.html_body.is_none() && copy.attachments.is_empty());
        assert!(copy.text_body.contains("Hi") && copy.text_body.contains("there") && !copy.text_body.contains("data:"), "{}", copy.text_body);
        assert_eq!(sink.visitor_copy(&copy).subject, "[Demo visitor] Hi", "marked once");
        config.demo.name = Some("Alex Morgan".into());
        assert_eq!(DemoSink::new(&config).visitor_copy(&html).from, "Alex Morgan <alex@example.com>");
        // No LMTP_HOST: nothing is delivered, the send still "works".
        assert!(sink.send_message(&creds, &msg).await.is_ok());
        let bad = SendableMessage { to: vec!["not an address".into()], ..msg };
        assert!(matches!(sink.send_message(&creds, &bad).await, Err(SmtpError::InvalidAddress(_))));
    }

    #[test]
    fn limits_per_client_and_window() {
        let mut c = cfg();
        c.sends_per_hour = 2;
        c.drafts_per_hour = 1;
        let l = Limiter::default();
        let t = Instant::now();
        let a: IpAddr = "203.0.113.5".parse().unwrap();
        let b: IpAddr = "203.0.113.6".parse().unwrap();
        assert!(l.check(&c, a, Class::Send, None, t).is_ok());
        assert!(l.check(&c, a, Class::Send, None, t).is_ok());
        assert!(l.check(&c, a, Class::Send, None, t).is_err());
        assert!(l.check(&c, b, Class::Send, None, t).is_ok(), "another client has its own count");
        assert!(l.check(&c, a, Class::Send, None, t + Duration::from_secs(3601)).is_ok(), "the window slides");
        // Saving the same draft again is free; a second new draft is not.
        assert!(l.check(&c, a, Class::Draft, Some("d1".into()), t).is_ok());
        assert!(l.check(&c, a, Class::Draft, Some("d1".into()), t).is_ok());
        assert!(l.check(&c, a, Class::Draft, Some("d2".into()), t).is_err());
        // One IPv6 /56 is one client.
        let x: IpAddr = "2001:db8:1:200::1".parse().unwrap();
        let y: IpAddr = "2001:db8:1:2ff:ffff::9".parse().unwrap();
        let z: IpAddr = "2001:db8:1:300::1".parse().unwrap();
        assert_eq!(client_key(x), client_key(y));
        assert_ne!(client_key(x), client_key(z));
    }

    #[test]
    fn all_clients_together_have_a_limit_too() {
        let mut c = cfg();
        c.sends_per_hour = 2;
        c.global_factor = 3;
        let l = Limiter::default();
        let t = Instant::now();
        for i in 0..6u8 {
            let ip = IpAddr::from([198, 51, 100, i]);
            assert!(l.check(&c, ip, Class::Send, None, t).is_ok(), "{i}");
        }
        let fresh = IpAddr::from([198, 51, 100, 200]);
        assert!(l.check(&c, fresh, Class::Send, None, t).is_err(), "6 sends over all clients: full");
        assert!(l.check(&c, fresh, Class::Search, None, t).is_ok(), "per class");
        assert!(l.check(&c, fresh, Class::Send, None, t + Duration::from_secs(3601)).is_ok());
        // A client over its own limit does not use up everyone's.
        let l = Limiter::default();
        let a = IpAddr::from([198, 51, 100, 1]);
        for _ in 0..10 {
            let _ = l.check(&c, a, Class::Send, None, t);
        }
        for i in 2..6u8 {
            assert!(l.check(&c, IpAddr::from([198, 51, 100, i]), Class::Send, None, t).is_ok(), "{i}");
        }
    }

    #[test]
    fn a_full_table_shares_an_overflow_count_instead_of_refusing() {
        let mut c = cfg();
        c.writes_per_minute = 1;
        c.global_factor = 1_000_000;
        let l = Limiter::default();
        let t = Instant::now();
        {
            let mut w = l.inner.lock().unwrap();
            for i in 0..MAX_KEYS as u32 {
                w.map.insert((Who::Client(IpAddr::from(i.to_be_bytes())), Class::Write), VecDeque::from([(t, None)]));
            }
        }
        // Nothing stale to prune: newcomers share the overflow count.
        let newcomer = IpAddr::from([203, 0, 113, 77]);
        assert!(l.check(&c, newcomer, Class::Write, None, t).is_ok());
        assert!(l.inner.lock().unwrap().map.contains_key(&(Who::Overflow, Class::Write)));
        assert!(!l.inner.lock().unwrap().map.contains_key(&(Who::Client(newcomer), Class::Write)));
        // An hour later the old keys are pruned and newcomers get their own.
        let later = t + Duration::from_secs(3700);
        assert!(l.check(&c, newcomer, Class::Write, None, later).is_ok());
        assert!(l.inner.lock().unwrap().map.contains_key(&(Who::Client(newcomer), Class::Write)));
    }

    #[test]
    fn text_fields_are_short() {
        assert_eq!(oversized_field(&serde_json::json!({"name": "a".repeat(1024)})), None);
        assert_eq!(oversized_field(&serde_json::json!({"name": "a".repeat(1025)})).as_deref(), Some("name"));
        assert_eq!(oversized_field(&serde_json::json!({"description": "a".repeat(8000)})), None);
        assert_eq!(oversized_field(&serde_json::json!({"a": [{"value": "a".repeat(2000)}]})).as_deref(), Some("value"));
        assert_eq!(oversized_field(&serde_json::json!(["a".repeat(2000)])).as_deref(), Some(""));
    }

    #[test]
    fn row_caps_only_for_changes_that_add_rows() {
        assert_eq!(row_cap(&Method::POST, &seg("contacts")), Some(("contacts", 200)));
        assert_eq!(row_cap(&Method::POST, &seg("contact-groups/g1/members")), Some(("contact_group_members", 300)));
        assert_eq!(row_cap(&Method::DELETE, &seg("contacts/c1")), None);
        assert_eq!(row_cap(&Method::PUT, &seg("filters/f1")), None);
    }
}
