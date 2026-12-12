//! CalDAV accounts: the calendars of a Nextcloud, iCloud,
//! Fastmail, Radicale, Baïkal or other CalDAV server, kept in `cal_sources`
//! (kind `caldav`) / `cal_calendars` / `cal_objects` / `cal_events` (V082)
//! and shown through `store` like subscriptions.
//!
//! - Added with a server URL, a user name and an (app) password; `caldav`
//!   finds the calendars before anything is saved. The URL and the password
//!   are sealed with `calendar_source.key`, each with its own AAD
//!   (`calendar-source|user|id`, `calendar-source-password|user|id`); never
//!   logged or sent back. The origins credentials may go to are stored with
//!   the account and every request is pinned to them (`dav::DavSession`).
//! - Sync per shown calendar: sync-collection with the stored token, else a
//!   ctag check and an etag diff; changed bodies by multiget. The new token,
//!   the objects and their events are stored in one transaction, so a failed
//!   fetch keeps the old token and nothing is missed. Objects are kept raw
//!   and expanded with `feed` (overrides, EXDATE, RDATE, time zones) in a
//!   window a year back and two ahead, again every week as it moves.
//! - Scheduling as subscriptions (`next_sync_at`, at most [`MAX_PARALLEL`] at
//!   once and two per user): every 15 minutes by default, after a failure
//!   1 minute doubling up to the interval, `Retry-After` honoured. A refused
//!   password stops the account (`needs_auth`) until the user enters a new
//!   one: servers lock accounts that keep failing (iCloud) or throttle the
//!   Rave server's address for every user (Nextcloud).
//! - Limits: [`MAX_OBJECTS_PER_CALENDAR`], [`MAX_SOURCE_BYTES`] of objects per
//!   account, objects over 1 MB skipped, the user's event total shared with
//!   subscriptions.
//! - Calendars the server lets the user write to (`can_write`, also kept as
//!   `writable`) are changed from Rave through [`edit`].
//! - Not in demo mode (no outbound requests there).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use tokio::sync::Semaphore;

use super::caldav::{self, Fetched as Got, Member, RemoteCalendar};
use crate::dav::{self, AuthState, DavSession};
use super::feed;
use super::http::{codes, CalendarHttp, FetchFail, PrivateHosts};
use super::subscriptions::{next_after_failure, next_after_ok, now, MAX_EVENTS_PER_USER, MAX_SOURCES_PER_USER};
use crate::db;
use crate::secret_box::SecretBox;

pub const DEFAULT_REFRESH_MINUTES: i64 = 15;
/// Sync intervals offered (minutes).
pub const REFRESH_CHOICES: [i64; 6] = [15, 30, 60, 180, 360, 1440];
pub const MAX_PARALLEL: usize = 4;
const MAX_PARALLEL_PER_USER: usize = 2;
pub const MAX_OBJECTS_PER_CALENDAR: i64 = 20_000;
/// Raw objects kept per account.
pub const MAX_SOURCE_BYTES: i64 = 50 * 1024 * 1024;
pub const MAX_NAME_CHARS: usize = 200;
const MAX_LOGIN_CHARS: usize = 320;
const MAX_PASSWORD_BYTES: usize = 1024;
/// Objects expanded again after this long (the window moves).
const REEXPAND_AFTER_SECS: i64 = 7 * 24 * 3600;
const PARSE_TIMEOUT: Duration = Duration::from_secs(30);
const MANUAL_EVERY: Duration = Duration::from_secs(60);
const TICK: Duration = Duration::from_secs(60);
/// A refused password: no more tries until the user changes it.
const STOPPED_SECS: i64 = 10 * 365 * 24 * 3600;

pub mod api_codes {
    pub const UNAVAILABLE: &str = "CALDAV_UNAVAILABLE";
    /// Adding failed; `detail` is the fetch code (`auth`, `no_caldav`, `connect`...).
    pub const DISCOVERY: &str = "CALDAV_DISCOVERY";
    pub const LIMIT: &str = "CALDAV_LIMIT";
    pub const BUSY: &str = "CALDAV_BUSY";
    /// Contacts could not be turned on; `detail` is the fetch code (`no_carddav`, `auth`...).
    pub const CONTACTS: &str = "CARDDAV_DISCOVERY";
    /// The account's password is refused: enter a new one before turning Contacts on.
    pub const NEEDS_AUTH: &str = "CALDAV_NEEDS_AUTH";
    /// Turning off the last of calendars and contacts.
    pub const LAST_SERVICE: &str = "CALDAV_LAST_SERVICE";
}

/// Palette colours handed out to calendars without one of their own.
const ROTATION: [&str; 8] = ["blue", "green", "purple", "orange", "teal", "pink", "red", "yellow"];

pub struct CalDavAccounts {
    pub(crate) http: CalendarHttp,
    pub(crate) secrets: SecretBox,
    pub(crate) pool: Arc<db::pool::DbPoolManager>,
    users: Mutex<HashSet<String>>,
    running: Mutex<HashSet<(String, i64)>>,
    slots: Semaphore,
    manual: Mutex<HashMap<(String, i64), Instant>>,
}

static GLOBAL: OnceLock<Arc<CalDavAccounts>> = OnceLock::new();

pub fn global() -> Option<&'static Arc<CalDavAccounts>> {
    GLOBAL.get()
}

/// Set up the service (not in demo mode) and start the scheduler.
pub async fn init(config: &crate::config::AppConfig, pool: Arc<db::pool::DbPoolManager>) -> Result<(), String> {
    if config.demo.mode {
        return Ok(());
    }
    let policy = PrivateHosts::parse(&config.calendar_allowed_private_hosts)?;
    let key = crate::link_proxy::load_or_create_key_file(&config.data_dir, "calendar_source.key")?;
    let svc = Arc::new(CalDavAccounts::new(CalendarHttp::new(policy)?, SecretBox::derive(&key, "calendar-source-secret", false), pool));
    let _ = GLOBAL.set(Arc::clone(&svc));
    svc.start(&config.data_dir).await;
    Ok(())
}

pub(crate) fn url_aad(user_hash: &str, id: i64) -> String {
    format!("calendar-source|{user_hash}|{id}")
}

pub(crate) fn password_aad(user_hash: &str, id: i64) -> String {
    format!("calendar-source-password|{user_hash}|{id}")
}

/// A calendar's identity across listings: origin and decoded path.
pub(crate) fn calendar_key(url: &str) -> String {
    match url::Url::parse(url) {
        Ok(u) => format!("{}{}", dav::origin_of(&u), dav::path_key(u.path())),
        Err(_) => url.to_string(),
    }
}

// ---------------------------------------------------------------------------
// Views and checks
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct CalendarView {
    pub id: i64,
    pub name: String,
    pub color: String,
    pub visible: bool,
    pub reminder_minutes: Option<i64>,
    pub events: i64,
    /// The server lets you change it: its events are written from Rave (`edit`).
    pub can_write: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct AccountView {
    pub id: i64,
    pub name: String,
    pub username: String,
    /// The server's host (the URL is not sent back).
    pub host: String,
    pub preset: Option<String>,
    /// ok | error | pending | needs_auth
    pub status: String,
    pub last_ok_at: Option<i64>,
    pub last_attempt_at: Option<i64>,
    pub error: Option<String>,
    pub error_detail: Option<String>,
    /// `skipped:<n>`, `unknown_zone:<tzid>`, `truncated` (comma-separated).
    pub warning: Option<String>,
    pub refresh_minutes: i64,
    pub next_sync_at: i64,
    pub refreshing: bool,
    /// The Calendars switch: off, only the address books are used.
    pub calendars_enabled: bool,
    pub calendars: Vec<CalendarView>,
    /// The account's address books (`contacts`): the switch, how the last sync went.
    pub contacts: contacts::ContactsView,
    /// The account's task lists (`crate::tasks::caldav`).
    pub tasks: crate::tasks::caldav::TasksView,
}

/// What a user can change on an account.
#[derive(Debug, Default, Clone)]
pub struct AccountChanges {
    pub name: Option<String>,
    pub refresh_minutes: Option<i64>,
}

/// What a user can change on one of its calendars.
#[derive(Debug, Default, Clone)]
pub struct CalendarChanges {
    pub color: Option<String>,
    pub visible: Option<bool>,
    pub reminder_minutes: Option<Option<i64>>,
}

pub fn check_refresh(m: Option<i64>) -> Result<(), &'static str> {
    if m.is_some_and(|m| !REFRESH_CHOICES.contains(&m)) {
        return Err("refresh_minutes");
    }
    Ok(())
}

pub fn check_calendar_changes(c: &CalendarChanges) -> Result<(), &'static str> {
    super::subscriptions::check_changes(&super::subscriptions::Changes {
        color: c.color.clone(),
        reminder_minutes: c.reminder_minutes,
        ..Default::default()
    })
}

/// A user name and password as accepted.
pub fn check_credentials(login: &str, password: &str) -> Result<(), &'static str> {
    if login.trim().is_empty() || login.chars().count() > MAX_LOGIN_CHARS || login.chars().any(char::is_control) {
        return Err("username");
    }
    if password.is_empty() || password.len() > MAX_PASSWORD_BYTES || password.chars().any(|c| c == '\r' || c == '\n') {
        return Err("password");
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Database
// ---------------------------------------------------------------------------

fn calendars_of(conn: &Connection, source: i64) -> Result<Vec<CalendarView>, String> {
    let mut st = conn
        .prepare(
            "SELECT c.id, c.name, c.color, c.visible, c.reminder_minutes, (SELECT COUNT(*) FROM cal_events e WHERE e.calendar_id = c.id), c.can_write
             FROM cal_calendars c WHERE c.source_id = ?1 ORDER BY c.name COLLATE NOCASE, c.id",
        )
        .map_err(|e| e.to_string())?;
    st.query_map([source], |r| {
        Ok(CalendarView {
            id: r.get(0)?,
            name: r.get(1)?,
            color: r.get(2)?,
            visible: r.get::<_, i64>(3)? != 0,
            reminder_minutes: r.get(4)?,
            events: r.get(5)?,
            can_write: r.get::<_, i64>(6)? != 0,
        })
    })
    .map_err(|e| e.to_string())?
    .collect::<Result<_, _>>()
    .map_err(|e| e.to_string())
}

const VIEW_SQL: &str = "SELECT id, name, COALESCE(login, ''), host, preset, status, last_ok_at, last_attempt_at, last_error, last_error_detail,
        last_warning, refresh_minutes, next_sync_at, calendars FROM cal_sources WHERE kind = 'caldav'";

fn row_to_view(r: &rusqlite::Row<'_>) -> rusqlite::Result<AccountView> {
    Ok(AccountView {
        id: r.get(0)?,
        name: r.get(1)?,
        username: r.get(2)?,
        host: r.get(3)?,
        preset: r.get(4)?,
        status: r.get(5)?,
        last_ok_at: r.get(6)?,
        last_attempt_at: r.get(7)?,
        error: r.get(8)?,
        error_detail: r.get(9)?,
        warning: r.get(10)?,
        refresh_minutes: r.get(11)?,
        next_sync_at: r.get(12)?,
        refreshing: false,
        calendars_enabled: r.get::<_, i64>(13)? != 0,
        calendars: Vec::new(),
        contacts: contacts::ContactsView::default(),
        tasks: crate::tasks::caldav::TasksView::default(),
    })
}

pub fn list(conn: &Connection) -> Result<Vec<AccountView>, String> {
    let mut st = conn.prepare(&format!("{VIEW_SQL} ORDER BY name COLLATE NOCASE, id")).map_err(|e| e.to_string())?;
    let mut out: Vec<AccountView> =
        st.query_map([], row_to_view).map_err(|e| e.to_string())?.collect::<Result<_, _>>().map_err(|e| e.to_string())?;
    for a in &mut out {
        a.calendars = calendars_of(conn, a.id)?;
        a.contacts = contacts::view(conn, a.id)?;
        a.tasks = crate::tasks::caldav::view(conn, a.id)?;
    }
    Ok(out)
}

pub fn get(conn: &Connection, id: i64) -> Result<Option<AccountView>, String> {
    let Some(mut a) = conn.query_row(&format!("{VIEW_SQL} AND id = ?1"), [id], row_to_view).optional().map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    a.calendars = calendars_of(conn, id)?;
    a.contacts = contacts::view(conn, id)?;
    a.tasks = crate::tasks::caldav::view(conn, id)?;
    Ok(Some(a))
}

pub fn has_accounts(conn: &Connection) -> bool {
    conn.query_row("SELECT EXISTS (SELECT 1 FROM cal_sources WHERE kind = 'caldav')", [], |r| r.get::<_, i64>(0)).is_ok_and(|n| n != 0)
}

/// What a new account is saved with.
pub struct NewAccount {
    pub name: String,
    pub host: String,
    pub login: String,
    pub preset: Option<String>,
    pub refresh_minutes: i64,
    pub home: String,
    pub origins: Vec<String>,
    pub auth: Option<&'static str>,
    pub calendars: Vec<RemoteCalendar>,
}

/// Save a discovered account; `seal` gives (sealed URL, sealed password) for the new id.
pub fn insert(conn: &Connection, a: &NewAccount, seal: impl Fn(i64) -> (Vec<u8>, Vec<u8>)) -> Result<i64, String> {
    let n: i64 = conn.query_row("SELECT COUNT(*) FROM cal_sources", [], |r| r.get(0)).map_err(|e| e.to_string())?;
    if n >= MAX_SOURCES_PER_USER {
        return Err(api_codes::LIMIT.to_string());
    }
    let tx = crate::db::write_tx(conn).map_err(|e| e.to_string())?;
    tx.execute(
        "INSERT INTO cal_sources (kind, name, url_enc, host, refresh_minutes, login, home_url, origins, auth_scheme, preset)
         VALUES ('caldav', ?1, x'', ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            a.name,
            a.host,
            a.refresh_minutes,
            a.login,
            a.home,
            serde_json::to_string(&a.origins).unwrap_or_else(|_| "[]".into()),
            a.auth,
            a.preset
        ],
    )
    .map_err(|e| e.to_string())?;
    let id = tx.last_insert_rowid();
    let (url_enc, secret_enc) = seal(id);
    tx.execute("UPDATE cal_sources SET url_enc = ?2, secret_enc = ?3 WHERE id = ?1", params![id, url_enc, secret_enc]).map_err(|e| e.to_string())?;
    for (i, cal) in a.calendars.iter().enumerate() {
        insert_calendar(&tx, id, cal, i)?;
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(id)
}

fn insert_calendar(conn: &Connection, source: i64, cal: &RemoteCalendar, nth: usize) -> Result<(), String> {
    let color = cal.color.as_deref().map(super::store::nearest_color).unwrap_or(ROTATION[nth % ROTATION.len()]);
    conn.execute(
        "INSERT OR IGNORE INTO cal_calendars (source_id, remote_id, name, color, visible, writable, can_write, remote_color)
         VALUES (?1, ?2, ?3, ?4, 1, ?5, ?5, ?6)",
        params![source, cal.url.as_str(), cal.name, color, cal.can_write as i64, cal.color],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Change an account's name or interval. Returns whether it exists.
pub fn update(conn: &Connection, id: i64, c: &AccountChanges) -> Result<bool, String> {
    if get(conn, id)?.is_none() {
        return Ok(false);
    }
    if let Some(name) = &c.name {
        conn.execute("UPDATE cal_sources SET name = ?2 WHERE id = ?1", params![id, name]).map_err(|e| e.to_string())?;
    }
    if let Some(m) = c.refresh_minutes {
        let next = now() + m * 60;
        // A stopped account (password refused) stays stopped.
        conn.execute(
            "UPDATE cal_sources SET refresh_minutes = ?2,
                    next_sync_at = CASE WHEN status = 'needs_auth' THEN next_sync_at ELSE MIN(next_sync_at, ?3) END
             WHERE id = ?1",
            params![id, m, next],
        )
            .map_err(|e| e.to_string())?;
    }
    Ok(true)
}

/// A new password (and user name): the account runs again at once.
pub fn set_credentials(conn: &Connection, id: i64, login: &str, secret_enc: &[u8]) -> Result<bool, String> {
    let n = conn
        .execute(
            "UPDATE cal_sources SET login = ?2, secret_enc = ?3, status = 'pending', failures = 0, last_error = NULL,
                    last_error_detail = NULL, next_sync_at = 0
             WHERE id = ?1 AND kind = 'caldav'",
            params![id, login, secret_enc],
        )
        .map_err(|e| e.to_string())?;
    Ok(n > 0)
}

/// Change one calendar of an account. Returns whether it exists; shown
/// again: the account syncs at once.
pub fn update_calendar(conn: &Connection, source: i64, cal: i64, c: &CalendarChanges) -> Result<bool, String> {
    let exists: bool = conn
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM cal_calendars c JOIN cal_sources s ON s.id = c.source_id
                            WHERE c.id = ?2 AND s.id = ?1 AND s.kind = 'caldav')",
            params![source, cal],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    if !exists {
        return Ok(false);
    }
    if let Some(color) = &c.color {
        conn.execute("UPDATE cal_calendars SET color = ?2 WHERE id = ?1", params![cal, color]).map_err(|e| e.to_string())?;
    }
    if let Some(m) = c.reminder_minutes {
        conn.execute("UPDATE cal_calendars SET reminder_minutes = ?2 WHERE id = ?1", params![cal, m]).map_err(|e| e.to_string())?;
    }
    if let Some(v) = c.visible {
        conn.execute("UPDATE cal_calendars SET visible = ?2 WHERE id = ?1", params![cal, v as i64]).map_err(|e| e.to_string())?;
        if v {
            conn.execute("UPDATE cal_sources SET next_sync_at = 0 WHERE id = ?1 AND status != 'needs_auth'", [source]).map_err(|e| e.to_string())?;
        }
    }
    Ok(true)
}

/// Remove an account and everything Rave keeps of it (nothing changes on the server).
/// Forget an account's calendars and their events (nothing changes on the server).
fn remove_calendars(conn: &Connection, id: i64) -> Result<(), String> {
    let cals = "SELECT id FROM cal_calendars WHERE source_id = ?1";
    conn.execute(&format!("DELETE FROM cal_events WHERE calendar_id IN ({cals})"), [id]).map_err(|e| e.to_string())?;
    conn.execute(&format!("DELETE FROM cal_objects WHERE calendar_id IN ({cals})"), [id]).map_err(|e| e.to_string())?;
    conn.execute("DELETE FROM cal_calendars WHERE source_id = ?1", [id]).map_err(|e| e.to_string())?;
    Ok(())
}

/// Calendars off: forgotten in Rave, the switch off.
fn disable_calendars(conn: &Connection, id: i64) -> Result<(), String> {
    let tx = crate::db::write_tx(conn).map_err(|e| e.to_string())?;
    remove_calendars(&tx, id)?;
    tx.execute("UPDATE cal_sources SET calendars = 0, last_warning = NULL WHERE id = ?1", [id]).map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())
}

/// Calendars on: where they live (found again when it was not known), the
/// origins, the calendars listed; synced at once.
fn enable_calendars(conn: &Connection, id: i64, home: &str, origins: &[String], calendars: &[RemoteCalendar]) -> Result<(), String> {
    let tx = crate::db::write_tx(conn).map_err(|e| e.to_string())?;
    tx.execute(
        "UPDATE cal_sources SET calendars = 1, home_url = ?2, origins = ?3,
                next_sync_at = CASE WHEN status = 'needs_auth' THEN next_sync_at ELSE 0 END
         WHERE id = ?1",
        params![id, home, serde_json::to_string(origins).unwrap_or_else(|_| "[]".into())],
    )
    .map_err(|e| e.to_string())?;
    let n: usize = tx.query_row("SELECT COUNT(*) FROM cal_calendars WHERE source_id = ?1", [id], |r| r.get(0)).map_err(|e| e.to_string())?;
    for (i, c) in calendars.iter().enumerate() {
        insert_calendar(&tx, id, c, n + i)?;
    }
    tx.commit().map_err(|e| e.to_string())
}

#[cfg(test)]
pub fn delete(conn: &Connection, id: i64) -> Result<bool, String> {
    delete_keeping_tasks(conn, id, true)
}

/// Remove an account; its tasks stay in Rave as lists of its own (`keep_tasks`)
/// or are forgotten in Rave. Nothing changes on the server.
pub fn delete_keeping_tasks(conn: &Connection, id: i64, keep_tasks: bool) -> Result<bool, String> {
    let Some(account) = get(conn, id)? else {
        return Ok(false);
    };
    let tx = crate::db::write_tx(conn).map_err(|e| e.to_string())?;
    crate::tasks::store::release_source(&tx, "caldav", id, keep_tasks, &account.name)?;
    contacts::remove_books(&tx, id)?;
    remove_calendars(&tx, id)?;
    tx.execute("DELETE FROM cal_sources WHERE id = ?1", [id]).map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    Ok(true)
}

/// What a sync needs of the account.
pub(crate) struct Row {
    pub(crate) url_enc: Vec<u8>,
    pub(crate) secret_enc: Option<Vec<u8>>,
    pub(crate) login: String,
    pub(crate) home: String,
    pub(crate) origins: Vec<String>,
    pub(crate) auth: Option<String>,
    pub(crate) refresh_minutes: i64,
    pub(crate) failures: i64,
    pub(crate) zone: Option<String>,
    /// The Calendars switch is on (the calendars are synced).
    pub(crate) calendars: bool,
    /// The Contacts switch is on.
    pub(crate) contacts: bool,
    /// Where its address books live (found when Contacts was turned on).
    pub(crate) card_home: Option<String>,
    /// The Tasks switch is on (its VTODO lists are synced, `crate::tasks::caldav`).
    pub(crate) tasks: bool,
    pub(crate) preset: Option<String>,
}

pub(crate) fn load(conn: &Connection, id: i64) -> Result<Option<Row>, String> {
    let row = conn
        .query_row(
            "SELECT url_enc, secret_enc, COALESCE(login, ''), COALESCE(home_url, ''), COALESCE(origins, '[]'), auth_scheme, refresh_minutes, failures,
                    contacts, card_home_url, preset, calendars, tasks
             FROM cal_sources WHERE id = ?1 AND kind = 'caldav'",
            [id],
            |r| {
                Ok(Row {
                    url_enc: r.get(0)?,
                    secret_enc: r.get(1)?,
                    login: r.get(2)?,
                    home: r.get(3)?,
                    origins: serde_json::from_str(&r.get::<_, String>(4)?).unwrap_or_default(),
                    auth: r.get(5)?,
                    refresh_minutes: r.get(6)?,
                    failures: r.get(7)?,
                    zone: None,
                    contacts: r.get::<_, i64>(8)? != 0,
                    card_home: r.get(9)?,
                    preset: r.get(10)?,
                    calendars: r.get::<_, i64>(11)? != 0,
                    tasks: r.get::<_, i64>(12)? != 0,
                })
            },
        )
        .optional()
        .map_err(|e| e.to_string())?;
    Ok(row.map(|mut r| {
        r.zone = db::calendar::saved_time_zone(conn);
        r
    }))
}

/// A stored calendar as a sync needs it.
#[derive(Debug, Clone)]
struct CalRow {
    id: i64,
    url: String,
    visible: bool,
    sync_token: Option<String>,
    ctag: Option<String>,
    expanded_at: i64,
}

fn cal_rows(conn: &Connection, source: i64) -> Result<Vec<CalRow>, String> {
    let mut st = conn
        .prepare("SELECT id, remote_id, visible, sync_token, ctag, expanded_at FROM cal_calendars WHERE source_id = ?1 ORDER BY id")
        .map_err(|e| e.to_string())?;
    st.query_map([source], |r| {
        Ok(CalRow { id: r.get(0)?, url: r.get(1)?, visible: r.get::<_, i64>(2)? != 0, sync_token: r.get(3)?, ctag: r.get(4)?, expanded_at: r.get(5)? })
    })
    .map_err(|e| e.to_string())?
    .collect::<Result<_, _>>()
    .map_err(|e| e.to_string())
}

/// Follow the server's calendar list: new calendars added (shown), gone
/// ones removed with their events, names and write access updated.
fn apply_listing(conn: &Connection, source: i64, listed: &[RemoteCalendar]) -> Result<(), String> {
    let stored = cal_rows(conn, source)?;
    let listed_keys: HashMap<String, &RemoteCalendar> = listed.iter().map(|c| (calendar_key(c.url.as_str()), c)).collect();
    let tx = crate::db::write_tx(conn).map_err(|e| e.to_string())?;
    let mut have = HashSet::new();
    for row in &stored {
        let key = calendar_key(&row.url);
        match listed_keys.get(&key) {
            Some(cal) => {
                have.insert(key);
                tx.execute(
                    "UPDATE cal_calendars SET name = ?2, can_write = ?3, writable = ?3, remote_color = ?4 WHERE id = ?1",
                    params![row.id, cal.name, cal.can_write as i64, cal.color],
                )
                .map_err(|e| e.to_string())?;
            }
            None => {
                tx.execute("DELETE FROM cal_events WHERE calendar_id = ?1", [row.id]).map_err(|e| e.to_string())?;
                tx.execute("DELETE FROM cal_objects WHERE calendar_id = ?1", [row.id]).map_err(|e| e.to_string())?;
                tx.execute("DELETE FROM cal_calendars WHERE id = ?1", [row.id]).map_err(|e| e.to_string())?;
            }
        }
    }
    for (i, cal) in listed.iter().enumerate() {
        if !have.contains(&calendar_key(cal.url.as_str())) {
            insert_calendar(&tx, source, cal, stored.len() + i)?;
        }
    }
    tx.commit().map_err(|e| e.to_string())
}

fn stored_etags(conn: &Connection, cal: i64) -> Result<HashMap<String, Option<String>>, String> {
    let mut st = conn.prepare("SELECT href, etag FROM cal_objects WHERE calendar_id = ?1").map_err(|e| e.to_string())?;
    st.query_map([cal], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)))
        .map_err(|e| e.to_string())?
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())
}

fn stored_objects(conn: &Connection, cal: i64) -> Result<Vec<(String, String)>, String> {
    let mut st = conn.prepare("SELECT href, raw FROM cal_objects WHERE calendar_id = ?1").map_err(|e| e.to_string())?;
    st.query_map([cal], |r| Ok((r.get(0)?, r.get(1)?))).map_err(|e| e.to_string())?.collect::<Result<_, _>>().map_err(|e| e.to_string())
}

/// A fetched object and its instances.
#[derive(Debug)]
struct Upsert {
    /// Compared path ([`dav::path_key`]).
    href: String,
    /// The path as the server wrote it.
    path: String,
    etag: Option<String>,
    raw: String,
    events: Vec<feed::FeedEvent>,
}

/// What one calendar's sync brings, stored at once.
#[derive(Debug, Default)]
struct CalendarBatch {
    upserts: Vec<Upsert>,
    deletes: Vec<String>,
    /// Every object listed: anything else stored is gone.
    keep_only: Option<HashSet<String>>,
    /// Every stored object expanded again: (href key, instances).
    reexpanded: Option<Vec<(String, Vec<feed::FeedEvent>)>>,
    sync_token: Option<String>,
    ctag: Option<String>,
    skipped: usize,
}

fn insert_events(tx: &Connection, cal: i64, href: &str, events: &[feed::FeedEvent]) -> Result<(), String> {
    let mut ins = tx
        .prepare_cached(
            "INSERT OR IGNORE INTO cal_events (calendar_id, event_id, ical_uid, summary, description, location, start_time, end_time,
                 all_day, status, organizer, attendees, meeting_url, object_href, recurrence_id, rrule)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
        )
        .map_err(|e| e.to_string())?;
    for e in events {
        ins.execute(params![
            cal,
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
            href,
            e.occurrence,
            e.rule,
        ])
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Store a calendar's batch in one transaction (token included), within the limits.
fn store_batch(conn: &Connection, source: i64, cal: i64, b: &CalendarBatch, now: i64) -> Result<(), String> {
    let tx = crate::db::write_tx(conn).map_err(|e| e.to_string())?;
    let del_obj = |href: &str| -> Result<(), String> {
        tx.execute("DELETE FROM cal_events WHERE calendar_id = ?1 AND object_href = ?2", params![cal, href]).map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM cal_objects WHERE calendar_id = ?1 AND href = ?2", params![cal, href]).map_err(|e| e.to_string())?;
        Ok(())
    };
    if let Some(keep) = &b.keep_only {
        for href in stored_etags(&tx, cal)?.into_keys().filter(|h| !keep.contains(h)) {
            del_obj(&href)?;
        }
    }
    for href in &b.deletes {
        del_obj(href)?;
    }
    for Upsert { href, path, etag, raw, events } in &b.upserts {
        tx.execute("DELETE FROM cal_events WHERE calendar_id = ?1 AND object_href = ?2", params![cal, href]).map_err(|e| e.to_string())?;
        let uid = events.iter().find_map(|e| e.uid.clone());
        tx.execute(
            "INSERT INTO cal_objects (calendar_id, href, url_path, etag, ical_uid, raw) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (calendar_id, href) DO UPDATE SET url_path = excluded.url_path, etag = excluded.etag,
                 ical_uid = excluded.ical_uid, raw = excluded.raw",
            params![cal, href, path, etag, uid, raw],
        )
        .map_err(|e| e.to_string())?;
        insert_events(&tx, cal, href, events)?;
    }
    if let Some(all) = &b.reexpanded {
        tx.execute("DELETE FROM cal_events WHERE calendar_id = ?1", [cal]).map_err(|e| e.to_string())?;
        for (href, events) in all {
            insert_events(&tx, cal, href, events)?;
        }
        tx.execute("UPDATE cal_calendars SET expanded_at = ?2 WHERE id = ?1", params![cal, now]).map_err(|e| e.to_string())?;
    }
    // Limits: checked on the result, so the old copy stays when they are hit.
    let objects: i64 = tx.query_row("SELECT COUNT(*) FROM cal_objects WHERE calendar_id = ?1", [cal], |r| r.get(0)).map_err(|e| e.to_string())?;
    if objects > MAX_OBJECTS_PER_CALENDAR {
        return Err(codes::TOO_MANY_EVENTS.to_string());
    }
    let bytes: i64 = tx
        .query_row(
            "SELECT COALESCE(SUM(length(raw)), 0) FROM cal_objects WHERE calendar_id IN (SELECT id FROM cal_calendars WHERE source_id = ?1)",
            [source],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    if bytes > MAX_SOURCE_BYTES {
        return Err(codes::TOO_LARGE.to_string());
    }
    let events: i64 = tx.query_row("SELECT COUNT(*) FROM cal_events", [], |r| r.get(0)).map_err(|e| e.to_string())?;
    if events > MAX_EVENTS_PER_USER {
        return Err(codes::TOO_MANY_EVENTS.to_string());
    }
    tx.execute("UPDATE cal_calendars SET sync_token = ?2, ctag = ?3 WHERE id = ?1", params![cal, b.sync_token, b.ctag]).map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())
}

fn record_ok(conn: &Connection, id: i64, now: i64, refresh: i64, auth: Option<&str>, warning: &str) -> Result<(), String> {
    conn.execute(
        "UPDATE cal_sources SET status = 'ok', last_ok_at = ?2, last_attempt_at = ?2, failures = 0, last_error = NULL,
                last_error_detail = NULL, next_sync_at = ?3, last_warning = NULLIF(?4, ''), auth_scheme = COALESCE(?5, auth_scheme)
         WHERE id = ?1",
        params![id, now, next_after_ok(now, refresh), warning, auth],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn record_failure(conn: &Connection, id: i64, now: i64, refresh: i64, failures: i64, fail: &FetchFail) -> Result<(), String> {
    let failures = failures + 1;
    let (status, next) = if fail.code == codes::AUTH { ("needs_auth", now + STOPPED_SECS) } else { ("error", next_after_failure(now, refresh, failures, fail)) };
    conn.execute(
        "UPDATE cal_sources SET status = ?2, last_attempt_at = ?3, failures = ?4, last_error = ?5, last_error_detail = ?6, next_sync_at = ?7
         WHERE id = ?1",
        params![id, status, now, failures, fail.code, fail.detail, next],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Service
// ---------------------------------------------------------------------------

/// What the user gives to add an account.
pub struct AddInput {
    pub url: String,
    pub username: String,
    pub password: String,
    pub name: Option<String>,
    pub preset: Option<String>,
    pub refresh_minutes: Option<i64>,
    /// Sync the account's calendars (CalDAV).
    pub calendars: bool,
    /// Sync its address books (CardDAV).
    pub contacts: bool,
}

/// Why adding failed.
#[derive(Debug, PartialEq)]
pub enum AddError {
    Discovery(FetchFail),
    Limit,
    Internal(String),
}

impl CalDavAccounts {
    pub fn new(http: CalendarHttp, secrets: SecretBox, pool: Arc<db::pool::DbPoolManager>) -> Self {
        CalDavAccounts {
            http,
            secrets,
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

    pub fn seal_password(&self, user: &str, id: i64, password: &str) -> Vec<u8> {
        self.secrets.seal(&password_aad(user, id), password.as_bytes())
    }

    /// Where the calendar server of an email address may be (nothing sent
    /// with credentials).
    pub async fn probe(&self, email: &str) -> Option<(String, &'static str)> {
        caldav::probe(&self.http, email).await
    }

    /// Find the account's calendars, its address books or both (as asked),
    /// and save it; nothing is saved when one of them is not found. The
    /// caller then starts the first sync with [`Self::user_changed`].
    pub async fn add(self: &Arc<Self>, user: &str, input: AddInput) -> Result<i64, AddError> {
        let url = self.http.check_url(&input.url).map_err(AddError::Discovery)?;
        if !input.calendars && !input.contacts {
            return Err(AddError::Discovery(FetchFail::new(codes::BAD_URL).detail("nothing to sync")));
        }
        let (home, mut origins, mut auth, calendars) = if input.calendars {
            let found = caldav::discover(&self.http, url.as_str(), &input.username, &input.password).await.map_err(AddError::Discovery)?;
            (found.home.to_string(), found.origins, found.auth, found.calendars)
        } else {
            (String::new(), vec![dav::origin_of(&url)], AuthState::Unknown, Vec::new())
        };
        let books = if input.contacts {
            let session = DavSession::new(&self.http, &input.username, &input.password, origins.clone(), auth);
            let (card_home, books) = self.find_books(&session, &url, input.preset.as_deref()).await.map_err(AddError::Discovery)?;
            origins = session.origins();
            auth = session.auth();
            Some((card_home.to_string(), books))
        } else {
            None
        };
        let host = url.host_str().unwrap_or_default().to_string();
        let account = NewAccount {
            name: input.name.filter(|n| !n.is_empty()).unwrap_or_else(|| host.clone()),
            host,
            login: input.username.clone(),
            preset: input.preset,
            refresh_minutes: input.refresh_minutes.unwrap_or(DEFAULT_REFRESH_MINUTES),
            home,
            origins: origins.clone(),
            auth: auth.stored(),
            calendars,
        };
        let svc = Arc::clone(self);
        let (u, url_s, pass, with_calendars) = (user.to_string(), url.to_string(), input.password, input.calendars);
        let id = db::pool::with_user_db(&self.pool, user, move |c| {
            let id = insert(c, &account, |id| (svc.secrets.seal(&url_aad(&u, id), url_s.as_bytes()), svc.seal_password(&u, id, &pass)))?;
            if !with_calendars {
                c.execute("UPDATE cal_sources SET calendars = 0 WHERE id = ?1", [id]).map_err(|e| e.to_string())?;
            }
            if let Some((card_home, books)) = &books {
                contacts::enable(c, id, card_home, &origins, books)?;
            }
            Ok(id)
        })
        .await
        .map_err(|e| if e == api_codes::LIMIT { AddError::Limit } else { AddError::Internal(e) })?;
        Ok(id)
    }

    /// Turn an account's Calendars on (found again when not known; nothing
    /// saved when that fails) or off (its calendars forgotten in Rave). An
    /// account keeps its calendars or its contacts: both off is refused.
    pub async fn set_calendars(self: &Arc<Self>, user: &str, id: i64, on: bool) -> Result<(), contacts::EnableError> {
        use contacts::EnableError;
        let row = db::pool::with_user_db(&self.pool, user, move |c| load(c, id)).await.map_err(EnableError::Internal)?.ok_or(EnableError::NotFound)?;
        if !on {
            if !row.contacts && !row.tasks {
                return Err(EnableError::LastService);
            }
            return db::pool::with_user_db(&self.pool, user, move |c| disable_calendars(c, id)).await.map_err(EnableError::Internal);
        }
        let (password, account_url) = self.credentials(user, id, &row).await?;
        let session = DavSession::new(&self.http, &row.login, &password, row.origins.clone(), AuthState::from_stored(row.auth.as_deref()));
        let (home, calendars, origins) = match url::Url::parse(&row.home) {
            Ok(home) => {
                let listed = caldav::list_calendars(&session, &home, false).await.map_err(|f| self.discovery_failed(user, id, &row, f))?;
                (home.to_string(), listed, session.origins())
            }
            Err(_) => {
                let found =
                    caldav::discover(&self.http, account_url.as_str(), &row.login, &password).await.map_err(|f| self.discovery_failed(user, id, &row, f))?;
                let mut origins = row.origins.clone();
                for o in found.origins {
                    if !origins.contains(&o) {
                        origins.push(o);
                    }
                }
                (found.home.to_string(), found.calendars, origins)
            }
        };
        db::pool::with_user_db(&self.pool, user, move |c| enable_calendars(c, id, &home, &origins, &calendars)).await.map_err(EnableError::Internal)
    }

    /// A discovery that failed: a refused password stops the account, as in a sync.
    fn discovery_failed(self: &Arc<Self>, user: &str, id: i64, row: &Row, f: FetchFail) -> contacts::EnableError {
        if f.code == codes::AUTH {
            let (this, user, fail) = (Arc::clone(self), user.to_string(), f.clone());
            let (refresh, failures) = (row.refresh_minutes, row.failures);
            tokio::spawn(async move {
                let now = now();
                let _ = db::pool::with_user_db(&this.pool, &user, move |c| record_failure(c, id, now, refresh, failures, &fail)).await;
            });
        }
        contacts::EnableError::Discovery(f)
    }

    async fn start(self: &Arc<Self>, data_dir: &str) {
        for user in db::pool::users_with_db(data_dir) {
            if db::pool::with_user_db(&self.pool, &user, |c| Ok(has_accounts(c))).await.unwrap_or(false) {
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

    /// The user's accounts changed: watch them and run what is due now.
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
            if !has_accounts(c) {
                return Ok(None);
            }
            let mut st = c
                .prepare("SELECT id FROM cal_sources WHERE kind = 'caldav' AND next_sync_at <= ?1 ORDER BY next_sync_at LIMIT 20")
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
                    tracing::debug!(source = id, error = %e, "CalDAV account not synced");
                }
                this.release(&user, id);
            });
        }
    }

    pub(crate) fn claim(&self, user: &str, id: i64) -> bool {
        self.running.lock().unwrap().insert((user.to_string(), id))
    }

    pub(crate) fn release(&self, user: &str, id: i64) {
        self.running.lock().unwrap().remove(&(user.to_string(), id));
    }

    /// "Refresh now": at once, at most once a minute. `Err`: busy.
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

    pub(crate) async fn failed(&self, user: &str, id: i64, row: &Row, fail: &FetchFail) {
        let (refresh, failures, fail) = (row.refresh_minutes, row.failures, fail.clone());
        let now = now();
        let _ = db::pool::with_user_db(&self.pool, user, move |c| {
            record_failure(c, id, now, refresh, failures, &fail)?;
            // The server not reached at all: the tasks were not synced
            // either, whichever part of the sync found out.
            crate::tasks::caldav::record_unreached(c, id, &fail)
        })
        .await;
    }

    /// Sync one account (claimed by the caller).
    pub(crate) async fn sync_claimed(&self, user: &str, id: i64) -> Result<(), String> {
        let Some(row) = db::pool::with_user_db(&self.pool, user, move |c| load(c, id)).await? else {
            return Err("gone".into());
        };
        let password = row.secret_enc.as_deref().and_then(|s| self.secrets.open(&password_aad(user, id), s)).map(|(p, _)| p);
        let url_ok = self.secrets.open(&url_aad(user, id), &row.url_enc).is_some();
        let home = url::Url::parse(&row.home).ok();
        let (Some(password), true, true) = (password, url_ok, home.is_some() || (!row.calendars && !row.tasks)) else {
            let fail = FetchFail::new(codes::AUTH).detail("unreadable");
            self.failed(user, id, &row, &fail).await;
            return Err(fail.to_string());
        };
        let password = String::from_utf8_lossy(&password).into_owned();
        let session = DavSession::new(&self.http, &row.login, &password, row.origins.clone(), AuthState::from_stored(row.auth.as_deref()));
        match self.sync_session(user, id, &row, &session, home.as_ref()).await {
            Ok(warning) => {
                let (refresh, auth) = (row.refresh_minutes, session.auth().stored());
                let now = now();
                db::pool::with_user_db(&self.pool, user, move |c| record_ok(c, id, now, refresh, auth, &warning)).await
            }
            Err(fail) => {
                self.failed(user, id, &row, &fail).await;
                Err(fail.to_string())
            }
        }
    }

    /// List the calendars, then sync each shown one. Returns the warning.
    async fn sync_session(&self, user: &str, id: i64, row: &Row, session: &DavSession<'_>, home: Option<&url::Url>) -> Result<String, FetchFail> {
        let mut warnings: Vec<String> = Vec::new();
        if let (true, Some(home)) = (row.calendars, home) {
            self.sync_calendars(user, id, row, session, home, &mut warnings).await?;
        }
        if row.contacts {
            self.sync_contacts(user, id, row, session).await?;
        }
        if let (true, Some(home)) = (row.tasks, home) {
            self.sync_tasks(user, id, row, session, home).await?;
        }
        warnings.sort();
        warnings.dedup();
        Ok(warnings.join(","))
    }

    /// The account's calendars listed, then each shown one synced.
    async fn sync_calendars(&self, user: &str, id: i64, row: &Row, session: &DavSession<'_>, home: &url::Url, warnings: &mut Vec<String>) -> Result<(), FetchFail> {
        let internal = |e: String| FetchFail::new(codes::HTTP_STATUS).detail(e);
        let listed = caldav::list_calendars(session, home, false).await?;
        let listed_by_key: HashMap<String, RemoteCalendar> = listed.iter().map(|c| (calendar_key(c.url.as_str()), c.clone())).collect();
        db::pool::with_user_db(&self.pool, user, move |c| apply_listing(c, id, &listed)).await.map_err(internal)?;
        let cals = db::pool::with_user_db(&self.pool, user, move |c| cal_rows(c, id)).await.map_err(internal)?;
        let prefer = row.zone.as_deref().and_then(|z| z.parse::<chrono_tz::Tz>().ok());
        let mut skipped = 0;
        for cal in cals.into_iter().filter(|c| c.visible) {
            let Some(remote) = listed_by_key.get(&calendar_key(&cal.url)) else { continue };
            let batch = self.sync_calendar(user, session, &cal, remote, prefer, warnings).await?;
            skipped += batch.skipped;
            let now = now();
            let cal_id = cal.id;
            db::pool::with_user_db(&self.pool, user, move |c| store_batch(c, id, cal_id, &batch, now)).await.map_err(|e| match e.as_str() {
                codes::TOO_MANY_EVENTS => FetchFail::new(codes::TOO_MANY_EVENTS),
                codes::TOO_LARGE => FetchFail::new(codes::TOO_LARGE).detail("account"),
                _ => internal(e),
            })?;
        }
        if skipped > 0 {
            warnings.push(format!("skipped:{skipped}"));
        }
        Ok(())
    }

    /// What changed in one calendar, fetched and expanded (not stored yet).
    async fn sync_calendar(
        &self,
        user: &str,
        session: &DavSession<'_>,
        cal: &CalRow,
        remote: &RemoteCalendar,
        prefer: Option<chrono_tz::Tz>,
        warnings: &mut Vec<String>,
    ) -> Result<CalendarBatch, FetchFail> {
        let internal = |e: String| FetchFail::new(codes::HTTP_STATUS).detail(e);
        let cal_id = cal.id;
        let known = db::pool::with_user_db(&self.pool, user, move |c| stored_etags(c, cal_id)).await.map_err(internal)?;
        let now = now();
        let reexpand = now - cal.expanded_at > REEXPAND_AFTER_SECS;
        let mut batch = CalendarBatch { sync_token: cal.sync_token.clone(), ctag: remote.ctag.clone(), ..CalendarBatch::default() };

        let changed = |m: &Member| m.etag.is_none() || known.get(&m.key) != Some(&m.etag);
        // sync-collection when offered; a server that offers it and then
        // refuses the first report is read the other way.
        let mut synced = None;
        if remote.sync_supported || cal.sync_token.is_some() {
            match caldav::sync_collection(session, &remote.url, cal.sync_token.as_deref()).await {
                Ok(c) => synced = Some(c),
                Err(f) if cal.sync_token.is_none() && matches!(f.code, codes::HTTP_STATUS | codes::DENIED | codes::NOT_FOUND | codes::BAD_RESPONSE) => {}
                Err(f) => return Err(f),
            }
        }
        let wanted: Vec<Member> = if let Some(changes) = synced {
            batch.sync_token = changes.token.clone();
            batch.deletes = changes.deleted;
            if changes.full {
                batch.keep_only = Some(changes.changed.iter().map(|m| m.key.clone()).collect());
            }
            changes.changed.into_iter().filter(changed).collect()
        } else if remote.ctag.is_some() && remote.ctag == cal.ctag && !reexpand {
            Vec::new()
        } else {
            let members = caldav::list_etags(session, &remote.url).await?;
            batch.keep_only = Some(members.iter().map(|m| m.key.clone()).collect());
            members.into_iter().filter(changed).collect()
        };
        if wanted.len() as i64 > MAX_OBJECTS_PER_CALENDAR {
            return Err(FetchFail::new(codes::TOO_MANY_EVENTS));
        }
        let fetched = if wanted.is_empty() { Vec::new() } else { caldav::multiget(session, &remote.url, &wanted, crate::dav::collection::fetch_budget(MAX_SOURCE_BYTES)).await? };
        let paths: HashMap<&str, String> = wanted.iter().map(|m| (m.key.as_str(), m.url.path().to_string())).collect();
        let mut bodies = Vec::new();
        for (key, got) in fetched {
            match got {
                Got::Object { etag, data } => bodies.push((key.clone(), paths.get(key.as_str()).cloned().unwrap_or_default(), etag, data)),
                Got::Gone => batch.deletes.push(key),
                Got::Skipped => batch.skipped += 1,
            }
        }
        // The stored objects, when the window moved (expanded together with the new ones).
        let old = if reexpand {
            let changed: HashSet<String> = bodies.iter().map(|b| b.0.clone()).chain(batch.deletes.iter().cloned()).collect();
            let keep = batch.keep_only.clone();
            let all = db::pool::with_user_db(&self.pool, user, move |c| stored_objects(c, cal_id)).await.map_err(internal)?;
            Some(all.into_iter().filter(|(h, _)| !changed.contains(h) && keep.as_ref().is_none_or(|k| k.contains(h))).collect::<Vec<_>>())
        } else {
            None
        };
        let parse = tokio::task::spawn_blocking(move || {
            let now = chrono::Utc::now();
            let mut unknown = Vec::new();
            let mut truncated = false;
            let mut expand = |raw: &str| -> Option<Vec<feed::FeedEvent>> {
                let p = feed::parse_feed(raw, now, prefer).ok()?;
                unknown.extend(p.unknown_zones);
                truncated |= p.truncated;
                Some(p.events)
            };
            let new: Vec<_> = bodies.into_iter().map(|(k, path, etag, raw)| {
                let events = expand(&raw);
                (k, path, etag, raw, events)
            }).collect();
            let old: Option<Vec<(String, Vec<feed::FeedEvent>)>> =
                old.map(|o| o.into_iter().map(|(h, raw)| { let ev = expand(&raw).unwrap_or_default(); (h, ev) }).collect());
            (new, old, unknown, truncated)
        });
        let (new, old, unknown, truncated) = match tokio::time::timeout(PARSE_TIMEOUT, parse).await {
            Ok(Ok(r)) => r,
            _ => return Err(FetchFail::new(codes::NOT_CALENDAR).detail("unreadable")),
        };
        for (k, path, etag, raw, events) in new {
            match events {
                Some(events) => batch.upserts.push(Upsert { href: k, path, etag, raw, events }),
                // Not iCalendar: kept out (counted), the rest goes on.
                None => batch.skipped += 1,
            }
        }
        if let Some(mut old) = old {
            old.extend(batch.upserts.iter().map(|u| (u.href.clone(), u.events.clone())));
            batch.reexpanded = Some(old);
        }
        warnings.extend(unknown.into_iter().map(|z| format!("unknown_zone:{}", z.replace(',', " "))));
        if truncated {
            warnings.push("truncated".into());
        }
        Ok(batch)
    }
}

/// Changing events in these calendars (a child module: it uses the
/// account's session and storage).
#[path = "caldav_edit.rs"]
pub mod edit;

/// The account's CardDAV address books and the contacts made from them.
pub use crate::contacts::address_books as contacts;

#[cfg(test)]
#[path = "caldav_tests.rs"]
pub(crate) mod tests;
