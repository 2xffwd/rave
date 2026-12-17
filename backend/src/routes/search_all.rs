//! Global search (issue #116): `GET /api/search/all?q=&limit=` →
//! `{query, groups: [{kind, status, total, items}]}`, one group per product
//! in a fixed order: `mail`, `chat`, `files`, `contacts`, `calendar`, `tasks`,
//! `notes`.
//!
//! Each product is asked through its own search (the same code, auth and
//! switches as its own route), all at once, each with [`SOURCE_BUDGET`]:
//!
//! - `mail`: `POST /api/search` (Rave's cache and index, not the IMAP
//!   server); items as its `results`, newest first.
//! - `chat`: `GET /api/chat/search` (feature `matrix`, and only with a chat
//!   index); items as its `hits`.
//! - `files`: `GET /api/files/search` (FILES_ENABLED); items as its `items`.
//! - `contacts`: `GET /api/contacts?q=`; contacts linked as one person are
//!   listed once.
//! - `calendar`: the title, place and description of the events of Rave's
//!   own calendar and the shown other calendars, upcoming first (soonest
//!   first), then past ones (latest first); items as `GET /api/calendar/events`.
//! - `tasks`: every task list and shared board, as `GET /api/tasks?q=`
//!   (titles and notes, `label:`, `milestone:`, `#12`), plus the comments
//!   Rave keeps itself (tasks of lists that are not shared boards; a board's
//!   comments are in its Matrix room, which no index holds). Open cards
//!   first, then done ones; a title match before a notes or comment match.
//!   Items as its `tasks`, each with `list_name` (its list or board).
//! - `notes`: `GET /api/notebook/search` (NOTES_ENABLED): titles, text and
//!   tags of the notebook, best first; items as its `items`.
//!
//! `status` is `ok`, `off` (the product is not on for this user or server:
//! no items), `timeout` (it took longer than its budget: no items, the
//! others are still answered) or `error`. `total` is how many the product's
//! own search found, where it says (`null` for mail, whose search answers a
//! page at a time). `limit` is per group, 1–10 (default 5). `q` must not be
//! empty, at most 1000 characters. Each product's search syntax applies to
//! its group (mail operators to mail, `type:` to files, ...).

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use axum::extract::Query;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::auth::session::SessionState;
use crate::db;
use crate::error::AppError;
use crate::routes::AppServices;

/// How long one product's search may take before its group is left out.
#[cfg(not(test))]
pub const SOURCE_BUDGET: Duration = Duration::from_millis(800);
/// Longer in tests: many run at once on a busy machine.
#[cfg(test)]
pub const SOURCE_BUDGET: Duration = Duration::from_secs(3);
/// Items per group unless asked otherwise, and at most.
const DEFAULT_LIMIT: usize = 5;
const MAX_LIMIT: usize = 10;
/// Longest query accepted.
const MAX_QUERY: usize = 1000;

#[derive(Deserialize)]
pub struct SearchAllParams {
    #[serde(default)]
    pub q: String,
    pub limit: Option<usize>,
}

/// The products, in the order the groups are listed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Mail,
    Chat,
    Files,
    Contacts,
    Calendar,
    Tasks,
    Notes,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Ok,
    Off,
    Timeout,
    Error,
}

#[derive(Debug, Serialize)]
pub struct Group {
    pub kind: Kind,
    pub status: Status,
    pub total: Option<u64>,
    pub items: Vec<Value>,
}

/// What a product's search found: its first items and how many there are
/// (when it says), or `None` when the product is off.
type Found = Option<(Vec<Value>, Option<u64>)>;
type Source = Pin<Box<dyn Future<Output = Result<Found, AppError>> + Send>>;

/// Run every product's search at once, each within `budget`; a slow or
/// failing one gives its group a status instead of holding up the rest.
pub async fn gather(sources: Vec<(Kind, Source)>, budget: Duration) -> Vec<Group> {
    let runs = sources.into_iter().map(|(kind, source)| async move {
        let (status, items, total) = match tokio::time::timeout(budget, source).await {
            Ok(Ok(Some((items, total)))) => (Status::Ok, items, total),
            Ok(Ok(None)) => (Status::Off, Vec::new(), None),
            Ok(Err(error)) => {
                tracing::warn!(?kind, error = %error, "Global search: a product's search failed");
                (Status::Error, Vec::new(), None)
            }
            Err(_) => {
                tracing::info!(?kind, "Global search: a product's search took too long");
                (Status::Timeout, Vec::new(), None)
            }
        };
        Group { kind, status, total, items }
    });
    futures::future::join_all(runs).await
}

/// A handler's JSON answer, or its error.
async fn answer(r: Result<Response, AppError>) -> Result<Value, AppError> {
    let resp = r?;
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), 16 * 1024 * 1024)
        .await
        .map_err(|e| AppError::InternalError(format!("Global search: unreadable answer: {e}")))?;
    if !status.is_success() {
        return Err(AppError::InternalError(format!("Global search: a product's search answered {status}")));
    }
    serde_json::from_slice(&bytes).map_err(|e| AppError::InternalError(format!("Global search: {e}")))
}

fn array(v: &mut Value, key: &str) -> Vec<Value> {
    match v.get_mut(key).map(Value::take) {
        Some(Value::Array(a)) => a,
        _ => Vec::new(),
    }
}

/// Tests: make one product of a user slow, to see the budget at work.
#[cfg(test)]
pub static SLOW: std::sync::Mutex<Vec<(String, Kind)>> = std::sync::Mutex::new(Vec::new());

#[cfg(test)]
async fn test_delay(user: &str, kind: Kind) {
    let slow = SLOW.lock().unwrap().iter().any(|(u, k)| u == user && *k == kind);
    if slow {
        tokio::time::sleep(SOURCE_BUDGET * 3).await;
    }
}

#[cfg(not(test))]
async fn test_delay(_user: &str, _kind: Kind) {}

/// `GET /api/search/all`.
pub async fn search_all(
    Extension(session): Extension<SessionState>,
    services: AppServices,
    Query(p): Query<SearchAllParams>,
) -> Result<Response, AppError> {
    let q = p.q.trim().to_string();
    if q.is_empty() {
        return Err(AppError::BadRequest("Query parameter 'q' is required and must not be empty".to_string()));
    }
    if q.chars().count() > MAX_QUERY {
        return Err(AppError::BadRequest("The search is too long".to_string()));
    }
    let limit = p.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);

    let sources: Vec<(Kind, Source)> = vec![
        (Kind::Mail, Box::pin(mail(session.clone(), services.clone(), q.clone(), limit))),
        (Kind::Chat, Box::pin(chat(session.clone(), services.clone(), q.clone(), limit))),
        (Kind::Files, Box::pin(files(session.clone(), services.clone(), q.clone(), limit))),
        (Kind::Contacts, Box::pin(contacts(session.clone(), services.clone(), q.clone(), limit))),
        (Kind::Calendar, Box::pin(calendar(session.clone(), services.clone(), q.clone(), limit))),
        (Kind::Tasks, Box::pin(tasks(session.clone(), services.clone(), q.clone(), limit))),
        (Kind::Notes, Box::pin(notes(session, services, q.clone(), limit))),
    ];
    let groups = gather(sources, SOURCE_BUDGET).await;
    Ok(Json(json!({ "query": q, "groups": groups })).into_response())
}

async fn mail(session: SessionState, s: AppServices, q: String, limit: usize) -> Result<Found, AppError> {
    test_delay(&session.user_hash, Kind::Mail).await;
    let params: crate::routes::search::SearchParams = serde_json::from_value(json!({ "q": q, "limit": limit }))
        .map_err(|e| AppError::InternalError(e.to_string()))?;
    let mut v = answer(
        crate::routes::search::search_messages(
            Extension(session),
            Extension(s.search_engine),
            Extension(s.db_pool_manager),
            Extension(s.imap_client),
            Extension(s.config),
            Json(params),
        )
        .await,
    )
    .await?;
    Ok(Some((array(&mut v, "results"), None)))
}

#[cfg(feature = "matrix")]
async fn chat(session: SessionState, s: AppServices, q: String, limit: usize) -> Result<Found, AppError> {
    test_delay(&session.user_hash, Kind::Chat).await;
    // No index: chat was never on for this user (or not on this server).
    if !s.search_engine.has_chat_index(&session.user_hash) {
        return Ok(None);
    }
    let params = crate::routes::chat_search::SearchParams { q, limit: Some(limit), ..Default::default() };
    let mut v = answer(crate::routes::chat_search::search(Extension(session), Extension(s.search_engine), Query(params)).await).await?;
    // A query with a mail-only operator (in:, is:unread, ...) is not for chat.
    if v["mail_only"].as_bool() == Some(true) {
        return Ok(None);
    }
    let total = v["total"].as_u64();
    Ok(Some((array(&mut v, "hits"), total)))
}

#[cfg(not(feature = "matrix"))]
async fn chat(_session: SessionState, _s: AppServices, _q: String, _limit: usize) -> Result<Found, AppError> {
    Ok(None)
}

async fn files(session: SessionState, s: AppServices, q: String, limit: usize) -> Result<Found, AppError> {
    test_delay(&session.user_hash, Kind::Files).await;
    // As the Files routes' guard.
    if !s.config.files_enabled {
        return Ok(None);
    }
    let params = crate::routes::files::FileSearchQuery { q, offset: None, limit: Some(limit as u32) };
    let mut v = answer(crate::routes::files::search(Extension(session), s, Query(params)).await).await?;
    let total = v["total"].as_u64();
    Ok(Some((array(&mut v, "items"), total)))
}

async fn notes(session: SessionState, s: AppServices, q: String, limit: usize) -> Result<Found, AppError> {
    test_delay(&session.user_hash, Kind::Notes).await;
    // As the notebook routes' guard.
    if !s.config.notebook_on() {
        return Ok(None);
    }
    let r = crate::routes::notebook::search_notes(&s, &session, &q, 0, limit as u32, true).await?;
    let total = r.total as u64;
    let items = r.items.into_iter().map(|n| serde_json::to_value(n).unwrap_or(Value::Null)).collect();
    Ok(Some((items, Some(total))))
}

async fn contacts(session: SessionState, s: AppServices, q: String, limit: usize) -> Result<Found, AppError> {
    test_delay(&session.user_hash, Kind::Contacts).await;
    // A few more than asked: a person's other contacts are left out.
    let params = crate::routes::contacts::ListContactsParams { q: Some(q), limit: (limit * 3) as u32, offset: 0 };
    let mut v = answer(crate::routes::contacts::list_contacts_handler(Extension(session), Extension(s.db_pool_manager), Query(params)).await).await?;
    let total = v["total_count"].as_u64();
    let items: Vec<Value> = array(&mut v, "contacts")
        .into_iter()
        .filter(|c| c["person"]["primary"].as_bool() != Some(false))
        .take(limit)
        .collect();
    Ok(Some((items, total)))
}

async fn calendar(session: SessionState, s: AppServices, q: String, limit: usize) -> Result<Found, AppError> {
    test_delay(&session.user_hash, Kind::Calendar).await;
    let now = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S").to_string();
    let events = db::pool::with_user_db(&s.db_pool_manager, &session.user_hash, move |conn| {
        // A few more than asked of each: the upcoming ones are picked from them.
        let mut events = db::calendar::search_events(conn, &q, 100)?;
        events.extend(crate::calendar::store::search_events(conn, &q, 100).unwrap_or_default());
        Ok(events)
    })
    .await
    .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;
    let total = events.len() as u64;
    let items = upcoming_first(events, &now)
        .into_iter()
        .take(limit)
        .map(|e| serde_json::to_value(e).unwrap_or(Value::Null))
        .collect();
    Ok(Some((items, Some(total))))
}

/// Events still to come (or going on, or a series) soonest first, then past
/// ones latest first. Times compare as stored (`YYYY-MM-DDTHH:MM:SS`, a `Z`
/// or an offset after it), close enough for an order.
fn upcoming_first(events: Vec<db::calendar::CalendarEvent>, now: &str) -> Vec<db::calendar::CalendarEvent> {
    let (mut coming, mut past): (Vec<_>, Vec<_>) =
        events.into_iter().partition(|e| e.recurrence_rule.is_some() || e.end_time.as_str() >= now);
    coming.sort_by(|a, b| a.start_time.cmp(&b.start_time));
    past.sort_by(|a, b| b.start_time.cmp(&a.start_time));
    coming.extend(past);
    coming
}

async fn tasks(session: SessionState, s: AppServices, q: String, limit: usize) -> Result<Found, AppError> {
    test_delay(&session.user_hash, Kind::Tasks).await;
    let pool = s.db_pool_manager.clone();
    let user = session.user_hash.clone();
    let params = crate::routes::tasks::TasksQuery { q: Some(q.clone()), status: Some("all".to_string()), ..Default::default() };
    let mut v = answer(crate::routes::tasks::list_tasks(Extension(session), Extension(s.db_pool_manager), Query(params)).await).await?;
    let found = array(&mut v, "tasks");
    let query = crate::tasks::marks::Query::parse(&q);
    // The task search reads titles and notes; comments kept in Rave (tasks of
    // lists other than shared boards) are read here too. A shared board's
    // comments are in its Matrix room, which no index of Rave's holds.
    let (lists, by_comment) = db::pool::with_user_db(&pool, &user, move |conn| {
        let lists = crate::tasks::store::lists(conn)?;
        let mut by_comment = Vec::new();
        if !query.words.is_empty() && !query.has_marks() {
            let shown: std::collections::HashSet<i64> = lists.iter().map(|l| l.id).collect();
            let mut st = conn
                .prepare("SELECT c.task_id, c.body FROM task_comments c JOIN tasks t ON t.id = c.task_id ORDER BY c.created_at DESC")
                .map_err(|e| e.to_string())?;
            let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(|e| e.to_string())?;
            let mut ids: Vec<String> = Vec::new();
            for row in rows {
                let (id, body) = row.map_err(|e| e.to_string())?;
                let body = body.to_lowercase();
                if !ids.contains(&id) && query.words.iter().all(|w| body.contains(w.as_str())) {
                    ids.push(id);
                }
                if ids.len() >= 200 {
                    break;
                }
            }
            for id in ids {
                if let Some(t) = crate::tasks::store::task(conn, &id)?
                    && shown.contains(&t.list_id)
                {
                    by_comment.push(t);
                }
            }
        }
        Ok((lists, by_comment))
    })
    .await
    .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;
    let names: std::collections::HashMap<i64, String> = lists.into_iter().map(|l| (l.id, l.name)).collect();
    let words = crate::tasks::marks::Query::parse(&q).words;
    let mut all: Vec<(bool, bool, Value)> = Vec::new();
    for t in found.into_iter().chain(by_comment.into_iter().map(|t| serde_json::to_value(t).unwrap_or(Value::Null))) {
        if all.iter().any(|(_, _, x)| x["id"] == t["id"]) {
            continue;
        }
        let done = t["completed"].as_bool() == Some(true);
        let title = t["title"].as_str().unwrap_or("").to_lowercase();
        let in_title = !words.is_empty() && words.iter().all(|w| title.contains(w.as_str()));
        all.push((done, !in_title, t));
    }
    let total = all.len() as u64;
    // Open cards first, then done ones; within each, a match in the title
    // before one in the notes or comments; otherwise in the search's order.
    all.sort_by_key(|(done, not_title, _)| (*done, *not_title));
    let items = all
        .into_iter()
        .take(limit)
        .map(|(_, _, mut t)| {
            let list = t["list_id"].as_i64().and_then(|id| names.get(&id).cloned());
            t["list_name"] = json!(list);
            t
        })
        .collect();
    Ok(Some((items, Some(total))))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(id: &str, start: &str, end: &str, rule: Option<&str>) -> db::calendar::CalendarEvent {
        db::calendar::CalendarEvent {
            id: id.into(),
            title: id.into(),
            description: String::new(),
            location: String::new(),
            start_time: start.into(),
            end_time: end.into(),
            all_day: false,
            recurrence_rule: rule.map(Into::into),
            attendees: "[]".into(),
            organizer: String::new(),
            status: "confirmed".into(),
            source: "local".into(),
            source_uid: None,
            source_message_uid: None,
            source_message_folder: None,
            meeting_url: None,
            color: None,
            reminder_minutes: None,
            time_zone: None,
            created_at: String::new(),
            updated_at: String::new(),
            series_id: None,
            recurrence_id: None,
            guest_copy: false,
            exdates: None,
            my_response: None,
        }
    }

    #[test]
    fn upcoming_events_come_first_soonest_first_then_past_latest_first() {
        let now = "2026-06-15T12:00:00";
        let events = vec![
            event("old", "2026-01-01T10:00:00", "2026-01-01T11:00:00", None),
            event("later", "2026-09-01T10:00:00", "2026-09-01T11:00:00", None),
            event("recent", "2026-06-01T10:00:00", "2026-06-01T11:00:00", None),
            event("soon", "2026-06-16T10:00:00", "2026-06-16T11:00:00", None),
            event("now", "2026-06-15T11:00:00", "2026-06-15T13:00:00", None),
            event("weekly", "2025-01-01T10:00:00", "2025-01-01T11:00:00", Some("FREQ=WEEKLY")),
        ];
        let order: Vec<String> = upcoming_first(events, now).into_iter().map(|e| e.id).collect();
        assert_eq!(order, ["weekly", "now", "soon", "later", "recent", "old"]);
    }

    #[tokio::test]
    async fn a_slow_or_failing_source_does_not_hold_up_the_others() {
        let fast: Source = Box::pin(async { Ok(Some((vec![json!({ "id": 1 })], Some(1)))) });
        let slow: Source = Box::pin(async {
            tokio::time::sleep(Duration::from_secs(5)).await;
            Ok(Some((vec![json!({ "id": 2 })], Some(1))))
        });
        let off: Source = Box::pin(async { Ok(None) });
        let failing: Source = Box::pin(async { Err(AppError::InternalError("broken".into())) });
        let started = std::time::Instant::now();
        let groups = gather(
            vec![(Kind::Mail, fast), (Kind::Chat, slow), (Kind::Files, off), (Kind::Tasks, failing)],
            Duration::from_millis(100),
        )
        .await;
        assert!(started.elapsed() < Duration::from_secs(2), "the slow one is not waited for");
        let got: Vec<(Kind, Status, usize)> = groups.iter().map(|g| (g.kind, g.status, g.items.len())).collect();
        assert_eq!(
            got,
            [(Kind::Mail, Status::Ok, 1), (Kind::Chat, Status::Timeout, 0), (Kind::Files, Status::Off, 0), (Kind::Tasks, Status::Error, 0)]
        );
    }
}
