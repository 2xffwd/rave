//! Calendar subscriptions: read-only calendars from an `.ics` / `webcal://`
//! URL (holidays, fixtures, school schedules, another calendar's "secret
//! address in iCal format"), kept in `cal_sources` / `cal_calendars` /
//! `cal_events` (V080) and shown through `store`.
//!
//! - The URL is sealed with a key of its own (`calendar_source.key`, see
//!   `secret_box`), bound to the user and the source: such URLs are often
//!   secret. The API shows the host only.
//! - Fetched through `http::CalendarHttp` (guarded, conditional), parsed by
//!   `feed` off the async runtime with a time limit, and stored by full
//!   replace in one transaction; any error keeps the last good copy. An
//!   unchanged body (same hash) is not parsed again for a week (the
//!   expansion window moves).
//! - Scheduling: each source has `next_sync_at`. A supervisor looks every
//!   minute and runs what is due, at most [`MAX_PARALLEL`] at once on the
//!   server and [`MAX_PARALLEL_PER_USER`] per user. After a success the next
//!   fetch is the source's interval away (±10 %); after a failure 1 minute
//!   doubling up to the interval (an error that will repeat, such as 404 or
//!   "not a calendar", waits the whole interval); `Retry-After` is honoured.
//!   "Refresh now" runs at once, at most once a minute per source.
//! - Limits: [`MAX_SOURCES_PER_USER`], events per feed (`feed`) and
//!   [`MAX_EVENTS_PER_USER`] over all of a user's subscriptions.
//! - Not in demo mode (no outbound fetches there): the service is not
//!   started and the routes refuse.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use rand::Rng;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use tokio::sync::Semaphore;

use super::feed;
use super::http::{codes, CalendarHttp, FetchFail, Fetched, PrivateHosts, Validators};
use crate::db;
use crate::secret_box::SecretBox;

pub const MAX_SOURCES_PER_USER: i64 = 50;
/// Events kept over all of one user's subscriptions.
pub const MAX_EVENTS_PER_USER: i64 = 100_000;
/// Fetches running at once on the server.
pub const MAX_PARALLEL: usize = 4;
pub const MAX_PARALLEL_PER_USER: usize = 2;
/// Refresh intervals offered (minutes): 1 h, 3 h, 6 h (default), 12 h, a day, a week.
pub const REFRESH_CHOICES: [i64; 6] = [60, 180, 360, 720, 1440, 10080];
pub const DEFAULT_REFRESH_MINUTES: i64 = 360;
/// Longest "remind N minutes before" (Rave's reminders reach four weeks).
pub const MAX_REMINDER_MINUTES: i64 = 28 * 24 * 60;
/// Longest subscription name.
pub const MAX_NAME_CHARS: usize = 200;
/// "Refresh now" at most this often per source.
const MANUAL_EVERY: Duration = Duration::from_secs(60);
/// An unchanged body is parsed again after this long.
const REPARSE_AFTER_SECS: i64 = 7 * 24 * 3600;
/// Longest a parse may take.
const PARSE_TIMEOUT: Duration = Duration::from_secs(30);
const TICK: Duration = Duration::from_secs(60);
const FIRST_RETRY_SECS: i64 = 60;

pub mod api_codes {
    /// The URL is refused; `detail` is the fetch code (`bad_url`, `refused`, `http_not_allowed`).
    pub const URL: &str = "CALENDAR_SUBSCRIPTION_URL";
    pub const LIMIT: &str = "CALENDAR_SUBSCRIPTION_LIMIT";
    /// "Refresh now" again within a minute, or while it runs.
    pub const BUSY: &str = "CALENDAR_SUBSCRIPTION_BUSY";
    /// Changing or deleting an event of a read-only calendar.
    pub const READ_ONLY: &str = "CALENDAR_READ_ONLY";
    pub const UNAVAILABLE: &str = "CALENDAR_SUBSCRIPTIONS_UNAVAILABLE";
}

pub fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

pub struct Subscriptions {
    http: CalendarHttp,
    secrets: SecretBox,
    pool: Arc<db::pool::DbPoolManager>,
    /// Users with subscriptions (found at startup, added on add).
    users: Mutex<HashSet<String>>,
    running: Mutex<HashSet<(String, i64)>>,
    slots: Semaphore,
    manual: Mutex<HashMap<(String, i64), Instant>>,
}

static GLOBAL: OnceLock<Arc<Subscriptions>> = OnceLock::new();

pub fn global() -> Option<&'static Arc<Subscriptions>> {
    GLOBAL.get()
}

/// Set up the service (not in demo mode) and start the scheduler.
pub async fn init(config: &crate::config::AppConfig, pool: Arc<db::pool::DbPoolManager>) -> Result<(), String> {
    if config.demo.mode {
        return Ok(());
    }
    let policy = PrivateHosts::parse(&config.calendar_allowed_private_hosts)?;
    if !policy.is_empty() {
        tracing::info!("Calendar subscriptions may reach the private hosts in CALENDAR_ALLOWED_PRIVATE_HOSTS");
    }
    let key = crate::link_proxy::load_or_create_key_file(&config.data_dir, "calendar_source.key")?;
    let svc = Arc::new(Subscriptions::new(CalendarHttp::new(policy)?, SecretBox::derive(&key, "calendar-source-secret", false), pool));
    let _ = GLOBAL.set(Arc::clone(&svc));
    svc.start(&config.data_dir).await;
    Ok(())
}

fn aad(user_hash: &str, id: i64) -> String {
    format!("calendar-source|{user_hash}|{id}")
}

/// A subscription as the API shows it.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct SubscriptionView {
    pub id: i64,
    pub calendar_id: i64,
    pub name: String,
    pub color: String,
    pub visible: bool,
    pub refresh_minutes: i64,
    pub reminder_minutes: Option<i64>,
    /// The URL's host (the URL itself is not shown again).
    pub host: String,
    /// ok | error | pending
    pub status: String,
    pub last_ok_at: Option<i64>,
    pub last_attempt_at: Option<i64>,
    pub error: Option<String>,
    pub error_detail: Option<String>,
    /// `unknown_zone:<tzid>`, `truncated`, `skipped:<n>` (comma-separated).
    pub warning: Option<String>,
    pub events: i64,
    pub next_sync_at: i64,
    pub refreshing: bool,
}

/// What a user can change.
#[derive(Debug, Default, Clone)]
pub struct Changes {
    pub name: Option<String>,
    pub color: Option<String>,
    pub visible: Option<bool>,
    pub refresh_minutes: Option<i64>,
    /// `Some(None)`: no reminders.
    pub reminder_minutes: Option<Option<i64>>,
}

/// Values checked: a refresh interval offered, a palette colour, a sane reminder.
pub fn check_changes(c: &Changes) -> Result<(), &'static str> {
    if c.refresh_minutes.is_some_and(|m| !REFRESH_CHOICES.contains(&m)) {
        return Err("refresh_minutes");
    }
    if c.color.as_deref().is_some_and(|col| !super::store::PALETTE.iter().any(|(n, _)| *n == col)) {
        return Err("color");
    }
    if c.reminder_minutes.flatten().is_some_and(|m| !(0..=MAX_REMINDER_MINUTES).contains(&m)) {
        return Err("reminder_minutes");
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Database
// ---------------------------------------------------------------------------

const VIEW_SQL: &str = "SELECT s.id, c.id, s.name, c.color, c.visible, s.refresh_minutes, c.reminder_minutes, s.host, s.status,
        s.last_ok_at, s.last_attempt_at, s.last_error, s.last_error_detail, s.last_warning,
        (SELECT COUNT(*) FROM cal_events e WHERE e.calendar_id = c.id), s.next_sync_at
     FROM cal_sources s JOIN cal_calendars c ON c.source_id = s.id
     WHERE s.kind = 'ics'";

fn row_to_view(r: &rusqlite::Row<'_>) -> rusqlite::Result<SubscriptionView> {
    Ok(SubscriptionView {
        id: r.get(0)?,
        calendar_id: r.get(1)?,
        name: r.get(2)?,
        color: r.get(3)?,
        visible: r.get::<_, i64>(4)? != 0,
        refresh_minutes: r.get(5)?,
        reminder_minutes: r.get(6)?,
        host: r.get(7)?,
        status: r.get(8)?,
        last_ok_at: r.get(9)?,
        last_attempt_at: r.get(10)?,
        error: r.get(11)?,
        error_detail: r.get(12)?,
        warning: r.get(13)?,
        events: r.get(14)?,
        next_sync_at: r.get(15)?,
        refreshing: false,
    })
}

pub fn list(conn: &Connection) -> Result<Vec<SubscriptionView>, String> {
    let mut st = conn.prepare(&format!("{VIEW_SQL} ORDER BY s.name COLLATE NOCASE, s.id")).map_err(|e| e.to_string())?;
    st.query_map([], row_to_view).map_err(|e| e.to_string())?.collect::<Result<_, _>>().map_err(|e| e.to_string())
}

pub fn get(conn: &Connection, id: i64) -> Result<Option<SubscriptionView>, String> {
    conn.query_row(&format!("{VIEW_SQL} AND s.id = ?1"), [id], row_to_view).optional().map_err(|e| e.to_string())
}

pub fn has_sources(conn: &Connection) -> bool {
    conn.query_row("SELECT EXISTS (SELECT 1 FROM cal_sources WHERE kind = 'ics')", [], |r| r.get::<_, i64>(0)).is_ok_and(|n| n != 0)
}

/// Add a subscription; `seal` seals the URL for the new id.
pub fn insert(conn: &Connection, name: &str, host: &str, c: &Changes, seal: impl Fn(i64) -> Vec<u8>) -> Result<i64, String> {
    let n: i64 = conn.query_row("SELECT COUNT(*) FROM cal_sources", [], |r| r.get(0)).map_err(|e| e.to_string())?;
    if n >= MAX_SOURCES_PER_USER {
        return Err(api_codes::LIMIT.to_string());
    }
    let tx = crate::db::write_tx(conn).map_err(|e| e.to_string())?;
    tx.execute(
        "INSERT INTO cal_sources (kind, name, url_enc, host, refresh_minutes) VALUES ('ics', ?1, x'', ?2, ?3)",
        params![name, host, c.refresh_minutes.unwrap_or(DEFAULT_REFRESH_MINUTES)],
    )
    .map_err(|e| e.to_string())?;
    let id = tx.last_insert_rowid();
    tx.execute("UPDATE cal_sources SET url_enc = ?2 WHERE id = ?1", params![id, seal(id)]).map_err(|e| e.to_string())?;
    tx.execute(
        "INSERT INTO cal_calendars (source_id, name, color, visible, reminder_minutes) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![id, name, c.color.as_deref().unwrap_or("blue"), c.visible.unwrap_or(true) as i64, c.reminder_minutes.flatten()],
    )
    .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(id)
}

/// Apply changes; a new URL (`sealed`, `host`) starts over (validators gone,
/// fetched at once). Returns whether the source exists.
pub fn update(conn: &Connection, id: i64, c: &Changes, new_url: Option<(Vec<u8>, String)>) -> Result<bool, String> {
    if !is_subscription(conn, id)? {
        return Ok(false);
    }
    let tx = crate::db::write_tx(conn).map_err(|e| e.to_string())?;
    let run = |sql: &str, p: &[&dyn rusqlite::ToSql]| tx.execute(sql, p).map(|_| ()).map_err(|e| e.to_string());
    if let Some(name) = &c.name {
        run("UPDATE cal_sources SET name = ?2 WHERE id = ?1", &[&id, name])?;
        run("UPDATE cal_calendars SET name = ?2 WHERE source_id = ?1", &[&id, name])?;
    }
    if let Some(color) = &c.color {
        run("UPDATE cal_calendars SET color = ?2 WHERE source_id = ?1", &[&id, color])?;
    }
    if let Some(visible) = c.visible {
        run("UPDATE cal_calendars SET visible = ?2 WHERE source_id = ?1", &[&id, &(visible as i64)])?;
    }
    if let Some(m) = c.reminder_minutes {
        run("UPDATE cal_calendars SET reminder_minutes = ?2 WHERE source_id = ?1", &[&id, &m])?;
    }
    if let Some(m) = c.refresh_minutes {
        // Sooner if the new interval says so.
        let next = now() + m * 60;
        run("UPDATE cal_sources SET refresh_minutes = ?2, next_sync_at = MIN(next_sync_at, ?3) WHERE id = ?1", &[&id, &m, &next])?;
    }
    if let Some((sealed, host)) = new_url {
        run(
            "UPDATE cal_sources SET url_enc = ?2, host = ?3, etag = NULL, last_modified = NULL, body_hash = NULL,
                    parsed_at = 0, status = 'pending', failures = 0, last_error = NULL, last_error_detail = NULL,
                    last_warning = NULL, next_sync_at = 0
             WHERE id = ?1",
            &[&id, &sealed, &host],
        )?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(true)
}

/// Remove a subscription and its events (nothing is changed at the source).
pub fn delete(conn: &Connection, id: i64) -> Result<bool, String> {
    if !is_subscription(conn, id)? {
        return Ok(false);
    }
    let tx = crate::db::write_tx(conn).map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM cal_events WHERE calendar_id IN (SELECT id FROM cal_calendars WHERE source_id = ?1)", [id])
        .map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM cal_calendars WHERE source_id = ?1", [id]).map_err(|e| e.to_string())?;
    let n = tx.execute("DELETE FROM cal_sources WHERE id = ?1", [id]).map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(n > 0)
}

/// Whether `id` is a subscription (not another kind of source).
fn is_subscription(conn: &Connection, id: i64) -> Result<bool, String> {
    conn.query_row("SELECT EXISTS (SELECT 1 FROM cal_sources WHERE id = ?1 AND kind = 'ics')", [id], |r| r.get(0)).map_err(|e| e.to_string())
}

/// What a sync needs from the row.
struct SourceRow {
    url_enc: Vec<u8>,
    validators: Validators,
    body_hash: Option<String>,
    parsed_at: i64,
    refresh_minutes: i64,
    failures: i64,
    name: String,
    host: String,
    zone: Option<String>,
}

fn load(conn: &Connection, id: i64) -> Result<Option<SourceRow>, String> {
    conn.query_row(
        "SELECT url_enc, etag, last_modified, body_hash, parsed_at, refresh_minutes, failures, name, host FROM cal_sources WHERE id = ?1 AND kind = 'ics'",
        [id],
        |r| {
            Ok(SourceRow {
                url_enc: r.get(0)?,
                validators: Validators { etag: r.get(1)?, last_modified: r.get(2)? },
                body_hash: r.get(3)?,
                parsed_at: r.get(4)?,
                refresh_minutes: r.get(5)?,
                failures: r.get(6)?,
                name: r.get(7)?,
                host: r.get(8)?,
                zone: None,
            })
        },
    )
    .optional()
    .map_err(|e| e.to_string())
    .map(|o| o.map(|mut row| {
        row.zone = db::calendar::saved_time_zone(conn);
        row
    }))
}

/// When to fetch next after a success: the interval, ±10 %.
pub(super) fn next_after_ok(now: i64, refresh_minutes: i64) -> i64 {
    let secs = refresh_minutes.max(60) * 60;
    let jitter = rand::rng().random_range(-secs / 10..=secs / 10);
    now + secs + jitter
}

/// When to try again after the `failures`-th failure in a row.
pub(super) fn next_after_failure(now: i64, refresh_minutes: i64, failures: i64, fail: &FetchFail) -> i64 {
    let interval = refresh_minutes.max(60) * 60;
    let mut delay = if fail.is_permanent() {
        interval
    } else {
        let doubled = FIRST_RETRY_SECS.saturating_mul(1i64 << (failures - 1).clamp(0, 20));
        doubled.min(interval)
    };
    if let Some(after) = fail.retry_after {
        delay = delay.max((after as i64).clamp(60, 24 * 3600));
    }
    now + delay
}

fn record_ok(conn: &Connection, id: i64, now: i64, refresh_minutes: i64, validators: Option<&Validators>, warning: Option<String>) -> Result<(), String> {
    conn.execute(
        "UPDATE cal_sources SET status = 'ok', last_ok_at = ?2, last_attempt_at = ?2, failures = 0, last_error = NULL,
                last_error_detail = NULL, next_sync_at = ?3 WHERE id = ?1",
        params![id, now, next_after_ok(now, refresh_minutes)],
    )
    .map_err(|e| e.to_string())?;
    if let Some(v) = validators {
        conn.execute("UPDATE cal_sources SET etag = ?2, last_modified = ?3 WHERE id = ?1", params![id, v.etag, v.last_modified])
            .map_err(|e| e.to_string())?;
    }
    if let Some(w) = warning {
        conn.execute("UPDATE cal_sources SET last_warning = NULLIF(?2, '') WHERE id = ?1", params![id, w]).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn record_failure(conn: &Connection, id: i64, now: i64, row: &SourceRow, fail: &FetchFail) -> Result<(), String> {
    let failures = row.failures + 1;
    conn.execute(
        "UPDATE cal_sources SET status = 'error', last_attempt_at = ?2, failures = ?3, last_error = ?4, last_error_detail = ?5,
                next_sync_at = ?6 WHERE id = ?1",
        params![id, now, failures, fail.code, fail.detail, next_after_failure(now, row.refresh_minutes, failures, fail)],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Replace the source's events with a new copy (one transaction).
fn store_feed(conn: &Connection, id: i64, parsed: &feed::ParsedFeed, hash: &str, now: i64, rename: Option<&str>) -> Result<(), String> {
    let cal_id: i64 = conn.query_row("SELECT id FROM cal_calendars WHERE source_id = ?1", [id], |r| r.get(0)).map_err(|e| e.to_string())?;
    // The user's other subscriptions count towards their total.
    let others: i64 = conn
        .query_row("SELECT COUNT(*) FROM cal_events WHERE calendar_id != ?1", [cal_id], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    if others + parsed.events.len() as i64 > MAX_EVENTS_PER_USER {
        return Err(codes::TOO_MANY_EVENTS.to_string());
    }
    let tx = crate::db::write_tx(conn).map_err(|e| e.to_string())?;
    tx.execute("DELETE FROM cal_events WHERE calendar_id = ?1", [cal_id]).map_err(|e| e.to_string())?;
    {
        let mut ins = tx
            .prepare(
                "INSERT OR IGNORE INTO cal_events (calendar_id, event_id, ical_uid, summary, description, location, start_time, end_time,
                     all_day, status, organizer, attendees, meeting_url)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            )
            .map_err(|e| e.to_string())?;
        for e in &parsed.events {
            ins.execute(params![
                cal_id,
                e.key,
                e.uid,
                e.summary,
                e.description,
                e.location,
                e.start,
                e.end,
                e.all_day as i64,
                e.status,
                e.organizer,
                serde_json::to_string(&e.attendees).unwrap_or_else(|_| "[]".into()),
                e.url,
            ])
            .map_err(|e| e.to_string())?;
        }
    }
    tx.execute("UPDATE cal_sources SET body_hash = ?2, parsed_at = ?3 WHERE id = ?1", params![id, hash, now]).map_err(|e| e.to_string())?;
    if let Some(name) = rename {
        tx.execute("UPDATE cal_sources SET name = ?2 WHERE id = ?1", params![id, name]).map_err(|e| e.to_string())?;
        tx.execute("UPDATE cal_calendars SET name = ?2 WHERE source_id = ?1", params![id, name]).map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| e.to_string())
}

/// What the last copy leaves to know (see `SubscriptionView::warning`).
fn warning_of(parsed: &feed::ParsedFeed) -> String {
    let mut w: Vec<String> = parsed.unknown_zones.iter().map(|z| format!("unknown_zone:{}", z.replace(',', " "))).collect();
    if parsed.truncated {
        w.push("truncated".into());
    }
    if parsed.skipped > 0 {
        w.push(format!("skipped:{}", parsed.skipped));
    }
    w.join(",")
}

// ---------------------------------------------------------------------------
// Service
// ---------------------------------------------------------------------------

/// How a sync went.
#[derive(Debug, PartialEq)]
pub enum Synced {
    Unchanged,
    Updated { events: usize },
}

impl Subscriptions {
    pub fn new(http: CalendarHttp, secrets: SecretBox, pool: Arc<db::pool::DbPoolManager>) -> Self {
        Subscriptions {
            http,
            secrets,
            pool,
            users: Mutex::default(),
            running: Mutex::default(),
            slots: Semaphore::new(MAX_PARALLEL),
            manual: Mutex::default(),
        }
    }

    /// Check a URL (not its address yet) and return it as fetched, with its host.
    pub fn check_url(&self, raw: &str) -> Result<(String, String), FetchFail> {
        let url = self.http.check_url(raw)?;
        let host = url.host_str().unwrap_or_default().to_string();
        Ok((url.to_string(), host))
    }

    pub fn seal(&self, user_hash: &str, id: i64, url: &str) -> Vec<u8> {
        self.secrets.seal(&aad(user_hash, id), url.as_bytes())
    }

    pub fn is_refreshing(&self, user_hash: &str, id: i64) -> bool {
        self.running.lock().unwrap().contains(&(user_hash.to_string(), id))
    }

    /// Find the users with subscriptions and start the supervisor.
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

    /// The user has (or may have) subscriptions now: watch them, and fetch
    /// what is due at once.
    pub async fn user_changed(self: &Arc<Self>, user_hash: &str) {
        self.users.lock().unwrap().insert(user_hash.to_string());
        self.supervise_user(user_hash).await;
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
                .prepare("SELECT id FROM cal_sources WHERE kind = 'ics' AND next_sync_at <= ?1 ORDER BY next_sync_at LIMIT 20")
                .map_err(|e| e.to_string())?;
            let ids = st.query_map([now], |r| r.get::<_, i64>(0)).map_err(|e| e.to_string())?.collect::<Result<Vec<i64>, _>>();
            ids.map(Some).map_err(|e| e.to_string())
        })
        .await;
        let due = match due {
            Ok(Some(ids)) => ids,
            // No subscriptions left, or the user is gone.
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
                    tracing::debug!(source = id, error = %e, "Calendar subscription not refreshed");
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

    /// "Refresh now": at once, at most once a minute per source. `Err`:
    /// refused as busy; `Ok(Err)`: the fetch failed (also recorded).
    pub async fn refresh_now(self: &Arc<Self>, user: &str, id: i64) -> Result<Result<Synced, String>, ()> {
        {
            let mut manual = self.manual.lock().unwrap();
            let key = (user.to_string(), id);
            if manual.get(&key).is_some_and(|at| at.elapsed() < MANUAL_EVERY) {
                return Err(());
            }
            if !self.claim(user, id) {
                return Err(());
            }
            manual.insert(key, Instant::now());
        }
        let _permit = self.slots.acquire().await;
        let result = self.sync_claimed(user, id).await;
        self.release(user, id);
        Ok(result)
    }

    /// Fetch and store one source (claimed by the caller).
    async fn sync_claimed(&self, user: &str, id: i64) -> Result<Synced, String> {
        let Some(mut row) = db::pool::with_user_db(&self.pool, user, move |c| load(c, id)).await? else {
            return Err("gone".into());
        };
        let now = now();
        let Some((url, _)) = self.secrets.open(&aad(user, id), &row.url_enc) else {
            let fail = FetchFail::new(codes::BAD_URL).detail("unreadable");
            self.failed(user, id, now, row, fail.clone()).await;
            return Err(fail.to_string());
        };
        let url = String::from_utf8_lossy(&url).to_string();
        // A copy not parsed for a week: fetch it whole (the window moved).
        let stale = now - row.parsed_at > REPARSE_AFTER_SECS;
        let validators = if stale { Validators::default() } else { row.validators.clone() };
        let fetched = match self.http.fetch(&url, &validators).await {
            Ok(f) => f,
            Err(fail) => {
                let msg = fail.to_string();
                self.failed(user, id, now, row, fail).await;
                return Err(msg);
            }
        };
        let (bytes, validators) = match fetched {
            Fetched::NotModified => {
                let refresh = row.refresh_minutes;
                db::pool::with_user_db(&self.pool, user, move |c| record_ok(c, id, now, refresh, None, None)).await?;
                return Ok(Synced::Unchanged);
            }
            Fetched::Body { bytes, validators } => (bytes, validators),
        };
        let hash = feed::body_hash(&bytes);
        if !stale && row.body_hash.as_deref() == Some(hash.as_str()) {
            let refresh = row.refresh_minutes;
            db::pool::with_user_db(&self.pool, user, move |c| record_ok(c, id, now, refresh, Some(&validators), None)).await?;
            return Ok(Synced::Unchanged);
        }
        let prefer = row.zone.take().and_then(|z| z.parse::<chrono_tz::Tz>().ok());
        let parse = tokio::task::spawn_blocking(move || {
            let text = String::from_utf8_lossy(&bytes);
            feed::parse_feed(&text, chrono::Utc::now(), prefer)
        });
        let parsed = match tokio::time::timeout(PARSE_TIMEOUT, parse).await {
            Ok(Ok(Ok(p))) => p,
            Ok(Ok(Err(feed::FeedError(code)))) => {
                self.failed(user, id, now, row, FetchFail::new(code)).await;
                return Err(code.to_string());
            }
            // A panic in the parser (hostile input at chrono's edges) or too slow.
            Ok(Err(_)) | Err(_) => {
                let fail = FetchFail::new(codes::NOT_CALENDAR).detail("unreadable");
                self.failed(user, id, now, row, fail).await;
                return Err("parse".into());
            }
        };
        // Named after the feed while it still has the default name (its host).
        let rename = parsed.name.clone().filter(|_| row.name == row.host);
        let events = parsed.events.len();
        let warning = warning_of(&parsed);
        let refresh = row.refresh_minutes;
        let stored = db::pool::with_user_db(&self.pool, user, move |c| {
            store_feed(c, id, &parsed, &hash, now, rename.as_deref())?;
            record_ok(c, id, now, refresh, Some(&validators), Some(warning))
        })
        .await;
        if let Err(e) = stored {
            if e == codes::TOO_MANY_EVENTS {
                self.failed(user, id, now, row, FetchFail::new(codes::TOO_MANY_EVENTS)).await;
            }
            return Err(e);
        }
        Ok(Synced::Updated { events })
    }

    async fn failed(&self, user: &str, id: i64, now: i64, row: SourceRow, fail: FetchFail) {
        let _ = db::pool::with_user_db(&self.pool, user, move |c| record_failure(c, id, now, &row, &fail)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn changes() -> Changes {
        Changes { color: Some("green".into()), refresh_minutes: Some(180), reminder_minutes: Some(Some(15)), ..Changes::default() }
    }

    #[test]
    fn subscriptions_are_stored_listed_changed_and_removed() {
        let conn = db::pool::open_test_db();
        let id = insert(&conn, "example.com", "example.com", &changes(), |id| format!("sealed-{id}").into_bytes()).unwrap();
        let url: Vec<u8> = conn.query_row("SELECT url_enc FROM cal_sources WHERE id = ?1", [id], |r| r.get(0)).unwrap();
        assert_eq!(url, format!("sealed-{id}").into_bytes());
        let v = get(&conn, id).unwrap().unwrap();
        assert_eq!((v.name.as_str(), v.color.as_str(), v.refresh_minutes, v.reminder_minutes, v.status.as_str()), ("example.com", "green", 180, Some(15), "pending"));
        assert!(update(&conn, id, &Changes { visible: Some(false), reminder_minutes: Some(None), name: Some("Fixtures".into()), ..Changes::default() }, None).unwrap());
        let v = get(&conn, id).unwrap().unwrap();
        assert_eq!((v.name.as_str(), v.visible, v.reminder_minutes), ("Fixtures", false, None));
        assert!(!update(&conn, 999, &Changes::default(), None).unwrap());
        assert_eq!(list(&conn).unwrap().len(), 1);
        assert!(delete(&conn, id).unwrap());
        assert!(list(&conn).unwrap().is_empty());
        assert!(!has_sources(&conn));
    }

    #[test]
    fn at_most_fifty_per_user() {
        let conn = db::pool::open_test_db();
        for i in 0..MAX_SOURCES_PER_USER {
            insert(&conn, &format!("s{i}"), "example.com", &Changes::default(), |_| vec![1]).unwrap();
        }
        assert_eq!(insert(&conn, "one more", "example.com", &Changes::default(), |_| vec![1]).unwrap_err(), api_codes::LIMIT);
    }

    #[test]
    fn values_are_checked() {
        assert!(check_changes(&changes()).is_ok());
        assert_eq!(check_changes(&Changes { refresh_minutes: Some(5), ..Changes::default() }), Err("refresh_minutes"));
        assert_eq!(check_changes(&Changes { color: Some("#fff".into()), ..Changes::default() }), Err("color"));
        assert_eq!(check_changes(&Changes { reminder_minutes: Some(Some(-1)), ..Changes::default() }), Err("reminder_minutes"));
        assert!(check_changes(&Changes { reminder_minutes: Some(None), ..Changes::default() }).is_ok());
    }

    #[test]
    fn retries_back_off_up_to_the_interval() {
        let t = FetchFail::new(codes::TIMEOUT);
        assert_eq!(next_after_failure(0, 360, 1, &t), 60);
        assert_eq!(next_after_failure(0, 360, 3, &t), 240);
        assert_eq!(next_after_failure(0, 360, 30, &t), 360 * 60);
        assert_eq!(next_after_failure(0, 360, 1, &FetchFail::new(codes::NOT_FOUND)), 360 * 60, "will repeat: the interval");
        let limited = FetchFail { retry_after: Some(900), ..FetchFail::new(codes::RATE_LIMITED) };
        assert_eq!(next_after_failure(0, 360, 1, &limited), 900);
        for _ in 0..50 {
            let n = next_after_ok(0, 360);
            assert!((360 * 60 * 9 / 10..=360 * 60 * 11 / 10).contains(&n), "{n}");
        }
    }

    #[test]
    fn a_new_copy_replaces_the_old_and_counts_against_the_user_total() {
        let conn = db::pool::open_test_db();
        let id = insert(&conn, "cal.example.com", "cal.example.com", &Changes::default(), |_| vec![1]).unwrap();
        let text = "BEGIN:VCALENDAR\r\nX-WR-CALNAME:Holidays\r\nBEGIN:VEVENT\r\nUID:a@example.com\r\nDTSTART;VALUE=DATE:20261224\r\nSUMMARY:Eve\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let now = chrono::DateTime::parse_from_rfc3339("2026-12-06T12:00:00Z").unwrap().with_timezone(&chrono::Utc);
        let parsed = feed::parse_feed(text, now, None).unwrap();
        store_feed(&conn, id, &parsed, "h1", 1, parsed.name.as_deref()).unwrap();
        let v = get(&conn, id).unwrap().unwrap();
        assert_eq!((v.name.as_str(), v.events), ("Holidays", 1));
        // Replaced, not added to.
        store_feed(&conn, id, &parsed, "h1", 2, None).unwrap();
        assert_eq!(get(&conn, id).unwrap().unwrap().events, 1);
        let big = feed::ParsedFeed {
            events: (0..=MAX_EVENTS_PER_USER).map(|i| feed::FeedEvent { key: i.to_string(), ..parsed.events[0].clone() }).collect(),
            ..feed::ParsedFeed::default()
        };
        assert_eq!(store_feed(&conn, id, &big, "h2", 3, None).unwrap_err(), codes::TOO_MANY_EVENTS);
        assert_eq!(get(&conn, id).unwrap().unwrap().events, 1, "the last good copy stays");
    }
}

#[cfg(test)]
#[path = "subscription_flow_tests.rs"]
mod flow_tests;
