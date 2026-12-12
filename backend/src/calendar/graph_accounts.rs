//! Outlook.com and Microsoft 365 calendars through Microsoft Graph, two-way.
//!
//! - **Source:** a `cal_sources` row of kind `graph` linked to a Microsoft
//!   connected account (`fetch_account_id`). It has no credentials of its
//!   own: it borrows the account's refresh token through
//!   [`FetchService::graph_access_token`] (Graph scope, rotated tokens stored
//!   with the account's compare-and-set), so mail and calendar never hold
//!   two copies that could drift. Turning Calendar on signs in again with
//!   the Graph scope added (incremental consent); a refused Graph renewal
//!   marks only this source `needs_consent` and stops it until the user
//!   turns Calendar on again. Removing the account removes the source.
//! - **Sync** every [`REFRESH_MINUTES`] (scheduler as CalDAV: `next_sync_at`,
//!   [`MAX_PARALLEL`] at once, two per user; after a failure 1 minute
//!   doubling up to 30, `Retry-After` honoured). Calendars from
//!   `/me/calendars` (name, colour, `canEdit`, default, owner). Events per
//!   shown calendar by a calendarView **delta** round over a window a year
//!   back and two ahead, anchored when the round starts and started again
//!   after [`REANCHOR_SECS`]; the delta link is stored with the data in one
//!   transaction. The default calendar uses the documented
//!   `/me/calendarView/delta`; other calendars try
//!   `/me/calendars/{id}/calendarView/delta` and, when Graph refuses that,
//!   are read in full (`calendarView`, paged) each time (`sync_token` =
//!   `calendarView`). 410 / `syncStateNotFound` → a new round.
//! - **Series:** calendarView gives occurrences and exceptions with their
//!   `seriesMasterId`; masters (from the round, else fetched, at most
//!   [`MAX_MASTER_FETCHES`] per sync) are kept in `graph_series` with their
//!   rule as RRULE, and an occurrence lacking fields takes them from its
//!   master. Rows carry the series id, so the event form's this / following
//!   / all works.
//! - **Writes:** create = POST with start/end in the user's zone by its
//!   Windows name (`tz::windows_zone`; UTC when there is none) and the RRULE
//!   as a `patternedRecurrence` (refused when Graph cannot express it);
//!   update = PATCH with **only the changed fields** (the body is never sent
//!   unless the description changed: sending it would drop a Teams meeting's
//!   join block); delete = DELETE. Scopes: *this* = the occurrence; *all* =
//!   the series master (a moved occurrence moves the series by as much on
//!   the wall clock); *following* = the master's range ends the day before
//!   and a new series starts at the occurrence with the master's properties
//!   (an online meeting asks for a new one with `isOnlineMeeting`), the new
//!   one removed again if the old one cannot be trimmed. Meetings someone
//!   else organizes: edits refused (`NotOrganizer`), deleting declines (the
//!   organizer is told), answers by accept / tentativelyAccept / decline
//!   with `sendResponse` (an occurrence answers for its series).
//! - **Reminders:** `isReminderOn` + `reminderMinutesBeforeStart` per event
//!   feed the push reminders through `remote_events`.
//! - Not in demo mode; nothing runs unless Microsoft sign-in is set up.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use chrono::{DateTime, NaiveDate, Utc};
use chrono_tz::Tz;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use serde_json::{json, Value};
use tokio::sync::Semaphore;

use super::caldav_accounts::edit::{EditError, EventInput};
use super::graph::{self, GraphClient, GraphError, Mapped, RemoteCalendar};
use super::http::{codes, FetchFail};
use super::subscriptions::{now, MAX_EVENTS_PER_USER, MAX_SOURCES_PER_USER};
use crate::db;
use crate::db::calendar::{parse_stored_time, TimeForm};
use crate::db::calendar_series::Scope;
use crate::fetch::oauth::GraphTokenError;
use crate::fetch::FetchService;

pub const REFRESH_MINUTES: i64 = 10;
pub const MAX_PARALLEL: usize = 4;
const MAX_PARALLEL_PER_USER: usize = 2;
pub const MAX_EVENTS_PER_CALENDAR: usize = 20_000;
const MAX_PAGES: usize = 500;
const MAX_MASTER_FETCHES: usize = 50;
/// The window: a year back, two ahead.
const WINDOW_BACK_DAYS: i64 = 365;
const WINDOW_AHEAD_DAYS: i64 = 730;
/// A delta round is started again (window re-anchored) after this long.
const REANCHOR_SECS: i64 = 30 * 24 * 3600;
const FIRST_RETRY_SECS: i64 = 60;
const MAX_RETRY_SECS: i64 = 30 * 60;
const MANUAL_EVERY: Duration = Duration::from_secs(60);
const TICK: Duration = Duration::from_secs(60);
/// Consent missing: no more tries until Calendar is turned on again.
const STOPPED_SECS: i64 = 10 * 365 * 24 * 3600;
/// `sync_token` of a calendar read in full each time.
const FULL_VIEW: &str = "calendarView";

/// Status / error codes of a Graph source (besides `calendar::http::codes`).
pub mod graph_codes {
    /// The account has not granted calendar access (or withdrew it).
    pub const NEEDS_CONSENT: &str = "needs_consent";
    /// A link from Graph pointed elsewhere.
    pub const CROSS_ORIGIN: &str = super::codes::CROSS_ORIGIN;
}

pub mod api_codes {
    pub const UNAVAILABLE: &str = "CALENDAR_MICROSOFT_UNAVAILABLE";
    pub const BUSY: &str = "CALENDAR_MICROSOFT_BUSY";
}

/// Palette colours for calendars without one.
const ROTATION: [&str; 8] = ["blue", "green", "purple", "orange", "teal", "pink", "red", "yellow"];

pub struct GraphAccounts {
    client: GraphClient,
    fetch: Arc<FetchService>,
    pool: Arc<db::pool::DbPoolManager>,
    users: Mutex<HashSet<String>>,
    running: Mutex<HashSet<(String, i64)>>,
    slots: Semaphore,
    manual: Mutex<HashMap<(String, i64), Instant>>,
}

static GLOBAL: OnceLock<Arc<GraphAccounts>> = OnceLock::new();

pub fn global() -> Option<&'static Arc<GraphAccounts>> {
    GLOBAL.get()
}

/// Set up the service (not in demo mode, only with Microsoft sign-in set up)
/// and start the scheduler.
pub async fn init(config: &crate::config::AppConfig, pool: Arc<db::pool::DbPoolManager>, fetch: Option<Arc<FetchService>>) -> Result<(), String> {
    if config.demo.mode {
        return Ok(());
    }
    let Some(fetch) = fetch.filter(|f| f.provider("microsoft").is_some()) else { return Ok(()) };
    let svc = Arc::new(GraphAccounts::new(GraphClient::new(graph::GRAPH_BASE)?, fetch, pool));
    let _ = GLOBAL.set(Arc::clone(&svc));
    svc.start(&config.data_dir).await;
    Ok(())
}

// ---------------------------------------------------------------------------
// Views
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct CalendarView {
    pub id: i64,
    pub name: String,
    pub color: String,
    pub visible: bool,
    pub can_write: bool,
    pub is_primary: bool,
    pub owner: Option<String>,
    pub events: i64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct AccountView {
    pub id: i64,
    pub fetch_account_id: i64,
    pub email: String,
    /// ok | error | pending | needs_consent
    pub status: String,
    pub last_ok_at: Option<i64>,
    pub last_attempt_at: Option<i64>,
    pub error: Option<String>,
    pub error_detail: Option<String>,
    pub refreshing: bool,
    pub calendars: Vec<CalendarView>,
}

// ---------------------------------------------------------------------------
// Database
// ---------------------------------------------------------------------------

fn calendars_of(conn: &Connection, source: i64) -> Result<Vec<CalendarView>, String> {
    let mut st = conn
        .prepare(
            "SELECT c.id, c.name, c.color, c.visible, c.can_write, c.is_primary, c.owner, (SELECT COUNT(*) FROM cal_events e WHERE e.calendar_id = c.id)
             FROM cal_calendars c WHERE c.source_id = ?1 ORDER BY c.is_primary DESC, c.name COLLATE NOCASE, c.id",
        )
        .map_err(|e| e.to_string())?;
    st.query_map([source], |r| {
        Ok(CalendarView {
            id: r.get(0)?,
            name: r.get(1)?,
            color: r.get(2)?,
            visible: r.get::<_, i64>(3)? != 0,
            can_write: r.get::<_, i64>(4)? != 0,
            is_primary: r.get::<_, i64>(5)? != 0,
            owner: r.get(6)?,
            events: r.get(7)?,
        })
    })
    .map_err(|e| e.to_string())?
    .collect::<Result<_, _>>()
    .map_err(|e| e.to_string())
}

const VIEW_SQL: &str = "SELECT id, COALESCE(fetch_account_id, 0), COALESCE(login, ''), status, last_ok_at, last_attempt_at, last_error, last_error_detail
     FROM cal_sources WHERE kind = 'graph'";

fn row_to_view(r: &rusqlite::Row<'_>) -> rusqlite::Result<AccountView> {
    Ok(AccountView {
        id: r.get(0)?,
        fetch_account_id: r.get(1)?,
        email: r.get(2)?,
        status: r.get(3)?,
        last_ok_at: r.get(4)?,
        last_attempt_at: r.get(5)?,
        error: r.get(6)?,
        error_detail: r.get(7)?,
        refreshing: false,
        calendars: Vec::new(),
    })
}

pub fn list(conn: &Connection) -> Result<Vec<AccountView>, String> {
    let mut st = conn.prepare(&format!("{VIEW_SQL} ORDER BY id")).map_err(|e| e.to_string())?;
    let mut out: Vec<AccountView> = st.query_map([], row_to_view).map_err(|e| e.to_string())?.collect::<Result<_, _>>().map_err(|e| e.to_string())?;
    for a in &mut out {
        a.calendars = calendars_of(conn, a.id)?;
    }
    Ok(out)
}

pub fn get(conn: &Connection, id: i64) -> Result<Option<AccountView>, String> {
    let Some(mut a) = conn.query_row(&format!("{VIEW_SQL} AND id = ?1"), [id], row_to_view).optional().map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    a.calendars = calendars_of(conn, id)?;
    Ok(Some(a))
}

pub fn has_sources(conn: &Connection) -> bool {
    conn.query_row("SELECT EXISTS (SELECT 1 FROM cal_sources WHERE kind = 'graph')", [], |r| r.get::<_, i64>(0)).is_ok_and(|n| n != 0)
}

/// The source of a connected account, created (or started again: after
/// consent was given anew) to sync at once.
pub fn ensure_source(conn: &Connection, fetch_account: i64, email: &str) -> Result<i64, String> {
    crate::db::write_atomic(conn, |conn| ensure_source_in(conn, fetch_account, email))
}

fn ensure_source_in(conn: &Connection, fetch_account: i64, email: &str) -> Result<i64, String> {
    let existing: Option<i64> = conn
        .query_row("SELECT id FROM cal_sources WHERE kind = 'graph' AND fetch_account_id = ?1", [fetch_account], |r| r.get(0))
        .optional()
        .map_err(|e| e.to_string())?;
    if let Some(id) = existing {
        conn.execute(
            "UPDATE cal_sources SET status = CASE WHEN status = 'needs_consent' THEN 'pending' ELSE status END, failures = 0,
                    next_sync_at = 0, login = ?2 WHERE id = ?1",
            params![id, email],
        )
        .map_err(|e| e.to_string())?;
        return Ok(id);
    }
    let n: i64 = conn.query_row("SELECT COUNT(*) FROM cal_sources", [], |r| r.get(0)).map_err(|e| e.to_string())?;
    if n >= MAX_SOURCES_PER_USER {
        return Err("limit".into());
    }
    conn.execute(
        "INSERT INTO cal_sources (kind, name, url_enc, host, refresh_minutes, login, fetch_account_id) VALUES ('graph', ?1, x'', 'graph.microsoft.com', ?2, ?1, ?3)",
        params![email, REFRESH_MINUTES, fetch_account],
    )
    .map_err(|e| e.to_string())?;
    Ok(conn.last_insert_rowid())
}

/// Remove a source and what Rave keeps of it (nothing changes at Microsoft).
pub fn delete(conn: &Connection, id: i64) -> Result<bool, String> {
    if get(conn, id)?.is_none() {
        return Ok(false);
    }
    let tx = crate::db::write_tx(conn).map_err(|e| e.to_string())?;
    let cals = "SELECT id FROM cal_calendars WHERE source_id = ?1";
    tx.execute(&format!("DELETE FROM cal_events WHERE calendar_id IN ({cals})"), [id]).map_err(|e| e.to_string())?;
    tx.execute(&format!("DELETE FROM graph_series WHERE calendar_id IN ({cals})"), [id]).map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM cal_calendars WHERE source_id = ?1", [id]).map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM cal_sources WHERE id = ?1", [id]).map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(true)
}

/// The account is removed: its calendar source goes with it.
pub fn delete_for_account(conn: &Connection, fetch_account: i64) -> Result<(), String> {
    let ids: Vec<i64> = conn
        .prepare("SELECT id FROM cal_sources WHERE kind = 'graph' AND fetch_account_id = ?1")
        .and_then(|mut st| st.query_map([fetch_account], |r| r.get(0))?.collect())
        .map_err(|e| e.to_string())?;
    for id in ids {
        delete(conn, id)?;
    }
    Ok(())
}

/// Show or hide a calendar, or change its colour. Returns whether it exists.
pub fn update_calendar(conn: &Connection, source: i64, cal: i64, visible: Option<bool>, color: Option<&str>) -> Result<bool, String> {
    let exists: bool = conn
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM cal_calendars c JOIN cal_sources s ON s.id = c.source_id WHERE c.id = ?2 AND s.id = ?1 AND s.kind = 'graph')",
            params![source, cal],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    if !exists {
        return Ok(false);
    }
    if let Some(color) = color {
        conn.execute("UPDATE cal_calendars SET color = ?2 WHERE id = ?1", params![cal, color]).map_err(|e| e.to_string())?;
    }
    if let Some(v) = visible {
        conn.execute("UPDATE cal_calendars SET visible = ?2 WHERE id = ?1", params![cal, v as i64]).map_err(|e| e.to_string())?;
        if v {
            conn.execute("UPDATE cal_sources SET next_sync_at = 0 WHERE id = ?1 AND status != 'needs_consent'", [source]).map_err(|e| e.to_string())?;
        }
    }
    Ok(true)
}

/// What a sync needs of the source.
#[derive(Debug, Clone)]
struct Row {
    fetch_account: i64,
    failures: i64,
}

fn load(conn: &Connection, id: i64) -> Result<Option<Row>, String> {
    conn.query_row(
        "SELECT COALESCE(fetch_account_id, 0), failures FROM cal_sources WHERE id = ?1 AND kind = 'graph'",
        [id],
        |r| Ok(Row { fetch_account: r.get(0)?, failures: r.get(1)? }),
    )
    .optional()
    .map_err(|e| e.to_string())
}

#[derive(Debug, Clone)]
struct CalRow {
    id: i64,
    remote_id: String,
    visible: bool,
    is_primary: bool,
    delta: Option<String>,
    anchored_at: i64,
}

fn cal_rows(conn: &Connection, source: i64) -> Result<Vec<CalRow>, String> {
    let mut st = conn
        .prepare("SELECT id, remote_id, visible, is_primary, sync_token, expanded_at FROM cal_calendars WHERE source_id = ?1 ORDER BY id")
        .map_err(|e| e.to_string())?;
    st.query_map([source], |r| {
        Ok(CalRow {
            id: r.get(0)?,
            remote_id: r.get(1)?,
            visible: r.get::<_, i64>(2)? != 0,
            is_primary: r.get::<_, i64>(3)? != 0,
            delta: r.get(4)?,
            anchored_at: r.get(5)?,
        })
    })
    .map_err(|e| e.to_string())?
    .collect::<Result<_, _>>()
    .map_err(|e| e.to_string())
}

/// Follow Graph's calendar list: new ones added (shown), gone ones removed
/// with their events, names, write access, default and owner updated (the
/// user's colour stays).
fn apply_listing(conn: &Connection, source: i64, listed: &[RemoteCalendar]) -> Result<(), String> {
    let stored = cal_rows(conn, source)?;
    let tx = crate::db::write_tx(conn).map_err(|e| e.to_string())?;
    let listed_ids: HashSet<&str> = listed.iter().map(|c| c.id.as_str()).collect();
    for row in stored.iter().filter(|r| !listed_ids.contains(r.remote_id.as_str())) {
        tx.execute("DELETE FROM cal_events WHERE calendar_id = ?1", [row.id]).map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM graph_series WHERE calendar_id = ?1", [row.id]).map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM cal_calendars WHERE id = ?1", [row.id]).map_err(|e| e.to_string())?;
    }
    for (i, c) in listed.iter().enumerate() {
        let color = c.hex_color.as_deref().map(super::store::nearest_color).unwrap_or(ROTATION[i % ROTATION.len()]);
        tx.execute(
            "INSERT INTO cal_calendars (source_id, remote_id, name, color, visible, writable, can_write, remote_color, is_primary, owner)
             VALUES (?1, ?2, ?3, ?4, 1, ?5, ?5, ?6, ?7, ?8)
             ON CONFLICT (source_id, remote_id) DO UPDATE SET name = excluded.name, writable = excluded.writable, can_write = excluded.can_write,
                 remote_color = excluded.remote_color, is_primary = excluded.is_primary, owner = excluded.owner",
            params![source, c.id, c.name, color, c.can_edit as i64, c.hex_color, c.is_default as i64, c.owner],
        )
        .map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())
}

/// What one calendar's round brings, stored at once.
#[derive(Debug, Default)]
struct Batch {
    /// Everything stored before goes (a new round or a full read).
    full: bool,
    upserts: Vec<Mapped>,
    removed: Vec<String>,
    /// (master id, rule, JSON) of series masters seen or fetched.
    masters: Vec<(String, Option<String>, String)>,
    /// The new delta link (or [`FULL_VIEW`]).
    delta: Option<String>,
    /// When the window was anchored (kept on an incremental round).
    anchored_at: i64,
}

fn insert_event(tx: &Connection, cal: i64, m: &Mapped) -> Result<(), String> {
    tx.prepare_cached(
        "INSERT OR REPLACE INTO cal_events (calendar_id, event_id, ical_uid, summary, description, location, start_time, end_time, all_day,
             status, organizer, attendees, meeting_url, recurrence_id, rrule, graph_id, series_master_id, event_type, guest_copy, my_response,
             reminders, html_link)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22)",
    )
    .and_then(|mut st| {
        st.execute(params![
            cal,
            m.key,
            m.ical_uid,
            m.summary,
            m.description,
            m.location,
            m.start,
            m.end,
            m.all_day as i64,
            m.status,
            m.organizer,
            serde_json::to_string(&m.attendees).unwrap_or_else(|_| "[]".into()),
            m.meeting_url,
            m.recurrence_id,
            m.rrule,
            m.graph_id,
            m.series_master_id,
            m.event_type,
            m.guest_copy as i64,
            m.my_response,
            m.reminders,
            m.html_link,
        ])
    })
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn store_batch(conn: &Connection, cal: i64, b: &Batch, now: i64) -> Result<(), String> {
    let tx = crate::db::write_tx(conn).map_err(|e| e.to_string())?;
    if b.full {
        tx.execute("DELETE FROM cal_events WHERE calendar_id = ?1", [cal]).map_err(|e| e.to_string())?;
    }
    for (id, rule, data) in &b.masters {
        tx.execute(
            "INSERT OR REPLACE INTO graph_series (calendar_id, master_id, rule, data, fetched_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![cal, id, rule, data, now],
        )
        .map_err(|e| e.to_string())?;
        // The series' rule may have changed: its occurrences show the new one.
        tx.execute("UPDATE cal_events SET rrule = ?3 WHERE calendar_id = ?1 AND series_master_id = ?2", params![cal, id, rule])
            .map_err(|e| e.to_string())?;
    }
    for id in &b.removed {
        tx.execute("DELETE FROM cal_events WHERE calendar_id = ?1 AND (graph_id = ?2 OR series_master_id = ?2)", params![cal, id])
            .map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM graph_series WHERE calendar_id = ?1 AND master_id = ?2", params![cal, id]).map_err(|e| e.to_string())?;
    }
    for m in &b.upserts {
        insert_event(&tx, cal, m)?;
    }
    let n: i64 = tx.query_row("SELECT COUNT(*) FROM cal_events WHERE calendar_id = ?1", [cal], |r| r.get(0)).map_err(|e| e.to_string())?;
    if n as usize > MAX_EVENTS_PER_CALENDAR {
        return Err(codes::TOO_MANY_EVENTS.to_string());
    }
    let total: i64 = tx.query_row("SELECT COUNT(*) FROM cal_events", [], |r| r.get(0)).map_err(|e| e.to_string())?;
    if total > MAX_EVENTS_PER_USER {
        return Err(codes::TOO_MANY_EVENTS.to_string());
    }
    tx.execute("UPDATE cal_calendars SET sync_token = ?2, expanded_at = ?3 WHERE id = ?1", params![cal, b.delta, b.anchored_at])
        .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())
}

fn stored_masters(conn: &Connection, cal: i64, ids: &[String]) -> Result<HashMap<String, (Option<String>, Value)>, String> {
    let mut out = HashMap::new();
    let mut st = conn.prepare_cached("SELECT rule, data FROM graph_series WHERE calendar_id = ?1 AND master_id = ?2").map_err(|e| e.to_string())?;
    for id in ids {
        if let Some((rule, data)) = st
            .query_row(params![cal, id], |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, String>(1)?)))
            .optional()
            .map_err(|e| e.to_string())?
        {
            out.insert(id.clone(), (rule, serde_json::from_str(&data).unwrap_or(Value::Null)));
        }
    }
    Ok(out)
}

fn next_ok(now: i64) -> i64 {
    use rand::Rng;
    let secs = REFRESH_MINUTES * 60;
    now + secs + rand::rng().random_range(-secs / 10..=secs / 10)
}

/// When to try again after the `failures`-th failure in a row.
fn next_after_failure(now: i64, failures: i64, fail: &FetchFail) -> i64 {
    let mut delay = FIRST_RETRY_SECS.saturating_mul(1i64 << (failures - 1).clamp(0, 20)).min(MAX_RETRY_SECS);
    if let Some(after) = fail.retry_after {
        delay = delay.max((after as i64).clamp(1, 24 * 3600));
    }
    now + delay
}

fn record_ok(conn: &Connection, id: i64, now: i64) -> Result<(), String> {
    conn.execute(
        "UPDATE cal_sources SET status = 'ok', last_ok_at = ?2, last_attempt_at = ?2, failures = 0, last_error = NULL,
                last_error_detail = NULL, next_sync_at = ?3 WHERE id = ?1",
        params![id, now, next_ok(now)],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn record_failure(conn: &Connection, id: i64, now: i64, failures: i64, fail: &FetchFail) -> Result<(), String> {
    let failures = failures + 1;
    let (status, next) = if fail.code == graph_codes::NEEDS_CONSENT {
        ("needs_consent", now + STOPPED_SECS)
    } else {
        ("error", next_after_failure(now, failures, fail))
    };
    conn.execute(
        "UPDATE cal_sources SET status = ?2, last_attempt_at = ?3, failures = ?4, last_error = ?5, last_error_detail = ?6, next_sync_at = ?7
         WHERE id = ?1",
        params![id, status, now, failures, fail.code, fail.detail, next],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// A Graph failure as a stored code.
fn fail_of(e: &GraphError) -> FetchFail {
    match e {
        GraphError::Auth => FetchFail::new(codes::AUTH),
        GraphError::Gone => FetchFail::new(codes::HTTP_STATUS).detail("410"),
        GraphError::RateLimited(after) => FetchFail { code: codes::RATE_LIMITED, detail: None, retry_after: *after },
        GraphError::NotFound => FetchFail::new(codes::NOT_FOUND),
        GraphError::Forbidden(c) => FetchFail::new(codes::DENIED).detail(c.clone()),
        GraphError::BadRequest(m) => FetchFail::new(codes::HTTP_STATUS).detail(m.clone()),
        GraphError::Origin => FetchFail::new(graph_codes::CROSS_ORIGIN),
        GraphError::TooLarge => FetchFail::new(codes::TOO_LARGE),
        GraphError::Transient(m) => FetchFail::new(codes::CONNECT).detail(m.clone()),
    }
}

// ---------------------------------------------------------------------------
// Service: scheduling and sync
// ---------------------------------------------------------------------------

impl GraphAccounts {
    pub fn new(client: GraphClient, fetch: Arc<FetchService>, pool: Arc<db::pool::DbPoolManager>) -> Self {
        GraphAccounts {
            client,
            fetch,
            pool,
            users: Mutex::default(),
            running: Mutex::default(),
            slots: Semaphore::new(MAX_PARALLEL),
            manual: Mutex::default(),
        }
    }

    pub fn is_refreshing(&self, user: &str, id: i64) -> bool {
        self.running.lock().unwrap().contains(&(user.to_string(), id))
    }

    async fn start(self: &Arc<Self>, data_dir: &str) {
        for user in db::pool::users_with_db(data_dir) {
            if db::pool::with_user_db(&self.pool, &user, |c| Ok(has_sources(c))).await.unwrap_or(false) {
                self.users.lock().unwrap().insert(user);
            }
        }
        let this = Arc::clone(self);
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(TICK);
            loop {
                interval.tick().await;
                this.supervise().await;
            }
        });
    }

    /// Calendar turned on for a Microsoft account (after the sign-in that
    /// granted Graph access): its source, synced at once.
    pub async fn connect(self: &Arc<Self>, user: &str, fetch_account: i64, email: &str) -> Result<i64, String> {
        self.fetch.tokens.forget_graph(user, fetch_account);
        let email = email.to_string();
        let id = db::pool::with_user_db(&self.pool, user, move |c| ensure_source(c, fetch_account, &email)).await?;
        self.user_changed(user).await;
        Ok(id)
    }

    /// The user's sources changed: watch them and run what is due now.
    pub async fn user_changed(self: &Arc<Self>, user: &str) {
        self.users.lock().unwrap().insert(user.to_string());
        self.supervise_user(user).await;
    }

    async fn supervise(self: &Arc<Self>) {
        let users: Vec<String> = self.users.lock().unwrap().iter().cloned().collect();
        for user in users {
            self.supervise_user(&user).await;
        }
        let cutoff = Instant::now() - MANUAL_EVERY;
        self.manual.lock().unwrap().retain(|_, at| *at > cutoff);
    }

    async fn supervise_user(self: &Arc<Self>, user: &str) {
        let now = now();
        let due = db::pool::with_user_db(&self.pool, user, move |c| {
            if !has_sources(c) {
                return Ok(None);
            }
            let mut st = c
                .prepare("SELECT id FROM cal_sources WHERE kind = 'graph' AND next_sync_at <= ?1 ORDER BY next_sync_at LIMIT 20")
                .map_err(|e| e.to_string())?;
            let ids = st.query_map([now], |r| r.get::<_, i64>(0)).map_err(|e| e.to_string())?.collect::<Result<Vec<i64>, _>>();
            ids.map(Some).map_err(|e| e.to_string())
        })
        .await;
        let due = match due {
            Ok(Some(ids)) => ids,
            Ok(None) | Err(_) => {
                self.users.lock().unwrap().remove(user);
                return;
            }
        };
        for id in due {
            let running_for_user = self.running.lock().unwrap().iter().filter(|(u, _)| u == user).count();
            if running_for_user >= MAX_PARALLEL_PER_USER {
                break;
            }
            if !self.claim(user, id) {
                continue;
            }
            let this = Arc::clone(self);
            let user = user.to_string();
            tokio::spawn(async move {
                let _permit = this.slots.acquire().await;
                if let Err(e) = this.sync_claimed(&user, id).await {
                    tracing::debug!(source = id, error = %e, "Microsoft calendar not synced");
                }
                this.release(&user, id);
            });
        }
    }

    fn claim(&self, user: &str, id: i64) -> bool {
        self.running.lock().unwrap().insert((user.to_string(), id))
    }

    fn release(&self, user: &str, id: i64) {
        self.running.lock().unwrap().remove(&(user.to_string(), id));
    }

    /// "Sync now": at once, at most once a minute. `Err`: busy.
    pub async fn refresh_now(self: &Arc<Self>, user: &str, id: i64) -> Result<Result<(), String>, ()> {
        {
            let mut manual = self.manual.lock().unwrap();
            let key = (user.to_string(), id);
            if manual.get(&key).is_some_and(|at| at.elapsed() < MANUAL_EVERY) || !self.claim(user, id) {
                return Err(());
            }
            manual.insert(key, Instant::now());
        }
        let _permit = self.slots.acquire().await;
        let r = self.sync_claimed(user, id).await;
        self.release(user, id);
        Ok(r)
    }

    /// After a write: sync now if nothing else is, else as soon as possible.
    async fn sync_after_write(&self, user: &str, source: i64) {
        if self.claim(user, source) {
            let _ = self.sync_claimed(user, source).await;
            self.release(user, source);
        } else {
            let _ = db::pool::with_user_db(&self.pool, user, move |c| {
                c.execute("UPDATE cal_sources SET next_sync_at = 0 WHERE id = ?1", [source]).map_err(|e| e.to_string())
            })
            .await;
        }
    }

    async fn failed(&self, user: &str, id: i64, failures: i64, fail: &FetchFail) {
        let fail = fail.clone();
        let now = now();
        let _ = db::pool::with_user_db(&self.pool, user, move |c| record_failure(c, id, now, failures, &fail)).await;
    }

    /// A Graph token for the source's account; a failure is recorded on the source.
    async fn token(&self, user: &str, id: i64, row: &Row) -> Result<String, FetchFail> {
        match self.fetch.graph_access_token(user, row.fetch_account).await {
            Ok(t) => Ok(t),
            Err(e) => {
                let fail = match e {
                    GraphTokenError::NeedsConsent(d) => FetchFail::new(graph_codes::NEEDS_CONSENT).detail(d),
                    GraphTokenError::Unavailable(d) => FetchFail::new(codes::CONNECT).detail(d),
                    GraphTokenError::NotSetUp => FetchFail::new(graph_codes::NEEDS_CONSENT).detail("not set up"),
                };
                self.failed(user, id, row.failures, &fail).await;
                Err(fail)
            }
        }
    }

    /// Sync one source (claimed by the caller).
    pub(crate) async fn sync_claimed(&self, user: &str, id: i64) -> Result<(), String> {
        let Some(row) = db::pool::with_user_db(&self.pool, user, move |c| load(c, id)).await? else {
            return Err("gone".into());
        };
        let token = self.token(user, id, &row).await.map_err(|f| f.to_string())?;
        match self.sync_with(user, id, &token).await {
            Ok(()) => {
                let now = now();
                db::pool::with_user_db(&self.pool, user, move |c| record_ok(c, id, now)).await
            }
            Err(fail) => {
                if fail.code == codes::AUTH {
                    // A token Graph no longer takes: renew it next time.
                    self.fetch.tokens.forget_graph(user, row.fetch_account);
                }
                self.failed(user, id, row.failures, &fail).await;
                Err(fail.to_string())
            }
        }
    }

    async fn sync_with(&self, user: &str, id: i64, token: &str) -> Result<(), FetchFail> {
        let internal = |e: String| FetchFail::new(codes::HTTP_STATUS).detail(e);
        let listed = self.client.list_calendars(token).await.map_err(|e| fail_of(&e))?;
        db::pool::with_user_db(&self.pool, user, move |c| apply_listing(c, id, &listed)).await.map_err(internal)?;
        let cals = db::pool::with_user_db(&self.pool, user, move |c| cal_rows(c, id)).await.map_err(internal)?;
        for cal in cals.into_iter().filter(|c| c.visible) {
            let batch = self.sync_calendar(user, token, &cal).await.map_err(|e| fail_of(&e))?;
            let now = now();
            let cal_id = cal.id;
            db::pool::with_user_db(&self.pool, user, move |c| store_batch(c, cal_id, &batch, now)).await.map_err(|e| {
                if e == codes::TOO_MANY_EVENTS { FetchFail::new(codes::TOO_MANY_EVENTS) } else { internal(e) }
            })?;
        }
        Ok(())
    }

    /// Every item of a round or listing from `url` on: (items, delta link).
    async fn read_all(&self, token: &str, mut url: url::Url) -> Result<(Vec<Value>, Option<String>), GraphError> {
        let mut items = Vec::new();
        for _ in 0..MAX_PAGES {
            let page = self.client.page(token, url).await?;
            items.extend(page.items);
            if items.len() > MAX_EVENTS_PER_CALENDAR * 2 {
                return Err(GraphError::TooLarge);
            }
            match (page.next, page.delta) {
                (Some(next), _) => url = self.client.pinned(&next)?,
                (None, Some(delta)) => {
                    self.client.pinned(&delta)?;
                    return Ok((items, Some(delta)));
                }
                (None, None) => return Ok((items, None)),
            }
        }
        Err(GraphError::TooLarge)
    }

    /// What changed in one calendar, read and mapped (not stored yet).
    async fn sync_calendar(&self, user: &str, token: &str, cal: &CalRow) -> Result<Batch, GraphError> {
        let now = now();
        let anchor = DateTime::from_timestamp(now, 0).unwrap_or_default();
        let (start, end) = (anchor - chrono::Duration::days(WINDOW_BACK_DAYS), anchor + chrono::Duration::days(WINDOW_AHEAD_DAYS));
        let stale = now - cal.anchored_at > REANCHOR_SECS;
        let full_view = cal.delta.as_deref() == Some(FULL_VIEW);
        let incremental = !full_view && !stale && cal.delta.is_some();
        let (items, delta, full, anchored_at) = if full_view {
            let (items, _) = self.read_all(token, self.client.view_url(&cal.remote_id, start, end)).await?;
            (items, Some(FULL_VIEW.to_string()), true, now)
        } else {
            let first = if incremental {
                self.client.pinned(cal.delta.as_deref().unwrap_or_default())
            } else {
                Ok(self.client.delta_url((!cal.is_primary).then_some(cal.remote_id.as_str()), start, end))
            };
            match async { self.read_all(token, first?).await }.await {
                Ok((items, delta)) => (items, delta, !incremental, if incremental { cal.anchored_at } else { now }),
                // The round is no longer known: a new one.
                Err(GraphError::Gone) if incremental => {
                    let (items, delta) = self.read_all(token, self.client.delta_url((!cal.is_primary).then_some(cal.remote_id.as_str()), start, end)).await?;
                    (items, delta, true, now)
                }
                // No delta for this calendar: read it in full from now on.
                Err(GraphError::BadRequest(_) | GraphError::NotFound) if !incremental && !cal.is_primary => {
                    let (items, _) = self.read_all(token, self.client.view_url(&cal.remote_id, start, end)).await?;
                    (items, Some(FULL_VIEW.to_string()), true, now)
                }
                Err(e) => return Err(e),
            }
        };
        let mut batch = Batch { full, delta, anchored_at, ..Batch::default() };
        self.map_items(user, token, cal.id, items, &mut batch).await?;
        Ok(batch)
    }

    /// Items of a round into the batch: removals, masters (kept), events
    /// (occurrences completed from their master).
    async fn map_items(&self, user: &str, token: &str, cal: i64, items: Vec<Value>, batch: &mut Batch) -> Result<(), GraphError> {
        let mut masters: HashMap<String, (Option<String>, Value)> = HashMap::new();
        let mut events = Vec::new();
        for item in items {
            let Some(id) = item.get("id").and_then(Value::as_str).map(str::to_string) else { continue };
            if item.get("@removed").is_some() {
                batch.removed.push(id);
            } else if item.get("type").and_then(Value::as_str) == Some("seriesMaster") {
                let rule = item.get("recurrence").and_then(graph::recurrence_to_rule);
                masters.insert(id, (rule, item));
            } else {
                events.push(item);
            }
        }
        let wanted: Vec<String> = events
            .iter()
            .filter_map(|e| e.get("seriesMasterId").and_then(Value::as_str))
            .filter(|m| !masters.contains_key(*m))
            .map(str::to_string)
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        let known = {
            let w = wanted.clone();
            db::pool::with_user_db(&self.pool, user, move |c| stored_masters(c, cal, &w)).await.map_err(GraphError::Transient)?
        };
        let mut fetched = 0;
        for id in wanted {
            if let Some(m) = known.get(&id) {
                masters.insert(id, m.clone());
                continue;
            }
            if fetched >= MAX_MASTER_FETCHES {
                continue;
            }
            fetched += 1;
            if let Some(m) = self.client.get_event(token, &id).await? {
                let rule = m.get("recurrence").and_then(graph::recurrence_to_rule);
                batch.masters.push((id.clone(), rule.clone(), m.to_string()));
                masters.insert(id, (rule, m));
            }
        }
        for (id, (rule, data)) in &masters {
            if !known.contains_key(id) && !batch.masters.iter().any(|(m, _, _)| m == id) {
                batch.masters.push((id.clone(), rule.clone(), data.to_string()));
            }
        }
        for e in events {
            let master = e.get("seriesMasterId").and_then(Value::as_str).and_then(|m| masters.get(m));
            let merged = graph::inherit(&e, master.map(|(_, v)| v));
            if let Some(m) = graph::map_event(&merged, master.and_then(|(r, _)| r.as_deref())) {
                batch.upserts.push(m);
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Writes
// ---------------------------------------------------------------------------

/// Start and end of an event.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Times {
    /// First day, day after the last.
    Dates(NaiveDate, NaiveDate),
    Timed(DateTime<Utc>, DateTime<Utc>),
}

fn day(v: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(v.get(..10)?, "%Y-%m-%d").ok()
}

fn instant(v: &str, zone: Tz) -> Option<DateTime<Utc>> {
    if let Ok(dt) = DateTime::parse_from_rfc3339(v.trim()) {
        return Some(dt.with_timezone(&Utc));
    }
    match parse_stored_time(v)? {
        (t, TimeForm::Utc) => Some(t.and_utc()),
        (t, _) => super::tz::to_utc(zone, t),
    }
}

impl Times {
    fn of_form(input: &EventInput) -> Option<Times> {
        if input.all_day {
            let s = day(&input.start)?;
            let e = day(&input.end)?.succ_opt()?;
            return Some(Times::Dates(s, e.max(s.succ_opt()?)));
        }
        let s = instant(&input.start, input.zone)?;
        Some(Times::Timed(s, instant(&input.end, input.zone)?.max(s)))
    }

    fn of_stored(start: &str, end: &str, all_day: bool) -> Option<Times> {
        if all_day {
            let s = day(start)?;
            return Some(Times::Dates(s, day(end).unwrap_or(s).max(s.succ_opt()?)));
        }
        let s = instant(start, chrono_tz::UTC)?;
        Some(Times::Timed(s, instant(end, chrono_tz::UTC).unwrap_or(s).max(s)))
    }

    /// `start`, `end` and `isAllDay` as Graph takes them.
    fn json(self, zone: Tz, windows: Option<&str>) -> Value {
        match self {
            Times::Dates(a, b) => json!({ "start": graph::date_json(a, windows), "end": graph::date_json(b, windows), "isAllDay": true }),
            Times::Timed(a, b) => json!({ "start": graph::time_json(a, zone, windows), "end": graph::time_json(b, zone, windows), "isAllDay": false }),
        }
    }

    /// The first day in `zone`.
    fn first_day(self, zone: Tz) -> NaiveDate {
        match self {
            Times::Dates(a, _) => a,
            Times::Timed(a, _) => a.with_timezone(&zone).date_naive(),
        }
    }
}

/// The event as the user saw it.
#[derive(Debug, Clone)]
struct Shown {
    cal: i64,
    source: i64,
    calendar_remote: String,
    writable: bool,
    graph_id: String,
    series_master: Option<String>,
    event_type: String,
    guest_copy: bool,
    recurrence_id: Option<String>,
    summary: String,
    description: String,
    location: String,
    start: String,
    end: String,
    all_day: bool,
    attendees: Vec<String>,
    rule: Option<String>,
    reminders: Option<String>,
}

fn load_shown(conn: &Connection, cal: i64, event: &str) -> Result<Option<Shown>, String> {
    conn.query_row(
        "SELECT c.source_id, c.remote_id, c.writable, e.graph_id, e.series_master_id, e.event_type, e.guest_copy, e.recurrence_id,
                e.summary, e.description, e.location, e.start_time, e.end_time, e.all_day, e.attendees, e.rrule, e.reminders
         FROM cal_events e JOIN cal_calendars c ON c.id = e.calendar_id JOIN cal_sources s ON s.id = c.source_id
         WHERE e.calendar_id = ?1 AND e.event_id = ?2 AND s.kind = 'graph'",
        params![cal, event],
        |r| {
            Ok(Shown {
                cal,
                source: r.get(0)?,
                calendar_remote: r.get(1)?,
                writable: r.get::<_, i64>(2)? != 0,
                graph_id: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                series_master: r.get(4)?,
                event_type: r.get::<_, Option<String>>(5)?.unwrap_or_default(),
                guest_copy: r.get::<_, i64>(6)? != 0,
                recurrence_id: r.get(7)?,
                summary: r.get(8)?,
                description: r.get(9)?,
                location: r.get(10)?,
                start: r.get(11)?,
                end: r.get(12)?,
                all_day: r.get::<_, i64>(13)? != 0,
                attendees: serde_json::from_str(&r.get::<_, String>(14)?).unwrap_or_default(),
                rule: r.get(15)?,
                reminders: r.get(16)?,
            })
        },
    )
    .optional()
    .map_err(|e| e.to_string())
}

fn addresses(list: &[String]) -> Vec<String> {
    let mut v: Vec<String> = list.iter().map(|a| a.trim().to_lowercase()).filter(|a| a.contains('@')).collect();
    v.sort();
    v.dedup();
    v
}

fn attendees_json(list: &[String]) -> Value {
    Value::Array(addresses(list).into_iter().map(|a| json!({ "emailAddress": { "address": a }, "type": "required" })).collect())
}

/// What the user changed, against what they were shown.
#[derive(Debug, Clone, Default, PartialEq)]
struct Change {
    summary: Option<String>,
    description: Option<String>,
    location: Option<String>,
    times: Option<Times>,
    /// `Some("")`: the repetition ends.
    rule: Option<String>,
    attendees: Option<Vec<String>>,
    reminder: Option<i64>,
}

fn change_of(input: &EventInput, shown: &Shown) -> Change {
    let differs = |a: &str, b: &str| a.trim() != b.trim();
    let mut c = Change::default();
    if differs(&input.title, &shown.summary) {
        c.summary = Some(input.title.trim().to_string());
    }
    if differs(&input.description, &shown.description) {
        c.description = Some(input.description.trim().to_string());
    }
    if differs(&input.location, &shown.location) {
        c.location = Some(input.location.trim().to_string());
    }
    let asked = Times::of_form(input);
    if asked.is_some() && asked != Times::of_stored(&shown.start, &shown.end, shown.all_day) {
        c.times = asked;
    }
    if let Some(r) = &input.rule {
        let same = match shown.rule.as_deref() {
            Some(cur) => !r.is_empty() && crate::db::calendar_series::same_rule(cur, r),
            None => r.is_empty(),
        };
        if !same {
            c.rule = Some(r.clone());
        }
    }
    if addresses(&input.attendees) != addresses(&shown.attendees) {
        c.attendees = Some(addresses(&input.attendees));
    }
    let current = shown.reminders.as_deref().and_then(|j| serde_json::from_str::<Vec<i64>>(j).ok()).and_then(|v| v.first().copied());
    c.reminder = input.reminder_minutes.filter(|m| (0..=40_320).contains(m) && Some(*m) != current);
    c
}

/// The fields of a change that are not times or the rule, as Graph takes
/// them: only what changed (the body only when the description did).
fn plain_fields(c: &Change) -> serde_json::Map<String, Value> {
    let mut m = serde_json::Map::new();
    if let Some(s) = &c.summary {
        m.insert("subject".into(), json!(s));
    }
    if let Some(d) = &c.description {
        m.insert("body".into(), json!({ "contentType": "text", "content": d }));
    }
    if let Some(l) = &c.location {
        m.insert("location".into(), json!({ "displayName": l }));
    }
    if let Some(a) = &c.attendees {
        m.insert("attendees".into(), attendees_json(a));
    }
    if let Some(r) = c.reminder {
        m.insert("isReminderOn".into(), json!(true));
        m.insert("reminderMinutesBeforeStart".into(), json!(r));
    }
    m
}

fn graph_edit_error(e: GraphError) -> EditError {
    match e {
        GraphError::NotFound => EditError::NotFound,
        GraphError::BadRequest(m) => EditError::Invalid(format!("Outlook refused the change: {m}")),
        GraphError::Forbidden(c) if c.eq_ignore_ascii_case("ErrorAccessDenied") => EditError::ReadOnly,
        other => EditError::Server(fail_of(&other)),
    }
}

/// The master's start in `zone`, and a recurrence copy with its range
/// starting on `day` (and a single weekly day moved along).
fn moved_recurrence(rec: &Value, old_day: NaiveDate, new_day: NaiveDate) -> Value {
    let mut r = rec.clone();
    if let Some(range) = r.get_mut("range").and_then(Value::as_object_mut) {
        range.insert("startDate".into(), json!(new_day.to_string()));
    }
    if r.pointer("/pattern/type").and_then(Value::as_str) == Some("weekly")
        && let Some(days) = r.pointer_mut("/pattern/daysOfWeek").and_then(Value::as_array_mut)
        && days.len() == 1
        && days[0].as_str().is_some_and(|d| d.eq_ignore_ascii_case(graph::weekday_name(old_day)))
    {
        days[0] = json!(graph::weekday_name(new_day));
    }
    // Monthly / yearly on a fixed day follow the day.
    if let Some(p) = r.get_mut("pattern").and_then(Value::as_object_mut)
        && matches!(p.get("type").and_then(Value::as_str), Some("absoluteMonthly" | "absoluteYearly"))
    {
        use chrono::Datelike;
        p.insert("dayOfMonth".into(), json!(new_day.day()));
        if p.get("type").and_then(Value::as_str) == Some("absoluteYearly") {
            p.insert("month".into(), json!(new_day.month()));
        }
    }
    r
}

/// Properties of a series master safe to copy into a new series ("this and following").
const COPIED: [&str; 12] = [
    "subject",
    "body",
    "location",
    "categories",
    "importance",
    "sensitivity",
    "showAs",
    "isReminderOn",
    "reminderMinutesBeforeStart",
    "responseRequested",
    "allowNewTimeProposals",
    "hideAttendees",
];

fn copy_of_master(master: &Value) -> serde_json::Map<String, Value> {
    let mut m = serde_json::Map::new();
    for k in COPIED {
        if let Some(v) = master.get(k).filter(|v| !v.is_null()) {
            m.insert(k.into(), v.clone());
        }
    }
    if let Some(Value::Array(a)) = master.get("attendees") {
        let list: Vec<Value> = a
            .iter()
            .filter_map(|x| {
                let addr = x.pointer("/emailAddress/address")?;
                Some(json!({ "emailAddress": { "address": addr, "name": x.pointer("/emailAddress/name").cloned().unwrap_or(Value::Null) },
                             "type": x.get("type").cloned().unwrap_or(json!("required")) }))
            })
            .collect();
        m.insert("attendees".into(), Value::Array(list));
    }
    // A Teams (or other online) meeting: the new series asks for its own.
    if master.get("isOnlineMeeting").and_then(Value::as_bool) == Some(true) {
        m.insert("isOnlineMeeting".into(), json!(true));
        if let Some(p) = master.get("onlineMeetingProvider").filter(|p| p.as_str().is_some_and(|s| s != "unknown")) {
            m.insert("onlineMeetingProvider".into(), p.clone());
        }
    }
    m
}

impl GraphAccounts {
    fn windows_zone(zone: Tz) -> Option<&'static str> {
        use chrono::Datelike;
        super::tz::windows_zone(zone, Utc::now().year())
    }

    async fn write_token(&self, user: &str, source: i64) -> Result<String, EditError> {
        let row = db::pool::with_user_db(&self.pool, user, move |c| load(c, source)).await.map_err(EditError::Internal)?.ok_or(EditError::NotFound)?;
        self.token(user, source, &row).await.map_err(EditError::Server)
    }

    /// The writable Graph event an id names, and a token.
    async fn locate(&self, user: &str, id: &str) -> Result<(Shown, String), EditError> {
        let (cal, event) = super::store::parse_cal_id(id).ok_or(EditError::NotFound)?;
        let event = event.to_string();
        let shown = db::pool::with_user_db(&self.pool, user, move |c| load_shown(c, cal, &event)).await.map_err(EditError::Internal)?.ok_or(EditError::NotFound)?;
        if !shown.writable {
            return Err(EditError::ReadOnly);
        }
        let token = self.write_token(user, shown.source).await?;
        Ok((shown, token))
    }

    /// Store an event Graph answered a write with, and return its Rave id.
    async fn keep(&self, user: &str, cal: i64, v: &Value) -> Option<String> {
        let rule = v.get("recurrence").and_then(graph::recurrence_to_rule);
        let m = graph::map_event(v, rule.as_deref())?;
        let id = format!("cal:{cal}:{}", m.key);
        db::pool::with_user_db(&self.pool, user, move |c| insert_event(c, cal, &m)).await.ok()?;
        Some(id)
    }

    /// Create an event in a Graph calendar. Returns its Rave id (`None` for a
    /// series: its occurrences come with the sync that follows).
    pub async fn create_event(&self, user: &str, calendar: i64, input: &EventInput) -> Result<Option<String>, EditError> {
        let found = db::pool::with_user_db(&self.pool, user, move |c| {
            c.query_row(
                "SELECT c.source_id, c.remote_id, c.writable FROM cal_calendars c JOIN cal_sources s ON s.id = c.source_id WHERE c.id = ?1 AND s.kind = 'graph'",
                [calendar],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)? != 0)),
            )
            .optional()
            .map_err(|e| e.to_string())
        })
        .await
        .map_err(EditError::Internal)?
        .ok_or(EditError::NotFound)?;
        let (source, remote, writable) = found;
        if !writable {
            return Err(EditError::ReadOnly);
        }
        let body = new_event_body(input)?;
        let token = self.write_token(user, source).await?;
        let created = self.client.create_event(&token, &remote, &body).await.map_err(graph_edit_error)?;
        let id = if created.get("type").and_then(Value::as_str) == Some("seriesMaster") { None } else { self.keep(user, calendar, &created).await };
        self.sync_after_write(user, source).await;
        Ok(id)
    }

    /// Change a Graph event; for an occurrence of a series, `scope` says which.
    pub async fn update_event(&self, user: &str, id: &str, input: &EventInput, scope: Scope) -> Result<Option<String>, EditError> {
        let (shown, token) = self.locate(user, id).await?;
        if shown.guest_copy {
            return Err(EditError::NotOrganizer);
        }
        let change = change_of(input, &shown);
        if change == Change::default() {
            return Ok(Some(id.to_string()));
        }
        let zone = input.zone;
        let windows = Self::windows_zone(zone);
        let in_series = shown.series_master.is_some();
        let scope = if in_series { scope } else { Scope::This };
        let r = match scope {
            Scope::This => {
                let mut body = plain_fields(&change);
                if let Some(t) = change.times {
                    body.extend(t.json(zone, windows).as_object().cloned().unwrap_or_default());
                }
                // A single event may start (or stop) repeating.
                if !in_series && let Some(rule) = &change.rule {
                    let t = change.times.or_else(|| Times::of_stored(&shown.start, &shown.end, shown.all_day)).ok_or_else(|| EditError::Invalid("Unreadable time".into()))?;
                    body.insert("recurrence".into(), recurrence_for(rule, t, zone, windows)?);
                    if !body.contains_key("start") {
                        body.extend(t.json(zone, windows).as_object().cloned().unwrap_or_default());
                    }
                }
                if body.is_empty() {
                    return Ok(Some(id.to_string()));
                }
                let v = self.client.patch_event(&token, &shown.graph_id, &Value::Object(body)).await.map_err(graph_edit_error)?;
                Ok(if v.get("type").and_then(Value::as_str) == Some("seriesMaster") { None } else { self.keep(user, shown.cal, &v).await })
            }
            Scope::All => self.update_all(&token, &shown, &change, zone, windows).await.map(|_| None),
            Scope::Following => self.update_following(user, &token, &shown, &change, zone, windows).await.map(|_| None),
        };
        self.sync_after_write(user, shown.source).await;
        r
    }

    async fn master(&self, token: &str, shown: &Shown) -> Result<Value, EditError> {
        let id = shown.series_master.as_deref().ok_or(EditError::NotFound)?;
        self.client.get_event(token, id).await.map_err(graph_edit_error)?.ok_or(EditError::NotFound)
    }

    /// "All": the series master changes; a moved occurrence moves the series by as much.
    async fn update_all(&self, token: &str, shown: &Shown, change: &Change, zone: Tz, windows: Option<&'static str>) -> Result<(), EditError> {
        let master = self.master(token, shown).await?;
        let master_id = shown.series_master.clone().unwrap_or_default();
        let mut body = plain_fields(change);
        let master_times = {
            let all_day = master.get("isAllDay").and_then(Value::as_bool).unwrap_or(false);
            let (s, e) = (master.get("start").and_then(graph::instant_of), master.get("end").and_then(graph::instant_of));
            match (s, e) {
                (Some(s), Some(e)) if all_day => Times::Dates(s.date_naive(), e.date_naive()),
                (Some(s), Some(e)) => Times::Timed(s, e),
                _ => return Err(EditError::Invalid("The series has no readable start".into())),
            }
        };
        let mut new_master = master_times;
        if let Some(t) = change.times {
            let old = Times::of_stored(&shown.start, &shown.end, shown.all_day).ok_or_else(|| EditError::Invalid("Unreadable time".into()))?;
            new_master = match (old, t, master_times) {
                (Times::Timed(os, _), Times::Timed(ns, ne), Times::Timed(ms, _)) => {
                    // On the wall clock of the user's zone, so 09:00 stays 09:00 across daylight saving.
                    let shift = ns.with_timezone(&zone).naive_local() - os.with_timezone(&zone).naive_local();
                    let start = super::tz::to_utc(zone, ms.with_timezone(&zone).naive_local() + shift).unwrap_or(ms + shift);
                    Times::Timed(start, start + (ne - ns))
                }
                (Times::Dates(os, _), Times::Dates(ns, ne), Times::Dates(ms, _)) => {
                    let start = ms + (ns - os);
                    Times::Dates(start, start + (ne - ns))
                }
                // All day ↔ timed: the series takes the occurrence's new times.
                _ => t,
            };
            body.extend(new_master.json(zone, windows).as_object().cloned().unwrap_or_default());
        }
        let old_day = master_times.first_day(zone);
        let new_day = new_master.first_day(zone);
        match &change.rule {
            Some(r) if r.is_empty() => {
                body.insert("recurrence".into(), Value::Null);
            }
            Some(r) => {
                body.insert("recurrence".into(), recurrence_for(r, new_master, zone, windows)?);
            }
            None if old_day != new_day => {
                if let Some(rec) = master.get("recurrence").filter(|r| !r.is_null()) {
                    body.insert("recurrence".into(), moved_recurrence(rec, old_day, new_day));
                }
            }
            None => {}
        }
        if body.is_empty() {
            return Ok(());
        }
        self.client.patch_event(token, &master_id, &Value::Object(body)).await.map_err(graph_edit_error)?;
        Ok(())
    }

    /// The day before an occurrence, in the series' zone (where its range ends).
    fn day_before(shown: &Shown, master: &Value, zone: Tz) -> Result<NaiveDate, EditError> {
        let series_zone = master
            .pointer("/recurrence/range/recurrenceTimeZone")
            .and_then(Value::as_str)
            .and_then(super::tz::resolve_tzid)
            .unwrap_or(zone);
        let original = shown.recurrence_id.as_deref().or(Some(shown.start.as_str())).and_then(|s| instant(s, zone).map(|t| t.with_timezone(&series_zone).date_naive()));
        let original = if shown.all_day { day(&shown.recurrence_id.clone().unwrap_or_else(|| shown.start.clone())) } else { original };
        original.and_then(|d| d.pred_opt()).ok_or_else(|| EditError::Invalid("Unreadable occurrence".into()))
    }

    /// Whether an occurrence is the series' first (its original start is the master's).
    fn is_first(shown: &Shown, master: &Value) -> bool {
        let Some(orig) = shown.recurrence_id.as_deref().and_then(|s| instant(s, chrono_tz::UTC)) else { return false };
        match master.get("start").and_then(graph::instant_of) {
            Some(ms) if master.get("isAllDay").and_then(Value::as_bool) == Some(true) => orig.date_naive() <= ms.date_naive(),
            Some(ms) => orig <= ms,
            None => false,
        }
    }

    /// End the master's range the day before the occurrence.
    async fn trim_master(&self, token: &str, master_id: &str, master: &Value, until: NaiveDate) -> Result<(), EditError> {
        let mut rec = master.get("recurrence").cloned().filter(|r| !r.is_null()).ok_or_else(|| EditError::Invalid("The series has no recurrence".into()))?;
        if let Some(range) = rec.get_mut("range").and_then(Value::as_object_mut) {
            range.insert("type".into(), json!("endDate"));
            range.insert("endDate".into(), json!(until.to_string()));
            range.remove("numberOfOccurrences");
        }
        self.client.patch_event(token, master_id, &json!({ "recurrence": rec })).await.map_err(graph_edit_error)?;
        Ok(())
    }

    /// Occurrences of the series stored before this one (for a numbered range).
    async fn count_before(&self, user: &str, shown: &Shown) -> usize {
        let (cal, master, rid) = (shown.cal, shown.series_master.clone(), shown.recurrence_id.clone());
        db::pool::with_user_db(&self.pool, user, move |c| {
            c.query_row(
                "SELECT COUNT(*) FROM cal_events WHERE calendar_id = ?1 AND series_master_id = ?2 AND recurrence_id < ?3",
                params![cal, master, rid],
                |r| r.get::<_, i64>(0),
            )
            .map_err(|e| e.to_string())
        })
        .await
        .map_or(0, |n| n as usize)
    }

    /// "This and following": a new series from this occurrence (created
    /// first), then the old one ends the day before; the new one is removed
    /// again when the old one cannot be changed.
    async fn update_following(&self, user: &str, token: &str, shown: &Shown, change: &Change, zone: Tz, windows: Option<&'static str>) -> Result<(), EditError> {
        let master = self.master(token, shown).await?;
        if Self::is_first(shown, &master) {
            return self.update_all(token, shown, change, zone, windows).await;
        }
        let master_id = shown.series_master.clone().unwrap_or_default();
        let until = Self::day_before(shown, &master, zone)?;
        let times = change.times.or_else(|| Times::of_stored(&shown.start, &shown.end, shown.all_day)).ok_or_else(|| EditError::Invalid("Unreadable time".into()))?;
        let mut body = copy_of_master(&master);
        body.extend(plain_fields(change));
        body.extend(times.json(zone, windows).as_object().cloned().unwrap_or_default());
        let recurrence = match change.rule.as_deref() {
            Some("") => None,
            Some(r) => Some(recurrence_for(r, times, zone, windows)?),
            None => {
                let mut rec = master.get("recurrence").cloned().filter(|r| !r.is_null()).ok_or_else(|| EditError::Invalid("The series has no recurrence".into()))?;
                let old_day = shown.recurrence_id.as_deref().and_then(|s| instant(s, zone)).map(|t| t.with_timezone(&zone).date_naive()).unwrap_or(times.first_day(zone));
                rec = moved_recurrence(&rec, old_day, times.first_day(zone));
                if rec.pointer("/range/type").and_then(Value::as_str) == Some("numbered") {
                    let total = rec.pointer("/range/numberOfOccurrences").and_then(Value::as_u64).unwrap_or(1) as usize;
                    let left = total.saturating_sub(self.count_before(user, shown).await).max(1);
                    rec["range"]["numberOfOccurrences"] = json!(left);
                }
                Some(rec)
            }
        };
        if let Some(rec) = recurrence {
            body.insert("recurrence".into(), rec);
        }
        let created = self.client.create_event(token, &shown.calendar_remote, &Value::Object(body)).await.map_err(graph_edit_error)?;
        if let Err(e) = self.trim_master(token, &master_id, &master, until).await {
            if let Some(new_id) = created.get("id").and_then(Value::as_str) {
                let _ = self.client.delete_event(token, new_id).await;
            }
            return Err(e);
        }
        Ok(())
    }

    /// Delete a Graph event; for an occurrence of a series, `scope` says
    /// which. Someone else's meeting is declined instead (the organizer is told).
    pub async fn delete_event(&self, user: &str, id: &str, scope: Scope) -> Result<(), EditError> {
        let (shown, token) = self.locate(user, id).await?;
        let r = if shown.guest_copy {
            let target = if shown.event_type == "occurrence" { shown.series_master.clone().unwrap_or(shown.graph_id.clone()) } else { shown.graph_id.clone() };
            self.client.respond(&token, &target, "decline").await.map_err(graph_edit_error)
        } else {
            match (scope, shown.series_master.as_deref()) {
                (Scope::This, _) | (_, None) => self.client.delete_event(&token, &shown.graph_id).await.map_err(graph_edit_error),
                (Scope::All, Some(m)) => self.client.delete_event(&token, m).await.map_err(graph_edit_error),
                (Scope::Following, Some(m)) => {
                    let master = self.master(&token, &shown).await?;
                    if Self::is_first(&shown, &master) {
                        self.client.delete_event(&token, m).await.map_err(graph_edit_error)
                    } else {
                        let until = Self::day_before(&shown, &master, chrono_tz::UTC)?;
                        self.trim_master(&token, m, &master, until).await
                    }
                }
            }
        };
        if r.is_ok() {
            let (cal, gid) = (shown.cal, shown.graph_id.clone());
            let _ = db::pool::with_user_db(&self.pool, user, move |c| {
                c.execute("DELETE FROM cal_events WHERE calendar_id = ?1 AND graph_id = ?2", params![cal, gid]).map_err(|e| e.to_string())
            })
            .await;
        }
        self.sync_after_write(user, shown.source).await;
        r
    }

    /// Answer an invitation: `accepted`, `tentative` or `declined`. An
    /// occurrence answers for its whole series.
    pub async fn respond(&self, user: &str, id: &str, response: &str) -> Result<(), EditError> {
        let action = match response {
            "accepted" => "accept",
            "tentative" => "tentativelyAccept",
            "declined" => "decline",
            _ => return Err(EditError::Invalid("Unknown response".into())),
        };
        let (cal, event) = super::store::parse_cal_id(id).ok_or(EditError::NotFound)?;
        let event = event.to_string();
        let shown = db::pool::with_user_db(&self.pool, user, move |c| load_shown(c, cal, &event)).await.map_err(EditError::Internal)?.ok_or(EditError::NotFound)?;
        if !shown.guest_copy {
            return Err(EditError::Invalid("You organize this event".into()));
        }
        let token = self.write_token(user, shown.source).await?;
        let target = if shown.event_type == "occurrence" { shown.series_master.clone().unwrap_or(shown.graph_id.clone()) } else { shown.graph_id.clone() };
        self.client.respond(&token, &target, action).await.map_err(graph_edit_error)?;
        let (gid, answer) = (shown.graph_id.clone(), response.to_string());
        let master = shown.series_master.clone().filter(|_| shown.event_type == "occurrence");
        let _ = db::pool::with_user_db(&self.pool, user, move |c| {
            c.execute(
                "UPDATE cal_events SET my_response = ?3 WHERE calendar_id = ?1 AND (graph_id = ?2 OR (?4 IS NOT NULL AND series_master_id = ?4 AND event_type = 'occurrence'))",
                params![cal, gid, answer, master],
            )
            .map_err(|e| e.to_string())
        })
        .await;
        self.sync_after_write(user, shown.source).await;
        Ok(())
    }
}

/// A rule as Graph's recurrence for an event with these times.
fn recurrence_for(rule: &str, times: Times, zone: Tz, windows: Option<&str>) -> Result<Value, EditError> {
    let windows = match (windows, times) {
        (Some(w), _) => w,
        (None, Times::Dates(..)) => "UTC",
        (None, Times::Timed(..)) => {
            return Err(EditError::Invalid(format!("Outlook calendars cannot repeat an event in the time zone {}", zone.name())));
        }
    };
    graph::rule_to_recurrence(rule, times.first_day(zone), windows, zone).map_err(EditError::Invalid)
}

/// The body of a new event: only what the form filled in.
fn new_event_body(input: &EventInput) -> Result<Value, EditError> {
    let times = Times::of_form(input).ok_or_else(|| EditError::Invalid("Unreadable time".into()))?;
    let windows = GraphAccounts::windows_zone(input.zone);
    let mut body = times.json(input.zone, windows).as_object().cloned().unwrap_or_default();
    body.insert("subject".into(), json!(input.title.trim()));
    if !input.description.trim().is_empty() {
        body.insert("body".into(), json!({ "contentType": "text", "content": input.description.trim() }));
    }
    if !input.location.trim().is_empty() {
        body.insert("location".into(), json!({ "displayName": input.location.trim() }));
    }
    if !input.attendees.is_empty() {
        body.insert("attendees".into(), attendees_json(&input.attendees));
    }
    if let Some(m) = input.reminder_minutes.filter(|m| (0..=40_320).contains(m)) {
        body.insert("isReminderOn".into(), json!(true));
        body.insert("reminderMinutesBeforeStart".into(), json!(m));
    }
    if let Some(rule) = input.rule.as_deref().filter(|r| !r.is_empty()) {
        body.insert("recurrence".into(), recurrence_for(rule, times, input.zone, windows)?);
    }
    Ok(Value::Object(body))
}

#[cfg(test)]
#[path = "graph_tests.rs"]
mod tests;
