//! Export as mbox: a conversation, a selection of messages or a whole folder
//! as one `.mbox` file (mboxrd, RFC 4155), each message the IMAP server's
//! source unchanged except for its line ends.
//!
//! - `POST /api/export/mbox` with a [`MboxSelection`] works out which
//!   messages go in (oldest first) and returns a one-time ticket
//!   `{token, fileName, count}`.
//! - `GET /api/export/mbox/{token}` (within a minute, by the same signed-in
//!   account) sends the file. The browser follows a plain link, so the file
//!   goes to disk as it arrives and the browser's own download can cancel it;
//!   a link carries no CSRF header, and the ticket from the POST stands in for
//!   it (as for the administrators' export). The ticket can be followed a
//!   few times within its minute ([`TICKET_USES`]): the Android app's WebView
//!   asks for the link itself, sees a download and drops it, then the app
//!   fetches the same link again to save the file in Downloads.
//!
//! The file is made while it is sent: one message is fetched from IMAP at a
//! time, when the browser has taken the one before (the body is a pull
//! stream), so memory holds one message whatever the export's size, and a
//! cancelled download drops the stream, which stops the fetching.
//!
//! The demo refuses both (the POST is not one of its allowed changes, the GET
//! is one of its refused reads).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::Path;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use futures::StreamExt;
use rand::Rng;
use serde::{Deserialize, Serialize};

use super::{build_creds, cipher_for};
use crate::auth::session::SessionState;
use crate::db;
use crate::error::{AppError, codes};
use crate::folder_cipher::FolderId;
use crate::imap::client::{ImapClient, ImapError};

/// How long a ticket waits for its download.
const TICKET_TTL: Duration = Duration::from_secs(60);
/// How often a ticket's link can be followed within [`TICKET_TTL`]. More
/// than once: a WebView (the Android app) requests the link, finds a
/// download and cancels it, and the app's own download manager then fetches
/// it again; a dropped request stops its stream, so the first costs at most
/// one message fetched.
const TICKET_USES: u8 = 3;
/// Most messages named one by one in a selection.
pub(crate) const MAX_SELECTED: usize = 50_000;

/// What to export (`kind` says which). Each kind resolves to a list of
/// messages when the export is prepared; a later kind (a whole search, as
/// *Select all matching* gives it) only needs its own arm in [`resolve`].
#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MboxSelection {
    /// The conversation of one message, across folders, as the reading pane
    /// shows it.
    Thread { folder: FolderId, uid: u32 },
    /// Messages picked in the list (one folder, a tag's list or search
    /// results across folders).
    Messages { messages: Vec<MessageRef> },
    /// Conversation rows picked in a folder's list (conversations on): each
    /// row's whole conversation across folders, as [`MboxSelection::Thread`]
    /// gives it, so a row with your reply in Sent exports both. Rows already
    /// gone are left out; all of them gone is 404.
    Threads { messages: Vec<MessageRef> },
    /// Every message in a folder, as the IMAP server lists it now.
    Folder { folder: FolderId },
    /// "Select all N matching": every message of a folder's list (with its
    /// filters) or of a search, as `crate::routes::bulk_jobs` resolves it.
    Matching { set: crate::routes::bulk_jobs::MatchingSet },
}

#[derive(Debug, Deserialize)]
pub struct MessageRef {
    pub folder: FolderId,
    pub uid: u32,
}

/// The answer to `POST /api/export/mbox`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MboxTicket {
    pub token: String,
    pub file_name: String,
    pub count: usize,
}

/// A prepared export: the messages (folder, UID) in file order.
struct Plan {
    account_id: String,
    messages: Vec<(String, u32)>,
    file_name: String,
    created: Instant,
    /// How often the link was followed.
    uses: u8,
}

/// Prepared exports waiting for their download. In memory: a restart only
/// means starting the export again.
static TICKETS: LazyLock<Mutex<HashMap<String, Plan>>> = LazyLock::new(Default::default);

fn add_ticket(plan: Plan) -> String {
    let token: String = {
        let mut rng = rand::rng();
        (0..32).map(|_| format!("{:02x}", rng.random::<u8>())).collect()
    };
    let mut map = TICKETS.lock().unwrap_or_else(|e| e.into_inner());
    map.retain(|_, p| p.created.elapsed() < TICKET_TTL);
    map.insert(token.clone(), plan);
    token
}

/// The prepared export's messages and file name, for the account that
/// prepared it, at most [`TICKET_USES`] times.
fn take_ticket(token: &str, account_id: &str) -> Option<(Vec<(String, u32)>, String)> {
    let mut map = TICKETS.lock().unwrap_or_else(|e| e.into_inner());
    map.retain(|_, p| p.created.elapsed() < TICKET_TTL);
    let plan = map.get_mut(token).filter(|p| p.account_id == account_id)?;
    plan.uses += 1;
    if plan.uses < TICKET_USES {
        return Some((plan.messages.clone(), plan.file_name.clone()));
    }
    map.remove(token).map(|p| (p.messages, p.file_name))
}

// ---------------------------------------------------------------------------
// mboxrd
// ---------------------------------------------------------------------------

/// The `From ` line that starts a message in the file: the envelope sender
/// (Return-Path, else the From address, else `MAILER-DAEMON`) and the date
/// (the Date header, else `fallback_epoch`) in `asctime` form, UTC.
pub(crate) fn from_line(raw: &[u8], fallback_epoch: i64) -> String {
    let parsed = mail_parser::MessageParser::default().parse_headers(raw);
    let mut sender = crate::fetch::deliver::return_path(raw);
    if sender.is_empty() {
        sender = parsed
            .as_ref()
            .and_then(|m| m.from())
            .and_then(|a| a.first())
            .and_then(|a| a.address())
            .unwrap_or_default()
            .to_string();
    }
    // One word: the line is split on spaces by readers.
    let sender: String = sender.chars().filter(|c| !c.is_whitespace() && !c.is_control()).collect();
    let sender = if sender.is_empty() { "MAILER-DAEMON".to_string() } else { sender };
    let epoch = parsed.as_ref().and_then(|m| m.date()).map(|d| d.to_timestamp()).unwrap_or(fallback_epoch);
    let date = chrono::DateTime::from_timestamp(epoch, 0).unwrap_or_default();
    format!("From {sender} {}\n", date.format("%a %b %e %H:%M:%S %Y"))
}

/// One message as an mboxrd entry, appended to `out`: its `From ` line, the
/// source with CRLF line ends made LF (mbox files use LF), every line that
/// matches `>*From ` quoted with one more `>`, a line end at the end if it
/// had none, and the empty line that ends the entry.
pub(crate) fn push_mboxrd(raw: &[u8], fallback_epoch: i64, out: &mut Vec<u8>) {
    out.extend_from_slice(from_line(raw, fallback_epoch).as_bytes());
    let mut rest = raw;
    while !rest.is_empty() {
        let (line, next) = match rest.iter().position(|&b| b == b'\n') {
            Some(i) => (&rest[..i], &rest[i + 1..]),
            None => (rest, &rest[rest.len()..]),
        };
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let quotes = line.iter().take_while(|&&b| b == b'>').count();
        if line[quotes..].starts_with(b"From ") {
            out.push(b'>');
        }
        out.extend_from_slice(line);
        out.push(b'\n');
        rest = next;
    }
    out.push(b'\n');
}

/// The file name: `stem` made safe for file systems (as a `.eml` download's)
/// with `.mbox`, or `fallback.mbox`.
fn mbox_filename(stem: &str, fallback: &str) -> String {
    let stem = super::raw::safe_stem(stem);
    if stem.is_empty() { format!("{fallback}.mbox") } else { format!("{stem}.mbox") }
}

/// A conversation's file name: its first subject without reply and forward
/// prefixes.
fn thread_stem(subject: &str) -> String {
    let mut s = subject.trim();
    loop {
        let lower = s.to_ascii_lowercase();
        let Some(prefix) = ["re:", "fwd:", "fw:", "aw:", "sv:", "vs:", "wg:", "tr:", "rv:", "r:", "re :", "tr :"]
            .iter()
            .find(|p| lower.starts_with(**p))
        else {
            break;
        };
        s = s[prefix.len()..].trim_start();
    }
    s.to_string()
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

fn not_found(folder: &str, uid: u32) -> AppError {
    AppError::NotFound(format!("Message UID {uid} not found in folder {folder}"))
}

fn imap_error(e: ImapError) -> AppError {
    match e {
        ImapError::FolderNotFound(f) => AppError::NotFound(format!("Folder {f} not found")),
        other => AppError::ServiceUnavailable(format!("IMAP error: {other}")),
    }
}

/// The messages of a selection, in file order (oldest first where the cache
/// knows the date), and the file name.
async fn resolve(
    session: &SessionState,
    imap_client: &Arc<dyn ImapClient>,
    db_pool_manager: &Arc<db::pool::DbPoolManager>,
    search_engine: &Arc<crate::search::engine::SearchEngine>,
    selection: MboxSelection,
) -> Result<(Vec<(String, u32)>, String), AppError> {
    let cipher = cipher_for(session);
    match selection {
        MboxSelection::Thread { folder, uid } => {
            let folder = cipher.decrypt(&folder)?;
            let f = folder.clone();
            let members = db::pool::with_user_db(db_pool_manager, &session.user_hash, move |conn| super::thread_members(conn, &f, uid))
                .await
                .map_err(AppError::InternalError)?
                .ok_or_else(|| not_found(&folder, uid))?;
            // The same message in two folders (a copy in the archive, say) once.
            let mut seen = HashSet::new();
            let members: Vec<_> = members
                .into_iter()
                .filter(|m| m.message_id.as_deref().filter(|id| !id.is_empty()).is_none_or(|id| seen.insert(id.to_string())))
                .collect();
            let stem = members.iter().map(|m| thread_stem(&m.subject)).find(|s| !s.is_empty()).unwrap_or_default();
            Ok((members.into_iter().map(|m| (m.folder, m.uid)).collect(), mbox_filename(&stem, "conversation")))
        }
        MboxSelection::Threads { messages } => {
            if messages.is_empty() {
                return Err(AppError::BadRequest("No messages selected".to_string()));
            }
            if messages.len() > MAX_SELECTED {
                return Err(AppError::BadRequest(format!("At most {MAX_SELECTED} messages at a time")));
            }
            let rows = messages.iter().map(|m| Ok((cipher.decrypt(&m.folder)?, m.uid))).collect::<Result<Vec<_>, AppError>>()?;
            let (members, conversations) = db::pool::with_user_db(db_pool_manager, &session.user_hash, move |conn| {
                let mut members = Vec::new();
                let mut conversations = 0usize;
                let mut seen_rows = HashSet::new();
                for (folder, uid) in rows {
                    if seen_rows.contains(&(folder.clone(), uid)) {
                        continue;
                    }
                    let Some(thread) = super::thread_members(conn, &folder, uid)? else { continue };
                    // A second row of the same conversation (another folder's) adds nothing.
                    seen_rows.extend(thread.iter().map(|m| (m.folder.clone(), m.uid)));
                    conversations += 1;
                    members.extend(thread);
                }
                Ok((members, conversations))
            })
            .await
            .map_err(AppError::InternalError)?;
            if members.is_empty() {
                let first = &messages[0];
                return Err(not_found(&cipher.decrypt(&first.folder)?, first.uid));
            }
            // Each message once, and the same message in two folders (a copy
            // in the archive, say) once, as for one conversation.
            let (mut seen_refs, mut seen_ids) = (HashSet::new(), HashSet::new());
            let mut members: Vec<_> = members
                .into_iter()
                .filter(|m| seen_refs.insert((m.folder.clone(), m.uid)))
                .filter(|m| m.message_id.as_deref().filter(|id| !id.is_empty()).is_none_or(|id| seen_ids.insert(id.to_string())))
                .collect();
            if members.len() > MAX_SELECTED {
                return Err(AppError::BadRequest(format!("At most {MAX_SELECTED} messages at a time")));
            }
            members.sort_by_key(|m| m.date_epoch);
            let name = if conversations == 1 {
                let stem = members.iter().map(|m| thread_stem(&m.subject)).find(|s| !s.is_empty()).unwrap_or_default();
                mbox_filename(&stem, "conversation")
            } else {
                mbox_filename(&format!("conversations {}", chrono::Utc::now().format("%Y-%m-%d")), "conversations")
            };
            Ok((members.into_iter().map(|m| (m.folder, m.uid)).collect(), name))
        }
        MboxSelection::Messages { messages } => {
            if messages.is_empty() {
                return Err(AppError::BadRequest("No messages selected".to_string()));
            }
            if messages.len() > MAX_SELECTED {
                return Err(AppError::BadRequest(format!("At most {MAX_SELECTED} messages at a time")));
            }
            let mut seen = HashSet::new();
            let mut wanted = Vec::with_capacity(messages.len());
            for m in &messages {
                let folder = cipher.decrypt(&m.folder)?;
                if seen.insert((folder.clone(), m.uid)) {
                    wanted.push((folder, m.uid));
                }
            }
            // Oldest first by the cached date; a message not cached (yet)
            // keeps its place after them.
            let mut dated = db::pool::with_user_db(db_pool_manager, &session.user_hash, move |conn| {
                let mut out = Vec::with_capacity(wanted.len());
                for (i, (folder, uid)) in wanted.into_iter().enumerate() {
                    let row = db::messages::get_single_message(conn, &folder, uid)?;
                    let key = row.as_ref().map_or(i64::MAX, |m| m.date_epoch);
                    let subject = row.map(|m| m.subject).unwrap_or_default();
                    out.push((key, i, folder, uid, subject));
                }
                Ok(out)
            })
            .await
            .map_err(AppError::InternalError)?;
            dated.sort_by_key(|(key, i, ..)| (*key, *i));
            let stem = if dated.len() == 1 {
                dated[0].4.clone()
            } else {
                format!("messages {}", chrono::Utc::now().format("%Y-%m-%d"))
            };
            Ok((dated.into_iter().map(|(_, _, f, u, _)| (f, u)).collect(), mbox_filename(&stem, "messages")))
        }
        MboxSelection::Folder { folder } => {
            let folder = cipher.decrypt(&folder)?;
            let mut uids: Vec<u32> = imap_client
                .fetch_uids_and_flags(&build_creds(session), &folder)
                .await
                .map_err(imap_error)?
                .into_iter()
                .map(|(uid, _)| uid)
                .collect();
            // UIDs grow as mail arrives: the folder's own order.
            uids.sort_unstable();
            uids.dedup();
            let name = mbox_filename(&folder, "folder");
            Ok((uids.into_iter().map(|u| (folder.clone(), u)).collect(), name))
        }
        MboxSelection::Matching { set } => {
            let found = crate::routes::bulk_jobs::resolve_matching(
                imap_client,
                db_pool_manager,
                search_engine,
                session,
                &set,
                MAX_SELECTED + 1,
                true,
            )
            .await?;
            if found.len() > MAX_SELECTED {
                return Err(AppError::BadRequest(format!("At most {MAX_SELECTED} messages at a time")));
            }
            if found.is_empty() {
                return Err(AppError::BadRequest("No messages selected".to_string()));
            }
            let stem = match &set.folder {
                Some(id) if set.query.is_none() => cipher.decrypt(id)?,
                _ => format!("search {}", chrono::Utc::now().format("%Y-%m-%d")),
            };
            // Newest first as resolved: the file is oldest first.
            Ok((found.into_iter().rev().collect(), mbox_filename(&stem, "messages")))
        }
    }
}

/// `POST /api/export/mbox`: prepare an export (see the module docs).
pub async fn start_mbox_export(
    Extension(session): Extension<SessionState>,
    Extension(imap_client): Extension<Arc<dyn ImapClient>>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Extension(search_engine): Extension<Arc<crate::search::engine::SearchEngine>>,
    Json(selection): Json<MboxSelection>,
) -> Result<Json<MboxTicket>, AppError> {
    let (messages, file_name) = resolve(&session, &imap_client, &db_pool_manager, &search_engine, selection).await?;
    let count = messages.len();
    let token = add_ticket(Plan { account_id: session.account_id.clone(), messages, file_name: file_name.clone(), created: Instant::now(), uses: 0 });
    Ok(Json(MboxTicket { token, file_name, count }))
}

/// `GET /api/export/mbox/{token}`: the file, made while it is sent.
pub async fn download_mbox_export(
    Extension(session): Extension<SessionState>,
    Extension(imap_client): Extension<Arc<dyn ImapClient>>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Path(token): Path<String>,
) -> Result<Response, AppError> {
    let Some((messages, file_name)) = take_ticket(&token, &session.account_id) else {
        return Err(AppError::Status {
            status: StatusCode::NOT_FOUND,
            code: codes::EXPORT_EXPIRED,
            message: "This export link has expired; start the export again".to_string(),
        });
    };
    let creds = build_creds(&session);
    let user_hash = session.user_hash.clone();
    let total = messages.len();
    let stream = futures::stream::iter(messages).then(move |(folder, uid)| {
        let (imap_client, db_pool_manager, creds, user_hash) = (imap_client.clone(), db_pool_manager.clone(), creds.clone(), user_hash.clone());
        async move {
            let raw = match imap_client.fetch_raw_bytes(&creds, &folder, uid).await {
                Ok(raw) => raw,
                // Gone since the export was prepared (moved or deleted): left out.
                Err(ImapError::MessageNotFound { .. }) => return Ok(Bytes::new()),
                Err(e) => {
                    tracing::warn!(error = %e, "mbox export stopped");
                    return Err(std::io::Error::other("the mail server did not answer"));
                }
            };
            // A message without a Date header is dated as the cache knows it.
            let f = folder.clone();
            let fallback = db::pool::with_user_db(&db_pool_manager, &user_hash, move |conn| db::messages::get_single_message(conn, &f, uid))
                .await
                .ok()
                .flatten()
                .map_or(0, |m| m.date_epoch);
            let mut out = Vec::with_capacity(raw.len() + raw.len() / 32 + 128);
            push_mboxrd(&raw, fallback, &mut out);
            Ok::<_, std::io::Error>(Bytes::from(out))
        }
    });
    tracing::info!(messages = total, "mbox export started");

    let mut res = Body::from_stream(stream).into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/mbox"));
    if let Ok(v) = HeaderValue::from_str(&super::inline_image::disposition("attachment", &file_name)) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    crate::routes::untrusted::harden(h);
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(raw: &[u8]) -> String {
        let mut out = Vec::new();
        push_mboxrd(raw, 0, &mut out);
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn from_line_uses_return_path_then_from_and_the_date() {
        let raw = b"Return-Path: <bounce@example.com>\r\nFrom: Alice <alice@example.com>\r\nDate: Tue, 3 Feb 2026 09:05:07 +0100\r\n\r\nHi";
        assert_eq!(from_line(raw, 0), "From bounce@example.com Tue Feb  3 08:05:07 2026\n");
        let raw = b"From: Alice <alice@example.com>\r\nDate: Wed, 11 Nov 2026 23:59:59 +0000\r\n\r\nHi";
        assert_eq!(from_line(raw, 0), "From alice@example.com Wed Nov 11 23:59:59 2026\n");
        // No sender, no date: MAILER-DAEMON and the cached date.
        assert_eq!(from_line(b"Subject: x\r\n\r\nHi", 86400), "From MAILER-DAEMON Fri Jan  2 00:00:00 1970\n");
    }

    #[test]
    fn mboxrd_quotes_from_lines_and_uses_lf() {
        let raw = b"From: alice@example.com\r\nSubject: x\r\n\r\nFrom here\r\n>From there\r\n>>From: not a header\r\nFromage\r\n From no\r\nend";
        let e = entry(raw);
        let body = e.split_once('\n').unwrap().1;
        assert_eq!(
            body,
            "From: alice@example.com\nSubject: x\n\n>From here\n>>From there\n>>From: not a header\nFromage\n From no\nend\n\n"
        );
        assert!(!e.contains('\r'));
    }

    #[test]
    fn entry_ends_with_one_empty_line() {
        assert!(entry(b"Subject: a\r\n\r\nbody\r\n").ends_with("body\n\n"));
        assert!(entry(b"Subject: a\n\nbody").ends_with("body\n\n"));
    }

    #[test]
    fn file_names() {
        assert_eq!(mbox_filename(&thread_stem("Re: Fwd: SV: Budget 2027"), "conversation"), "Budget 2027.mbox");
        assert_eq!(mbox_filename(&thread_stem("Re:"), "conversation"), "conversation.mbox");
        assert_eq!(mbox_filename("Archive/2024", "folder"), "Archive 2024.mbox");
        assert_eq!(mbox_filename("", "messages"), "messages.mbox");
        assert_eq!(thread_stem("Reply needed"), "Reply needed");
    }

    #[test]
    fn tickets_are_used_a_few_times_and_per_account() {
        let token = add_ticket(Plan { account_id: "a1".into(), messages: vec![("INBOX".into(), 1)], file_name: "x.mbox".into(), created: Instant::now(), uses: 0 });
        assert!(take_ticket(&token, "a2").is_none());
        for _ in 0..TICKET_USES {
            assert_eq!(take_ticket(&token, "a1"), Some((vec![("INBOX".to_string(), 1)], "x.mbox".to_string())));
        }
        assert!(take_ticket(&token, "a1").is_none());
        let old = add_ticket(Plan {
            account_id: "a1".into(),
            messages: vec![],
            file_name: "x.mbox".into(),
            created: Instant::now().checked_sub(TICKET_TTL + Duration::from_secs(1)).unwrap(),
            uses: 0,
        });
        assert!(take_ticket(&old, "a1").is_none());
    }
}
