use chrono::{DateTime, Datelike, Duration, NaiveDate, NaiveDateTime};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

// ---------------------------------------------------------------------------
// Structs
// ---------------------------------------------------------------------------

/// A calendar event record, mirroring the `calendar_events` table.
#[derive(Debug, Clone, Serialize)]
pub struct CalendarEvent {
    pub id: String,
    pub title: String,
    pub description: String,
    pub location: String,
    pub start_time: String,
    pub end_time: String,
    pub all_day: bool,
    pub recurrence_rule: Option<String>,
    pub attendees: String,
    pub organizer: String,
    pub status: String,
    pub source: String,
    pub source_uid: Option<String>,
    pub source_message_uid: Option<i64>,
    pub source_message_folder: Option<String>,
    pub meeting_url: Option<String>,
    pub color: Option<String>,
    pub reminder_minutes: Option<i64>,
    /// IANA zone of floating start/end times (V079), when known.
    pub time_zone: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    /// The series this is an occurrence of: the master's id for Rave's own
    /// calendar, Google's `recurringEventId` for a Google instance.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub series_id: Option<String>,
    /// The occurrence's original start as stored (RECURRENCE-ID), for an
    /// occurrence of a series in Rave's own calendar.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recurrence_id: Option<String>,
    /// Someone else organizes this (Google) event and guests may not change
    /// it: only your answer and deleting your copy are possible.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub guest_copy: bool,
    /// Removed occurrences of a master (JSON array of stored starts).
    #[serde(skip)]
    pub exdates: Option<String>,
    /// Your answer to an invitation in another calendar (accepted,
    /// tentative, declined, needsAction): present when you can answer it there.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub my_response: Option<String>,
}

/// Fields for creating a new calendar event.
#[derive(Debug, Deserialize)]
pub struct CreateEvent {
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub location: String,
    pub start_time: String,
    pub end_time: String,
    #[serde(default)]
    pub all_day: bool,
    pub recurrence_rule: Option<String>,
    #[serde(default = "default_attendees")]
    pub attendees: String,
    #[serde(default)]
    pub organizer: String,
    #[serde(default = "default_status")]
    pub status: String,
    #[serde(default = "default_source")]
    pub source: String,
    pub source_uid: Option<String>,
    pub source_message_uid: Option<i64>,
    pub source_message_folder: Option<String>,
    pub meeting_url: Option<String>,
    pub color: Option<String>,
    pub reminder_minutes: Option<i64>,
    /// IANA zone of floating start/end times. Set by the server (the request's
    /// `time_zone`, an imported TZID), never read from the event JSON.
    #[serde(skip)]
    pub time_zone: Option<String>,
}

fn default_attendees() -> String {
    "[]".to_string()
}

fn default_status() -> String {
    "confirmed".to_string()
}

fn default_source() -> String {
    "manual".to_string()
}

/// Fields for updating an existing calendar event. All optional.
#[derive(Debug, Default, Deserialize)]
pub struct UpdateEvent {
    pub title: Option<String>,
    pub description: Option<String>,
    pub location: Option<String>,
    pub start_time: Option<String>,
    pub end_time: Option<String>,
    pub all_day: Option<bool>,
    pub recurrence_rule: Option<String>,
    pub attendees: Option<String>,
    pub organizer: Option<String>,
    pub status: Option<String>,
    pub meeting_url: Option<String>,
    pub color: Option<String>,
    pub reminder_minutes: Option<i64>,
    /// See `CreateEvent::time_zone`.
    #[serde(skip)]
    pub time_zone: Option<String>,
}

/// Calendar settings record, mirroring the `calendar_settings` table.
#[derive(Debug, Clone, Serialize)]
pub struct CalendarSettings {
    pub default_view: String,
    pub week_starts_on: i64,
    pub working_hours_start: String,
    pub working_hours_end: String,
    pub time_format: String,
    pub zoom_link: String,
    pub teams_link: String,
    pub meet_link: String,
    pub caldav_url: String,
    pub caldav_username: String,
    pub caldav_enabled: bool,
    pub updated_at: String,
    /// Show ISO week numbers in the month and week views.
    pub show_week_numbers: bool,
}

/// Fields for updating calendar settings. All optional.
#[derive(Debug, Default, Deserialize)]
pub struct UpdateCalendarSettings {
    pub default_view: Option<String>,
    pub week_starts_on: Option<i64>,
    pub working_hours_start: Option<String>,
    pub working_hours_end: Option<String>,
    pub time_format: Option<String>,
    pub zoom_link: Option<String>,
    pub teams_link: Option<String>,
    pub meet_link: Option<String>,
    pub caldav_url: Option<String>,
    pub caldav_username: Option<String>,
    pub caldav_password: Option<String>,
    pub caldav_enabled: Option<bool>,
    #[serde(default)]
    pub show_week_numbers: Option<bool>,
}

/// A meeting template record.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MeetingTemplate {
    pub id: i64,
    pub name: String,
    pub url_template: String,
    pub icon: String,
    pub is_default: bool,
    pub created_at: String,
}

// ---------------------------------------------------------------------------
// Row mappers
// ---------------------------------------------------------------------------

const EVENT_SELECT_COLS: &str = "id, title, description, location, start_time, end_time, \
    all_day, recurrence_rule, attendees, organizer, status, source, source_uid, \
    source_message_uid, source_message_folder, meeting_url, color, reminder_minutes, \
    created_at, updated_at, time_zone, series_id, recurrence_id, exdates";

fn row_to_event(row: &rusqlite::Row<'_>) -> rusqlite::Result<CalendarEvent> {
    let all_day_int: i32 = row.get(6)?;
    Ok(CalendarEvent {
        id: row.get(0)?,
        title: row.get(1)?,
        description: row.get(2)?,
        location: row.get(3)?,
        start_time: row.get(4)?,
        end_time: row.get(5)?,
        all_day: all_day_int != 0,
        recurrence_rule: row.get(7)?,
        attendees: row.get(8)?,
        organizer: row.get(9)?,
        status: row.get(10)?,
        source: row.get(11)?,
        source_uid: row.get(12)?,
        source_message_uid: row.get(13)?,
        source_message_folder: row.get(14)?,
        // Checked again on the way out: rows stored before links were checked.
        meeting_url: row.get::<_, Option<String>>(15)?.and_then(|u| crate::calendar::safe_link(&u, false)),
        color: row.get(16)?,
        reminder_minutes: row.get(17)?,
        created_at: row.get(18)?,
        updated_at: row.get(19)?,
        time_zone: row.get(20)?,
        series_id: row.get(21)?,
        recurrence_id: row.get(22)?,
        guest_copy: false,
        exdates: row.get(23)?,
        my_response: None,
    })
}

fn row_to_settings(row: &rusqlite::Row<'_>) -> rusqlite::Result<CalendarSettings> {
    let caldav_enabled_int: i32 = row.get(10)?;
    Ok(CalendarSettings {
        default_view: row.get(0)?,
        week_starts_on: row.get(1)?,
        working_hours_start: row.get(2)?,
        working_hours_end: row.get(3)?,
        time_format: row.get(4)?,
        zoom_link: row.get(5)?,
        teams_link: row.get(6)?,
        meet_link: row.get(7)?,
        caldav_url: row.get(8)?,
        caldav_username: row.get(9)?,
        caldav_enabled: caldav_enabled_int != 0,
        updated_at: row.get(11)?,
        show_week_numbers: row.get::<_, i64>(12)? != 0,
    })
}

fn row_to_template(row: &rusqlite::Row<'_>) -> rusqlite::Result<MeetingTemplate> {
    let is_default_int: i32 = row.get(4)?;
    Ok(MeetingTemplate {
        id: row.get(0)?,
        name: row.get(1)?,
        url_template: row.get(2)?,
        icon: row.get(3)?,
        is_default: is_default_int != 0,
        created_at: row.get(5)?,
    })
}

// ---------------------------------------------------------------------------
// Public API — Events
// ---------------------------------------------------------------------------

/// List events in the given time range (inclusive start, inclusive end).
pub fn list_events(
    conn: &Connection,
    start: &str,
    end: &str,
) -> Result<Vec<CalendarEvent>, String> {
    let sql = format!(
        "SELECT {EVENT_SELECT_COLS} FROM calendar_events
         WHERE (end_time >= ?1 OR recurrence_rule IS NOT NULL) AND start_time <= ?2
         ORDER BY start_time ASC"
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| format!("Failed to prepare list_events: {e}"))?;
    let rows = stmt
        .query_map(params![start, end], row_to_event)
        .map_err(|e| format!("Failed to query events: {e}"))?;

    let mut events = Vec::new();
    for row in rows {
        events.push(row.map_err(|e| format!("Failed to read event row: {e}"))?);
    }
    let skip = series_exceptions(conn)?;
    let mut events = expand_recurring(events, start, end, &skip);
    // A changed occurrence shows its series' rule, as the others do.
    let rules: std::collections::HashMap<String, String> = events
        .iter()
        .filter(|e| e.series_id.is_some())
        .filter_map(|e| e.series_id.clone())
        .collect::<std::collections::HashSet<_>>()
        .into_iter()
        .filter_map(|sid| series_rule(conn, &sid).map(|r| (sid, r)))
        .collect();
    for e in events.iter_mut().filter(|e| e.recurrence_rule.is_none()) {
        if let Some(rule) = e.series_id.as_ref().and_then(|sid| rules.get(sid)) {
            e.recurrence_rule = Some(rule.clone());
        }
    }
    Ok(events)
}

/// The rule of a master in Rave's own calendar.
fn series_rule(conn: &Connection, id: &str) -> Option<String> {
    conn.query_row("SELECT recurrence_rule FROM calendar_events WHERE id = ?1", params![id], |r| r.get(0)).ok().flatten()
}

/// Occurrences of each series that are not expanded: removed ones (the
/// master's `exdates`) and changed ones (override rows, shown as themselves).
/// Keyed by the master's id; the times are the original starts.
pub(crate) fn series_exceptions(conn: &Connection) -> Result<SeriesExceptions, String> {
    let mut out: SeriesExceptions = std::collections::HashMap::new();
    let mut st = conn
        .prepare(
            "SELECT series_id, recurrence_id, NULL FROM calendar_events WHERE series_id IS NOT NULL AND recurrence_id IS NOT NULL
             UNION ALL
             SELECT id, NULL, exdates FROM calendar_events WHERE exdates IS NOT NULL AND exdates != '[]'",
        )
        .map_err(|e| format!("Failed to prepare series_exceptions: {e}"))?;
    let rows = st
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, Option<String>>(2)?)))
        .map_err(|e| format!("Failed to query series exceptions: {e}"))?;
    for row in rows {
        let (series, rid, exdates) = row.map_err(|e| format!("Failed to read series exception: {e}"))?;
        let times = rid.into_iter().chain(exdates.as_deref().map(parse_exdates).unwrap_or_default());
        let set = out.entry(series).or_default();
        set.extend(times.filter_map(|t| parse_stored_time(&t).map(|(t, _)| t)));
    }
    Ok(out)
}

/// Removed occurrences per master id (see [`series_exceptions`]).
pub(crate) type SeriesExceptions = std::collections::HashMap<String, std::collections::HashSet<NaiveDateTime>>;

/// A master's `exdates` column.
pub(crate) fn parse_exdates(json: &str) -> Vec<String> {
    serde_json::from_str(json).unwrap_or_default()
}

/// A stored time in an id: `2026-03-26T09:00:00` → `20260326T090000`.
pub(crate) fn compact_time(stored: &str) -> String {
    stored.chars().filter(|c| *c != '-' && *c != ':').collect()
}

/// [`compact_time`] back to the stored form.
fn stored_from_compact(c: &str) -> Option<String> {
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    let (date, rest) = (c.get(0..8)?, c.get(8..).unwrap_or(""));
    if !digits(date) {
        return None;
    }
    let d = format!("{}-{}-{}", &date[0..4], &date[4..6], &date[6..8]);
    let out = match rest.len() {
        0 => d,
        7 | 8 if rest.starts_with('T') && digits(&rest[1..7]) && (rest.len() == 7 || rest.ends_with('Z')) => {
            format!("{d}T{}:{}:{}{}", &rest[1..3], &rest[3..5], &rest[5..7], if rest.len() == 8 { "Z" } else { "" })
        }
        _ => return None,
    };
    parse_stored_time(&out).map(|_| out)
}

/// The id of one occurrence of a series in Rave's own calendar:
/// `<master id>_<original start, compact>` (also the id of its override row).
pub(crate) fn occurrence_id(master: &str, rid: &str) -> String {
    format!("{master}_{}", compact_time(rid))
}

/// An occurrence id split into the master's id and the original start as stored.
pub(crate) fn split_occurrence_id(id: &str) -> Option<(&str, String)> {
    let (master, rid) = id.rsplit_once('_')?;
    (!master.is_empty()).then_some(())?;
    Some((master, stored_from_compact(rid)?))
}

// ---------------------------------------------------------------------------
// Recurring event expansion
// ---------------------------------------------------------------------------

/// Work allowed for one series: iterations of the rule (not occurrences kept,
/// since a rule starting in 1970 or one with BYHOUR/BYMINUTE/BYSECOND can step
/// through millions of instants before reaching the window) and wall time.
const MAX_SERIES_ITERATIONS: usize = 50_000;
const MAX_SERIES_TIME: std::time::Duration = std::time::Duration::from_millis(50);
/// Wall time for all series of one listing together.
const MAX_LISTING_TIME: std::time::Duration = std::time::Duration::from_millis(500);
/// Occurrences kept per series and window.
const MAX_SERIES_OCCURRENCES: usize = 500;
/// Longest RRULE value expanded.
const MAX_RULE_LEN: usize = 1000;
/// Series starting outside these years are not expanded (chrono and rrule can
/// panic or spin at the extremes).
const SERIES_YEARS: std::ops::RangeInclusive<i32> = 1900..=2200;

/// How a stored time is written: a date (all-day), a floating local time
/// (`2026-03-06T09:00:00`, the zone is the reader's or `time_zone`) or UTC.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum TimeForm {
    Date,
    Floating,
    Utc,
}

/// A stored time as a naive date-time (wall clock for floating times, UTC for
/// UTC and offset times) and its form.
pub(crate) fn parse_stored_time(s: &str) -> Option<(NaiveDateTime, TimeForm)> {
    let s = s.trim();
    if s.len() == 10 && !s.contains('T') {
        let d = NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()?;
        return Some((d.and_hms_opt(0, 0, 0)?, TimeForm::Date));
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Some((dt.naive_utc(), TimeForm::Utc));
    }
    NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f")
        .or_else(|_| NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M"))
        .ok()
        .map(|dt| (dt, TimeForm::Floating))
}

pub(crate) fn format_stored_time(dt: NaiveDateTime, form: TimeForm) -> String {
    match form {
        TimeForm::Date => dt.format("%Y-%m-%d").to_string(),
        TimeForm::Floating => dt.format("%Y-%m-%dT%H:%M:%S").to_string(),
        TimeForm::Utc => dt.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
    }
}

/// Why a series was not (fully) expanded.
#[derive(Debug)]
pub(crate) enum ExpandError {
    /// The rule or start cannot be expanded; show the event as stored.
    Invalid(String),
}

/// Starts of a series' occurrences in `[lo, hi]`, as naive date-times in the
/// event's own form. The rule runs on wall-clock time: for a floating event
/// that keeps 09:00 at 09:00 across daylight saving changes in the reader's
/// (and the event's) zone; a UTC event recurs in UTC, as RFC 5545 defines.
///
/// Bounded by iterations and wall time per series and by `deadline` for the
/// whole listing; hitting a bound logs and returns what was found so far.
pub(crate) fn occurrence_starts(
    id: &str,
    rule: &str,
    start: NaiveDateTime,
    form: TimeForm,
    lo: NaiveDateTime,
    hi: NaiveDateTime,
    deadline: std::time::Instant,
) -> Result<Vec<NaiveDateTime>, ExpandError> {
    occurrence_starts_max(id, rule, start, form, (lo, hi), deadline, MAX_SERIES_OCCURRENCES)
}

/// [`occurrence_starts`] in `(lo, hi)` keeping at most `max` occurrences
/// (calendar subscriptions expand a wider window once per fetch).
pub(crate) fn occurrence_starts_max(
    id: &str,
    rule: &str,
    start: NaiveDateTime,
    form: TimeForm,
    (lo, hi): (NaiveDateTime, NaiveDateTime),
    deadline: std::time::Instant,
    max: usize,
) -> Result<Vec<NaiveDateTime>, ExpandError> {
    let rule = rule.trim();
    let rule = rule.strip_prefix("RRULE:").unwrap_or(rule);
    if rule.is_empty() || rule.len() > MAX_RULE_LEN || rule.contains(['\r', '\n']) {
        return Err(ExpandError::Invalid("rule empty, too long or several lines".into()));
    }
    if !SERIES_YEARS.contains(&start.year()) {
        return Err(ExpandError::Invalid(format!("start year {} out of range", start.year())));
    }
    // Run every form in UTC (no daylight saving, never the server's own zone)
    // and read the results back as wall-clock times. A floating UNTIL is read
    // the same way.
    let dtstart = match form {
        TimeForm::Date => format!("DTSTART;VALUE=DATE:{}", start.format("%Y%m%d")),
        TimeForm::Floating | TimeForm::Utc => format!("DTSTART:{}", start.format("%Y%m%dT%H%M%SZ")),
    };
    let rule = utc_until(rule);
    let set: rrule::RRuleSet = format!("{dtstart}\nRRULE:{rule}").parse().map_err(|e: rrule::RRuleError| ExpandError::Invalid(e.to_string()))?;
    let started = std::time::Instant::now();
    let mut out = Vec::new();
    for (i, dt) in set.limit().into_iter().enumerate() {
        let now = std::time::Instant::now();
        if i >= MAX_SERIES_ITERATIONS || now.duration_since(started) > MAX_SERIES_TIME || now > deadline {
            tracing::warn!(event = %id, iterations = i, "Recurring event: expansion budget used up, showing what was found");
            break;
        }
        let at = dt.naive_utc();
        let at = if form == TimeForm::Date { at.date().and_hms_opt(0, 0, 0).unwrap_or(at) } else { at };
        if at > hi {
            break;
        }
        if at >= lo {
            out.push(at);
            if out.len() >= max {
                break;
            }
        }
    }
    Ok(out)
}

/// A floating `UNTIL=20261231T235959` read as UTC like the start (rrule refuses
/// a floating UNTIL with a UTC start).
pub(crate) fn utc_until(rule: &str) -> String {
    rule.split(';')
        .map(|part| match part.split_once('=') {
            Some((k, v)) if k.eq_ignore_ascii_case("UNTIL") && v.len() == 15 && v.contains('T') => format!("{k}={v}Z"),
            _ => part.to_string(),
        })
        .collect::<Vec<_>>()
        .join(";")
}

/// Expand recurring events within [range_start, range_end].
///
/// Events without a recurrence_rule pass through unchanged. Events with one are
/// replaced by their occurrences inside the window (none when the series has
/// no occurrence there). When a series cannot be expanded the stored event is
/// shown if it lies in the window.
fn expand_recurring(
    events: Vec<CalendarEvent>,
    range_start: &str,
    range_end: &str,
    skip: &SeriesExceptions,
) -> Vec<CalendarEvent> {
    let deadline = std::time::Instant::now() + MAX_LISTING_TIME;
    let window = parse_stored_time(range_start).zip(parse_stored_time(range_end)).map(|((lo, _), (hi, _))| (lo, hi));
    let mut out: Vec<CalendarEvent> = Vec::with_capacity(events.len());

    for event in events {
        if event.recurrence_rule.is_none() {
            out.push(event);
            continue;
        }
        match window.ok_or_else(|| ExpandError::Invalid("bad window".into())).and_then(|(lo, hi)| try_expand(&event, lo, hi, deadline, skip.get(&event.id))) {
            Ok(occurrences) => out.extend(occurrences),
            Err(ExpandError::Invalid(e)) => {
                tracing::debug!(event = %event.id, error = %e, "Recurring event not expanded");
                if event.end_time.as_str() >= range_start && event.start_time.as_str() <= range_end {
                    out.push(event);
                }
            }
        }
    }

    out.sort_by(|a, b| a.start_time.cmp(&b.start_time));
    out
}

fn try_expand(
    event: &CalendarEvent,
    lo: NaiveDateTime,
    hi: NaiveDateTime,
    deadline: std::time::Instant,
    skip: Option<&std::collections::HashSet<NaiveDateTime>>,
) -> Result<Vec<CalendarEvent>, ExpandError> {
    let rule = event.recurrence_rule.as_deref().unwrap_or_default();
    let invalid = |what: &str| ExpandError::Invalid(format!("unreadable {what}"));
    let (start, form) = parse_stored_time(&event.start_time).ok_or_else(|| invalid("start"))?;
    let end = parse_stored_time(&event.end_time).map_or(start, |(e, _)| e);
    // Long events are cut to a year for finding the ones that reach into the window.
    let duration = (end - start).clamp(Duration::zero(), Duration::days(366));
    let starts = occurrence_starts(&event.id, rule, start, form, lo - duration, hi, deadline)?;
    Ok(starts
        .into_iter()
        .filter(|s| skip.is_none_or(|k| !k.contains(s)))
        .map(|s| occurrence(event, s, form, end - start))
        .collect())
}

/// The occurrence of `master` starting at `s` (its original start).
pub(crate) fn occurrence(master: &CalendarEvent, s: NaiveDateTime, form: TimeForm, duration: Duration) -> CalendarEvent {
    let mut occ = master.clone();
    let rid = format_stored_time(s, form);
    occ.id = occurrence_id(&master.id, &rid);
    occ.start_time = rid.clone();
    occ.end_time = format_stored_time(s + duration, form);
    occ.series_id = Some(master.id.clone());
    occ.recurrence_id = Some(rid);
    occ.exdates = None;
    occ
}

/// `tz` when it is an IANA zone name chrono-tz knows.
pub fn valid_time_zone(tz: Option<&str>) -> Option<String> {
    let tz = tz?.trim();
    (tz.len() <= 64 && tz.parse::<chrono_tz::Tz>().is_ok()).then(|| tz.to_string())
}

/// Remember the zone the user's browser is in (sent with each saved event),
/// for events saved before events kept their own zone.
pub fn remember_time_zone(conn: &Connection, tz: Option<&str>) -> Result<(), String> {
    let Some(tz) = valid_time_zone(tz) else { return Ok(()) };
    conn.execute("INSERT OR IGNORE INTO calendar_settings (id, week_starts_on) VALUES (1, -1)", [])
        .and_then(|_| conn.execute("UPDATE calendar_settings SET time_zone = ?1 WHERE id = 1 AND time_zone IS NOT ?1", params![tz]))
        .map(|_| ())
        .map_err(|e| format!("Failed to remember the time zone: {e}"))
}

/// The zone last remembered by `remember_time_zone`.
pub fn saved_time_zone(conn: &Connection) -> Option<String> {
    let tz: Option<String> = conn.query_row("SELECT time_zone FROM calendar_settings WHERE id = 1", [], |r| r.get(0)).ok().flatten();
    valid_time_zone(tz.as_deref())
}

/// Events with a reminder that may fire in `(from, to]` (unix seconds): every
/// series, and single events starting up to the longest reminder (four weeks)
/// after `to`. Times are compared loosely here; callers check exactly.
pub fn events_with_reminders(conn: &Connection, from: i64, to: i64) -> Result<Vec<CalendarEvent>, String> {
    let day = |t: i64| DateTime::from_timestamp(t, 0).unwrap_or_default().format("%Y-%m-%d").to_string();
    // A day of slack on each side for floating times in any zone.
    let (lo, hi) = (day(from - 24 * 3600), day(to + 30 * 24 * 3600));
    let sql = format!(
        "SELECT {EVENT_SELECT_COLS} FROM calendar_events
         WHERE reminder_minutes IS NOT NULL AND reminder_minutes >= 0 AND all_day = 0 AND status != 'cancelled'
           AND (recurrence_rule IS NOT NULL OR (start_time >= ?1 AND start_time <= ?2))"
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| format!("Failed to prepare events_with_reminders: {e}"))?;
    let rows = stmt.query_map(params![lo, hi], row_to_event).map_err(|e| format!("Failed to query reminders: {e}"))?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|e| format!("Failed to read event row: {e}"))
}

/// The `WHERE` of a text search over events: each of `words` (at most 8) in
/// the title, location or description (`LIKE`, so case is ignored for ASCII
/// letters), with the `?N` patterns from `first`.
pub(crate) fn search_where(cols: [&str; 3], words: usize, first: usize) -> String {
    (0..words)
        .map(|i| {
            let n = first + i;
            format!("({} LIKE ?{n} ESCAPE '\\' OR {} LIKE ?{n} ESCAPE '\\' OR {} LIKE ?{n} ESCAPE '\\')", cols[0], cols[1], cols[2])
        })
        .collect::<Vec<_>>()
        .join(" AND ")
}

/// The words of a search as `LIKE` patterns (at most 8).
pub(crate) fn search_patterns(q: &str) -> Vec<String> {
    q.split_whitespace()
        .take(8)
        .map(|w| format!("%{}%", w.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")))
        .collect()
}

/// Events of Rave's own calendar (series as their master, changed
/// occurrences as themselves) with every word of `q` in the title, location
/// or description; the latest `limit` by start.
pub fn search_events(conn: &Connection, q: &str, limit: usize) -> Result<Vec<CalendarEvent>, String> {
    let patterns = search_patterns(q);
    if patterns.is_empty() {
        return Ok(Vec::new());
    }
    let sql = format!(
        "SELECT {EVENT_SELECT_COLS} FROM calendar_events WHERE {} ORDER BY start_time DESC LIMIT {}",
        search_where(["title", "location", "description"], patterns.len(), 1),
        limit.min(500)
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| format!("Failed to prepare search_events: {e}"))?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(patterns.iter()), row_to_event)
        .map_err(|e| format!("Failed to search events: {e}"))?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|e| format!("Failed to read event row: {e}"))
}

/// Get a single event by ID: a stored row (an event, a series' master or a
/// changed occurrence), or an occurrence of a series by its occurrence id.
pub fn get_event(conn: &Connection, id: &str) -> Result<Option<CalendarEvent>, String> {
    if let Some(mut row) = get_row(conn, id)? {
        if row.recurrence_rule.is_none()
            && let Some(sid) = &row.series_id
        {
            row.recurrence_rule = series_rule(conn, sid);
        }
        return Ok(Some(row));
    }
    let Some((master_id, rid)) = split_occurrence_id(id) else { return Ok(None) };
    let Some(master) = get_row(conn, master_id)?.filter(|m| m.recurrence_rule.is_some()) else { return Ok(None) };
    Ok(virtual_occurrence(&master, &rid))
}

/// The occurrence of `master` originally at `rid`, when the rule has one there
/// and it was not removed.
pub(crate) fn virtual_occurrence(master: &CalendarEvent, rid: &str) -> Option<CalendarEvent> {
    let (at, _) = parse_stored_time(rid)?;
    let (start, form) = parse_stored_time(&master.start_time)?;
    let end = parse_stored_time(&master.end_time).map_or(start, |(e, _)| e);
    if master.exdates.as_deref().map(parse_exdates).unwrap_or_default().iter().any(|x| parse_stored_time(x).map(|(t, _)| t) == Some(at)) {
        return None;
    }
    let deadline = std::time::Instant::now() + MAX_SERIES_TIME;
    let found = occurrence_starts_max(&master.id, master.recurrence_rule.as_deref()?, start, form, (at, at), deadline, 1).ok()?;
    found.first().map(|s| occurrence(master, *s, form, end - start))
}

/// A stored row by its id.
pub(crate) fn get_row(conn: &Connection, id: &str) -> Result<Option<CalendarEvent>, String> {
    let sql = format!("SELECT {EVENT_SELECT_COLS} FROM calendar_events WHERE id = ?1");
    let result = conn.query_row(&sql, params![id], row_to_event);

    match result {
        Ok(e) => Ok(Some(e)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(format!("Failed to get event: {e}")),
    }
}

/// Create a new calendar event. Generates a UUID for the ID.
pub fn create_event(conn: &Connection, data: &CreateEvent) -> Result<CalendarEvent, String> {
    let id = Uuid::new_v4().to_string();
    let now: String = conn
        .query_row("SELECT strftime('%Y-%m-%dT%H:%M:%SZ', 'now')", [], |row| row.get(0))
        .map_err(|e| format!("Failed to get current time: {e}"))?;

    conn.execute(
        "INSERT INTO calendar_events
            (id, title, description, location, start_time, end_time, all_day,
             recurrence_rule, attendees, organizer, status, source, source_uid,
             source_message_uid, source_message_folder, meeting_url, color,
             reminder_minutes, created_at, updated_at, time_zone)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)",
        params![
            id,
            data.title,
            data.description,
            data.location,
            data.start_time,
            data.end_time,
            data.all_day as i32,
            data.recurrence_rule,
            data.attendees,
            data.organizer,
            data.status,
            data.source,
            data.source_uid,
            data.source_message_uid,
            data.source_message_folder,
            data.meeting_url.as_deref().and_then(|u| crate::calendar::safe_link(u, false)),
            data.color,
            data.reminder_minutes,
            now,
            now,
            valid_time_zone(data.time_zone.as_deref()),
        ],
    )
    .map_err(|e| format!("Failed to create event: {e}"))?;

    get_event(conn, &id)?.ok_or_else(|| "Event not found after insert".to_string())
}

/// Update an existing calendar event. Returns the updated event, or None if not found.
pub fn update_event(
    conn: &Connection,
    id: &str,
    data: &UpdateEvent,
) -> Result<Option<CalendarEvent>, String> {
    // Build SET clauses dynamically for non-None fields.
    let mut sets = Vec::new();
    let mut values: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::new();
    let mut idx = 1u32;

    macro_rules! maybe_set {
        ($field:ident, $col:expr) => {
            if let Some(ref v) = data.$field {
                sets.push(format!("{} = ?{idx}", $col));
                values.push(Box::new(v.clone()));
                idx += 1;
            }
        };
    }

    maybe_set!(title, "title");
    maybe_set!(description, "description");
    maybe_set!(location, "location");
    maybe_set!(start_time, "start_time");
    maybe_set!(end_time, "end_time");
    maybe_set!(attendees, "attendees");
    maybe_set!(organizer, "organizer");
    maybe_set!(status, "status");
    if let Some(ref v) = data.meeting_url {
        // A link that is not http(s) clears the field rather than being stored.
        sets.push(format!("meeting_url = ?{idx}"));
        values.push(Box::new(crate::calendar::safe_link(v, false)));
        idx += 1;
    }
    maybe_set!(color, "color");
    if let Some(ref v) = data.recurrence_rule {
        // An empty rule: the event no longer repeats.
        sets.push(format!("recurrence_rule = ?{idx}"));
        values.push(Box::new(Some(v.clone()).filter(|v| !v.trim().is_empty())));
        idx += 1;
    }

    if let Some(v) = data.all_day {
        sets.push(format!("all_day = ?{idx}"));
        values.push(Box::new(v as i32));
        idx += 1;
    }

    if let Some(v) = data.reminder_minutes {
        sets.push(format!("reminder_minutes = ?{idx}"));
        values.push(Box::new(v));
        idx += 1;
    }

    if let Some(tz) = valid_time_zone(data.time_zone.as_deref()) {
        sets.push(format!("time_zone = ?{idx}"));
        values.push(Box::new(tz));
        idx += 1;
    }

    if sets.is_empty() {
        return get_row(conn, id);
    }

    sets.push("updated_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')".to_string());

    let sql = format!(
        "UPDATE calendar_events SET {} WHERE id = ?{idx}",
        sets.join(", ")
    );
    values.push(Box::new(id.to_string()));

    let params_refs: Vec<&dyn rusqlite::types::ToSql> = values.iter().map(|b| b.as_ref()).collect();
    let updated = conn
        .execute(&sql, params_refs.as_slice())
        .map_err(|e| format!("Failed to update event: {e}"))?;

    if updated == 0 {
        return Ok(None);
    }

    get_row(conn, id)
}

/// Delete an event by ID. Returns true if a row was deleted.
pub fn delete_event(conn: &Connection, id: &str) -> Result<bool, String> {
    let deleted = conn
        .execute("DELETE FROM calendar_events WHERE id = ?1", params![id])
        .map_err(|e| format!("Failed to delete event: {e}"))?;
    Ok(deleted > 0)
}

/// Find an event by its source_uid (for deduplication during ICS import).
pub fn find_event_by_source_uid(
    conn: &Connection,
    source_uid: &str,
) -> Result<Option<CalendarEvent>, String> {
    let sql = format!(
        "SELECT {EVENT_SELECT_COLS} FROM calendar_events WHERE source_uid = ?1"
    );
    let result = conn.query_row(&sql, params![source_uid], row_to_event);

    match result {
        Ok(e) => Ok(Some(e)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(format!("Failed to find event by source_uid: {e}")),
    }
}

// ---------------------------------------------------------------------------
// Public API — Settings
// ---------------------------------------------------------------------------

const SETTINGS_SELECT_COLS: &str = "default_view, week_starts_on, working_hours_start, \
    working_hours_end, time_format, zoom_link, teams_link, meet_link, caldav_url, \
    caldav_username, caldav_enabled, updated_at, show_week_numbers";

/// Get calendar settings, inserting a default row if none exists.
pub fn get_calendar_settings(conn: &Connection) -> Result<CalendarSettings, String> {
    // Ensure the singleton row exists.
    conn.execute(
        // -1 = the week starts as the language does (V064); SQLite can't change the column default.
        "INSERT OR IGNORE INTO calendar_settings (id, week_starts_on) VALUES (1, -1)",
        [],
    )
    .map_err(|e| format!("Failed to ensure calendar_settings row: {e}"))?;

    let sql = format!(
        "SELECT {SETTINGS_SELECT_COLS} FROM calendar_settings WHERE id = 1"
    );
    conn.query_row(&sql, [], row_to_settings)
        .map_err(|e| format!("Failed to get calendar settings: {e}"))
}

/// Update calendar settings. Returns the updated settings.
pub fn update_calendar_settings(
    conn: &Connection,
    data: &UpdateCalendarSettings,
) -> Result<CalendarSettings, String> {
    // Ensure the singleton row exists.
    conn.execute(
        // -1 = the week starts as the language does (V064); SQLite can't change the column default.
        "INSERT OR IGNORE INTO calendar_settings (id, week_starts_on) VALUES (1, -1)",
        [],
    )
    .map_err(|e| format!("Failed to ensure calendar_settings row: {e}"))?;

    let mut sets = Vec::new();
    let mut values: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::new();
    let mut idx = 1u32;

    macro_rules! maybe_set {
        ($field:ident, $col:expr) => {
            if let Some(ref v) = data.$field {
                sets.push(format!("{} = ?{idx}", $col));
                values.push(Box::new(v.clone()));
                idx += 1;
            }
        };
    }

    maybe_set!(default_view, "default_view");
    maybe_set!(working_hours_start, "working_hours_start");
    maybe_set!(working_hours_end, "working_hours_end");
    maybe_set!(time_format, "time_format");
    maybe_set!(zoom_link, "zoom_link");
    maybe_set!(teams_link, "teams_link");
    maybe_set!(meet_link, "meet_link");
    maybe_set!(caldav_url, "caldav_url");
    maybe_set!(caldav_username, "caldav_username");
    maybe_set!(caldav_password, "caldav_password");

    if let Some(v) = data.week_starts_on {
        if !(-1..=6).contains(&v) {
            return Err(format!("Invalid week_starts_on: {v}"));
        }
        sets.push(format!("week_starts_on = ?{idx}"));
        values.push(Box::new(v));
        idx += 1;
    }

    if let Some(v) = data.show_week_numbers {
        sets.push(format!("show_week_numbers = ?{idx}"));
        values.push(Box::new(v as i32));
        idx += 1;
    }

    if let Some(v) = data.caldav_enabled {
        sets.push(format!("caldav_enabled = ?{idx}"));
        values.push(Box::new(v as i32));
        #[allow(unused_assignments)]
        {
            idx += 1;
        }
    }

    if !sets.is_empty() {
        sets.push("updated_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')".to_string());
        let sql = format!(
            "UPDATE calendar_settings SET {} WHERE id = 1",
            sets.join(", ")
        );
        let params_refs: Vec<&dyn rusqlite::types::ToSql> =
            values.iter().map(|b| b.as_ref()).collect();
        conn.execute(&sql, params_refs.as_slice())
            .map_err(|e| format!("Failed to update calendar settings: {e}"))?;
    }

    get_calendar_settings(conn)
}

// ---------------------------------------------------------------------------
// Public API — Meeting Templates
// ---------------------------------------------------------------------------

/// List all meeting templates.
pub fn list_meeting_templates(conn: &Connection) -> Result<Vec<MeetingTemplate>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT id, name, url_template, icon, is_default, created_at
             FROM meeting_templates ORDER BY is_default DESC, name ASC",
        )
        .map_err(|e| format!("Failed to prepare list_meeting_templates: {e}"))?;
    let rows = stmt
        .query_map([], row_to_template)
        .map_err(|e| format!("Failed to query meeting templates: {e}"))?;

    let mut templates = Vec::new();
    for row in rows {
        templates.push(row.map_err(|e| format!("Failed to read template row: {e}"))?);
    }
    Ok(templates)
}

/// Create a new meeting template.
pub fn create_meeting_template(
    conn: &Connection,
    name: &str,
    url_template: &str,
    icon: &str,
) -> Result<MeetingTemplate, String> {
    conn.execute(
        "INSERT INTO meeting_templates (name, url_template, icon) VALUES (?1, ?2, ?3)",
        params![name, url_template, icon],
    )
    .map_err(|e| format!("Failed to create meeting template: {e}"))?;

    let id = conn.last_insert_rowid();
    let sql = "SELECT id, name, url_template, icon, is_default, created_at
               FROM meeting_templates WHERE id = ?1";
    conn.query_row(sql, params![id], row_to_template)
        .map_err(|e| format!("Failed to read created template: {e}"))
}

/// Delete a meeting template by ID. Returns true if a row was deleted.
pub fn delete_meeting_template(conn: &Connection, id: i64) -> Result<bool, String> {
    let deleted = conn
        .execute("DELETE FROM meeting_templates WHERE id = ?1", params![id])
        .map_err(|e| format!("Failed to delete meeting template: {e}"))?;
    Ok(deleted > 0)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::pool::open_test_db;

    #[test]
    fn week_start_is_automatic_by_default_and_checked() {
        let conn = open_test_db();
        assert_eq!(get_calendar_settings(&conn).unwrap().week_starts_on, -1);
        for v in [-1, 0, 1, 6] {
            let s = update_calendar_settings(&conn, &UpdateCalendarSettings { week_starts_on: Some(v), ..Default::default() }).unwrap();
            assert_eq!(s.week_starts_on, v);
        }
        let err = update_calendar_settings(&conn, &UpdateCalendarSettings { week_starts_on: Some(7), ..Default::default() }).unwrap_err();
        assert!(err.starts_with("Invalid week_starts_on"), "{err}");
        // V064: a row still on the old default (Sunday) becomes Automatic.
        conn.execute("UPDATE calendar_settings SET week_starts_on = 0", []).unwrap();
        conn.execute_batch(include_str!("../../migrations/V064__week_start_auto.sql")).unwrap();
        assert_eq!(get_calendar_settings(&conn).unwrap().week_starts_on, -1);
    }

    #[test]
    fn test_create_and_get_event() {
        let conn = open_test_db();
        let data = CreateEvent {
            title: "Team Standup".to_string(),
            description: "Daily standup meeting".to_string(),
            location: "Room A".to_string(),
            start_time: "2025-03-06T09:00:00Z".to_string(),
            end_time: "2025-03-06T09:30:00Z".to_string(),
            all_day: false,
            recurrence_rule: None,
            attendees: "[]".to_string(),
            organizer: "alice@example.com".to_string(),
            status: "confirmed".to_string(),
            source: "manual".to_string(),
            source_uid: None,
            source_message_uid: None,
            source_message_folder: None,
            meeting_url: Some("https://zoom.us/j/123".to_string()),
            color: Some("blue".to_string()),
            reminder_minutes: Some(15),
            time_zone: None,
        };

        let event = create_event(&conn, &data).unwrap();
        assert_eq!(event.title, "Team Standup");
        assert_eq!(event.location, "Room A");
        assert!(!event.all_day);

        let fetched = get_event(&conn, &event.id).unwrap();
        assert!(fetched.is_some());
        assert_eq!(fetched.unwrap().title, "Team Standup");
    }

    #[test]
    fn test_list_events_range() {
        let conn = open_test_db();

        let early = CreateEvent {
            title: "Early".to_string(),
            description: String::new(),
            location: String::new(),
            start_time: "2025-03-01T09:00:00Z".to_string(),
            end_time: "2025-03-01T10:00:00Z".to_string(),
            all_day: false,
            recurrence_rule: None,
            attendees: "[]".to_string(),
            organizer: String::new(),
            status: "confirmed".to_string(),
            source: "manual".to_string(),
            source_uid: None,
            source_message_uid: None,
            source_message_folder: None,
            meeting_url: None,
            color: None,
            reminder_minutes: None,
            time_zone: None,
        };

        let late = CreateEvent {
            title: "Late".to_string(),
            start_time: "2025-04-01T09:00:00Z".to_string(),
            end_time: "2025-04-01T10:00:00Z".to_string(),
            ..early.clone_fields()
        };

        create_event(&conn, &early).unwrap();
        create_event(&conn, &late).unwrap();

        let march = list_events(&conn, "2025-03-01T00:00:00Z", "2025-03-31T23:59:59Z").unwrap();
        assert_eq!(march.len(), 1);
        assert_eq!(march[0].title, "Early");

        let all = list_events(&conn, "2025-01-01T00:00:00Z", "2025-12-31T23:59:59Z").unwrap();
        assert_eq!(all.len(), 2);
    }

    fn series(title: &str, start: &str, end: &str, rule: &str) -> CreateEvent {
        CreateEvent {
            title: title.to_string(),
            description: String::new(),
            location: String::new(),
            start_time: start.to_string(),
            end_time: end.to_string(),
            all_day: false,
            recurrence_rule: Some(rule.to_string()),
            attendees: "[]".to_string(),
            organizer: String::new(),
            status: "confirmed".to_string(),
            source: "ics".to_string(),
            source_uid: None,
            source_message_uid: None,
            source_message_folder: None,
            meeting_url: None,
            color: None,
            reminder_minutes: None,
            time_zone: None,
        }
    }

    #[test]
    fn series_keep_their_wall_clock_time_across_daylight_saving() {
        let conn = open_test_db();
        create_event(&conn, &series("Weekly", "2026-03-19T09:00:00", "2026-03-19T09:30:00", "FREQ=WEEKLY")).unwrap();
        // Shown from a later month too (the series started before the window).
        let april = list_events(&conn, "2026-04-01T00:00:00", "2026-04-14T23:59:59").unwrap();
        let times: Vec<(&str, &str)> = april.iter().map(|e| (e.start_time.as_str(), e.end_time.as_str())).collect();
        // Floating in, floating out: 09:00 in the reader's zone before and after the change.
        assert_eq!(times, [("2026-04-02T09:00:00", "2026-04-02T09:30:00"), ("2026-04-09T09:00:00", "2026-04-09T09:30:00")]);

        // A UTC series recurs in UTC.
        create_event(&conn, &series("UTC", "2026-03-19T08:00:00Z", "2026-03-19T09:00:00Z", "FREQ=WEEKLY;COUNT=3")).unwrap();
        let utc: Vec<String> = list_events(&conn, "2026-03-01T00:00:00", "2026-12-31T00:00:00").unwrap().into_iter().filter(|e| e.title == "UTC").map(|e| e.start_time).collect();
        assert_eq!(utc, ["2026-03-19T08:00:00Z", "2026-03-26T08:00:00Z", "2026-04-02T08:00:00Z"]);

        // A floating UNTIL works with a floating start.
        create_event(&conn, &series("Until", "2026-05-04T10:00:00", "2026-05-04T11:00:00", "FREQ=DAILY;UNTIL=20260506T100000")).unwrap();
        let until = list_events(&conn, "2026-05-01T00:00:00", "2026-05-31T00:00:00").unwrap().into_iter().filter(|e| e.title == "Until").count();
        assert_eq!(until, 3);

        // A finished series is not shown after its end.
        assert!(list_events(&conn, "2027-01-01T00:00:00", "2027-01-31T00:00:00").unwrap().iter().all(|e| e.title == "Weekly"));
    }

    #[test]
    fn hostile_rules_are_bounded_by_work_not_results() {
        let conn = open_test_db();
        let every_second = "FREQ=DAILY;BYHOUR=0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23;\
            BYMINUTE=0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31,32,33,34,35,36,37,38,39,40,41,42,43,44,45,46,47,48,49,50,51,52,53,54,55,56,57,58,59;\
            BYSECOND=0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31,32,33,34,35,36,37,38,39,40,41,42,43,44,45,46,47,48,49,50,51,52,53,54,55,56,57,58,59";
        for rule in [every_second, "FREQ=SECONDLY", "FREQ=MINUTELY;INTERVAL=1", "FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=30"] {
            create_event(&conn, &series("Hostile", "1970-01-01T00:00:00Z", "1970-01-01T00:00:01Z", rule)).unwrap();
        }
        let started = std::time::Instant::now();
        let events = list_events(&conn, "2026-12-01T00:00:00", "2026-12-31T23:59:59").unwrap();
        // 50 ms per series (plus one rrule step), far from the minutes an
        // unbounded walk from 1970 takes.
        assert!(started.elapsed() < std::time::Duration::from_secs(2), "took {:?}", started.elapsed());
        assert!(events.len() <= 4 * MAX_SERIES_OCCURRENCES);
    }

    #[test]
    fn series_outside_sane_years_are_not_expanded() {
        let conn = open_test_db();
        create_event(&conn, &series("Old", "1600-01-01T09:00:00Z", "1600-01-01T10:00:00Z", "FREQ=DAILY")).unwrap();
        create_event(&conn, &series("Bad rule", "2026-12-03T09:00:00Z", "2026-12-03T10:00:00Z", "FREQ=NEVER")).unwrap();
        let events = list_events(&conn, "2026-12-01T00:00:00Z", "2026-12-31T23:59:59Z").unwrap();
        // The unexpandable series shows as stored when that is in the window.
        assert_eq!(events.iter().map(|e| e.title.as_str()).collect::<Vec<_>>(), ["Bad rule"]);
    }

    #[test]
    fn meeting_links_must_be_web_links() {
        let conn = open_test_db();
        let mut ev = series("Link", "2026-12-03T09:00:00Z", "2026-12-03T10:00:00Z", "FREQ=DAILY;COUNT=1");
        ev.meeting_url = Some("javascript:alert(1)".into());
        let created = create_event(&conn, &ev).unwrap();
        assert_eq!(created.meeting_url, None);
        let update = |url: &str| UpdateEvent {
            title: None,
            description: None,
            location: None,
            start_time: None,
            end_time: None,
            all_day: None,
            recurrence_rule: None,
            attendees: None,
            organizer: None,
            status: None,
            meeting_url: Some(url.to_string()),
            color: None,
            reminder_minutes: None,
            time_zone: None,
        };
        let e = update_event(&conn, &created.id, &update("https://meet.example.com/a")).unwrap().unwrap();
        assert_eq!(e.meeting_url.as_deref(), Some("https://meet.example.com/a"));
        let e = update_event(&conn, &created.id, &update("data:text/html,x")).unwrap().unwrap();
        assert_eq!(e.meeting_url, None);
        // A row stored before the check is cleaned on the way out.
        conn.execute("UPDATE calendar_events SET meeting_url = 'javascript:alert(1)'", []).unwrap();
        assert_eq!(get_event(&conn, &created.id).unwrap().unwrap().meeting_url, None);
    }

    #[test]
    fn test_update_event() {
        let conn = open_test_db();
        let data = CreateEvent {
            title: "Original".to_string(),
            description: String::new(),
            location: String::new(),
            start_time: "2025-03-06T09:00:00Z".to_string(),
            end_time: "2025-03-06T10:00:00Z".to_string(),
            all_day: false,
            recurrence_rule: None,
            attendees: "[]".to_string(),
            organizer: String::new(),
            status: "confirmed".to_string(),
            source: "manual".to_string(),
            source_uid: None,
            source_message_uid: None,
            source_message_folder: None,
            meeting_url: None,
            color: None,
            reminder_minutes: None,
            time_zone: None,
        };

        let event = create_event(&conn, &data).unwrap();
        let update = UpdateEvent {
            title: Some("Updated".to_string()),
            description: None,
            location: None,
            start_time: None,
            end_time: None,
            all_day: None,
            recurrence_rule: None,
            attendees: None,
            organizer: None,
            status: None,
            meeting_url: None,
            color: None,
            reminder_minutes: None,
            time_zone: None,
        };

        let updated = update_event(&conn, &event.id, &update).unwrap();
        assert!(updated.is_some());
        assert_eq!(updated.unwrap().title, "Updated");
    }

    #[test]
    fn test_delete_event() {
        let conn = open_test_db();
        let data = CreateEvent {
            title: "To Delete".to_string(),
            description: String::new(),
            location: String::new(),
            start_time: "2025-03-06T09:00:00Z".to_string(),
            end_time: "2025-03-06T10:00:00Z".to_string(),
            all_day: false,
            recurrence_rule: None,
            attendees: "[]".to_string(),
            organizer: String::new(),
            status: "confirmed".to_string(),
            source: "manual".to_string(),
            source_uid: None,
            source_message_uid: None,
            source_message_folder: None,
            meeting_url: None,
            color: None,
            reminder_minutes: None,
            time_zone: None,
        };

        let event = create_event(&conn, &data).unwrap();
        assert!(delete_event(&conn, &event.id).unwrap());
        assert!(!delete_event(&conn, &event.id).unwrap());
        assert!(get_event(&conn, &event.id).unwrap().is_none());
    }

    #[test]
    fn test_find_event_by_source_uid() {
        let conn = open_test_db();
        let data = CreateEvent {
            title: "Imported".to_string(),
            description: String::new(),
            location: String::new(),
            start_time: "2025-03-06T09:00:00Z".to_string(),
            end_time: "2025-03-06T10:00:00Z".to_string(),
            all_day: false,
            recurrence_rule: None,
            attendees: "[]".to_string(),
            organizer: String::new(),
            status: "confirmed".to_string(),
            source: "ics".to_string(),
            source_uid: Some("unique-uid-123@example.com".to_string()),
            source_message_uid: None,
            source_message_folder: None,
            meeting_url: None,
            color: None,
            reminder_minutes: None,
            time_zone: None,
        };

        create_event(&conn, &data).unwrap();

        let found = find_event_by_source_uid(&conn, "unique-uid-123@example.com").unwrap();
        assert!(found.is_some());
        assert_eq!(found.unwrap().title, "Imported");

        let missing = find_event_by_source_uid(&conn, "nonexistent@example.com").unwrap();
        assert!(missing.is_none());
    }

    #[test]
    fn test_calendar_settings() {
        let conn = open_test_db();

        let settings = get_calendar_settings(&conn).unwrap();
        assert_eq!(settings.default_view, "month");
        assert_eq!(settings.week_starts_on, -1, "Automatic: follows the language");
        assert_eq!(settings.time_format, "12h");

        let update = UpdateCalendarSettings {
            default_view: Some("week".to_string()),
            week_starts_on: Some(1),
            working_hours_start: None,
            working_hours_end: None,
            time_format: Some("24h".to_string()),
            zoom_link: None,
            teams_link: None,
            meet_link: None,
            caldav_url: None,
            caldav_username: None,
            caldav_password: None,
            show_week_numbers: None,
            caldav_enabled: None,
        };

        let updated = update_calendar_settings(&conn, &update).unwrap();
        assert_eq!(updated.default_view, "week");
        assert_eq!(updated.week_starts_on, 1);
        assert_eq!(updated.time_format, "24h");
    }

    #[test]
    fn test_meeting_templates() {
        let conn = open_test_db();

        let template =
            create_meeting_template(&conn, "Zoom", "https://zoom.us/j/{id}", "video").unwrap();
        assert_eq!(template.name, "Zoom");

        let all = list_meeting_templates(&conn).unwrap();
        assert_eq!(all.len(), 1);

        assert!(delete_meeting_template(&conn, template.id).unwrap());
        assert!(!delete_meeting_template(&conn, template.id).unwrap());

        let all = list_meeting_templates(&conn).unwrap();
        assert_eq!(all.len(), 0);
    }

    // Helper to create CreateEvent variants without full Clone impl
    impl CreateEvent {
        fn clone_fields(&self) -> Self {
            CreateEvent {
                title: String::new(),
                description: self.description.clone(),
                location: self.location.clone(),
                start_time: String::new(),
                end_time: String::new(),
                all_day: self.all_day,
                recurrence_rule: self.recurrence_rule.clone(),
                attendees: self.attendees.clone(),
                organizer: self.organizer.clone(),
                status: self.status.clone(),
                source: self.source.clone(),
                source_uid: self.source_uid.clone(),
                source_message_uid: self.source_message_uid,
                source_message_folder: self.source_message_folder.clone(),
                meeting_url: self.meeting_url.clone(),
                color: self.color.clone(),
                reminder_minutes: self.reminder_minutes,
                time_zone: None,
            }
        }
    }
}
