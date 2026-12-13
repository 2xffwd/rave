//! Changing and deleting Google events, recurring ones included: one
//! instance, this and the following ones, or the whole series, with Google's
//! own semantics.
//!
//! - **This**: patch (or delete) the instance; Google keeps it as an exception.
//! - **All**: patch the series' master (`recurringEventId`) with the changed
//!   fields only, so conference data, attendees' answers and anything Rave
//!   does not model stay as they are. A moved occurrence moves the series by
//!   as much, on the master's own wall clock.
//! - **This and following**: Google's documented split. A new series is
//!   created from this instance (the master's details, the changes, the rest
//!   of the rule), then the original is trimmed with UNTIL before it. If the
//!   trim fails the new series is deleted again.
//!
//! Instances are kept with `singleEvents=true`, so after a change to a series
//! the calendar is synced again to bring its instances up to date.

use chrono::{Duration, NaiveDateTime, TimeZone};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};

use super::{google_error, google_json, now, urlencoding, writable, Event, EventInput, GoogleCalendar, NOT_ORGANIZER};
use crate::db;
use crate::db::calendar::TimeForm;
use crate::db::calendar_series::{count_before, same_rule, split_rules, Scope};

/// Series rules fetched per sync at most (the rest on the next ones).
const MAX_SERIES_FETCHES: usize = 50;

/// Master fields copied to the new series of a split.
const SPLIT_COPY: [&str; 11] = [
    "summary",
    "description",
    "location",
    "colorId",
    "transparency",
    "visibility",
    "reminders",
    "guestsCanModify",
    "guestsCanInviteOthers",
    "guestsCanSeeOtherGuests",
    "conferenceData",
];

/// An instance as stored here.
struct Current {
    calendar_id: String,
    summary: String,
    description: String,
    location: String,
    start: String,
    end: String,
    all_day: bool,
    /// Google's attendee objects (with answers and names).
    guests: Vec<Value>,
    series: Option<String>,
    original_start: Option<String>,
    guest_copy: bool,
}

fn load(conn: &rusqlite::Connection, account_id: i64, event_id: &str) -> Result<Option<Current>, String> {
    conn.query_row(
        "SELECT calendar_id, summary, description, location, start_time, end_time, all_day, guests,
                recurring_event_id, original_start, guest_copy
         FROM google_events WHERE account_id = ?1 AND event_id = ?2",
        params![account_id, event_id],
        |r| {
            Ok(Current {
                calendar_id: r.get(0)?,
                summary: r.get(1)?,
                description: r.get(2)?,
                location: r.get(3)?,
                start: r.get(4)?,
                end: r.get(5)?,
                all_day: r.get::<_, i64>(6)? != 0,
                guests: r.get::<_, Option<String>>(7)?.and_then(|g| serde_json::from_str(&g).ok()).unwrap_or_default(),
                series: r.get(8)?,
                original_start: r.get(9)?,
                guest_copy: r.get::<_, i64>(10)? != 0,
            })
        },
    )
    .optional()
    .map_err(|e| e.to_string())
}

fn zone(tz: Option<&str>) -> chrono_tz::Tz {
    tz.and_then(|z| z.parse().ok()).unwrap_or(chrono_tz::UTC)
}

/// A form time (floating in `tz`, or with Z/offset) on the wall clock of `tz`.
fn form_wall(value: &str, tz: chrono_tz::Tz) -> Option<NaiveDateTime> {
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(value) {
        return Some(dt.with_timezone(&tz).naive_local());
    }
    db::calendar::parse_stored_time(value).map(|(t, _)| t)
}

/// A stored time (UTC, or a date) on the wall clock of `tz` (dates at midnight).
fn stored_wall(value: &str, tz: chrono_tz::Tz) -> Option<NaiveDateTime> {
    let (t, form) = db::calendar::parse_stored_time(value)?;
    Some(match form {
        TimeForm::Utc => tz.from_utc_datetime(&t).naive_local(),
        _ => t,
    })
}

/// Start and (exclusive) end the form asks for, on the wall clock of `tz`;
/// all-day events as midnights.
fn input_wall(input: &EventInput, tz: chrono_tz::Tz) -> Option<(NaiveDateTime, NaiveDateTime)> {
    if input.all_day {
        let day = |v: &str| chrono::NaiveDate::parse_from_str(v.get(0..10)?, "%Y-%m-%d").ok();
        let start = day(&input.start_time)?.and_hms_opt(0, 0, 0)?;
        let end = (day(&input.end_time)? + Duration::days(1)).and_hms_opt(0, 0, 0)?;
        return Some((start, end.max(start + Duration::days(1))));
    }
    Some((form_wall(&input.start_time, tz)?, form_wall(&input.end_time, tz)?))
}

/// A Google start or end from a wall-clock time.
fn google_wall(t: NaiveDateTime, all_day: bool, tz: &str) -> Value {
    if all_day {
        json!({ "date": t.format("%Y-%m-%d").to_string() })
    } else {
        json!({ "dateTime": t.format("%Y-%m-%dT%H:%M:%S").to_string(), "timeZone": tz })
    }
}

/// A Google start/end (`date`, or `dateTime` with its `timeZone`) on its own
/// wall clock, and that zone.
fn google_start_wall(v: &Value, fallback: &str) -> Option<(NaiveDateTime, String)> {
    if let Some(d) = v.get("date").and_then(Value::as_str) {
        return Some((chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").ok()?.and_hms_opt(0, 0, 0)?, fallback.to_string()));
    }
    let dt = chrono::DateTime::parse_from_rfc3339(v.get("dateTime")?.as_str()?).ok()?;
    let tz = v.get("timeZone").and_then(Value::as_str).unwrap_or(fallback).to_string();
    let z = zone(Some(&tz));
    Some((dt.with_timezone(&z).naive_local(), tz))
}

/// The attendee list for these addresses: Google's objects for the ones
/// already invited (their answers and names kept), new ones by address.
fn attendee_objects(addresses: &[String], guests: &[Value]) -> Vec<Value> {
    addresses
        .iter()
        .map(|a| {
            guests
                .iter()
                .find(|g| g.get("email").and_then(Value::as_str).is_some_and(|e| e.eq_ignore_ascii_case(a)))
                .cloned()
                .unwrap_or_else(|| json!({ "email": a }))
        })
        .collect()
}

fn same_addresses(a: &[String], guests: &[Value]) -> bool {
    let mut x: Vec<String> = a.iter().map(|s| s.to_lowercase()).collect();
    let mut y: Vec<String> = guests.iter().filter_map(|g| g.get("email").and_then(Value::as_str)).map(str::to_lowercase).collect();
    x.sort();
    x.dedup();
    y.sort();
    y.dedup();
    x == y
}

/// The fields the form changed, as a Google patch (times only when they
/// changed, attendees only when the addresses did).
fn changed_fields(input: &EventInput, cur: &Current, tz: chrono_tz::Tz, tz_name: &str) -> Value {
    let mut patch = json!({});
    if input.title != cur.summary {
        patch["summary"] = json!(input.title);
    }
    if input.description != cur.description {
        patch["description"] = json!(input.description);
    }
    if input.location != cur.location {
        patch["location"] = json!(input.location);
    }
    let shown = (stored_wall(&cur.start, tz), stored_wall(&cur.end, tz));
    let asked = input_wall(input, tz);
    if (input.all_day != cur.all_day || asked.map(|(s, e)| (Some(s), Some(e))) != Some(shown))
        && let Some((s, e)) = asked
    {
        patch["start"] = google_wall(s, input.all_day, tz_name);
        patch["end"] = google_wall(e, input.all_day, tz_name);
    }
    if !same_addresses(&input.attendees, &cur.guests) {
        patch["attendees"] = json!(attendee_objects(&input.attendees, &cur.guests));
    }
    patch
}

fn is_empty(v: &Value) -> bool {
    v.as_object().is_none_or(|o| o.is_empty())
}

/// The RRULE value among a master's `recurrence` lines.
fn rrule_of(lines: &[Value]) -> Option<String> {
    lines.iter().filter_map(Value::as_str).find_map(|l| l.strip_prefix("RRULE:")).map(str::to_string)
}

/// `lines` with the RRULE replaced (EXDATE, RDATE kept).
fn with_rrule(lines: &[Value], rule: &str) -> Vec<Value> {
    let mut out: Vec<Value> = lines.iter().filter(|l| !l.as_str().is_some_and(|l| l.starts_with("RRULE:"))).cloned().collect();
    out.insert(0, json!(format!("RRULE:{rule}")));
    out
}

/// A rule from the form for a series, unless it is the series' own: a
/// date-only UNTIL becomes the end of that day in the zone, in UTC.
fn changed_rule(input: &EventInput, master_rule: Option<&str>) -> Option<String> {
    let r = input.recurrence.as_deref()?;
    if r.trim().is_empty() {
        return Some(String::new());
    }
    let form = if input.all_day { TimeForm::Date } else { TimeForm::Utc };
    let r = db::calendar_series::localize_until(r, form, input.time_zone.as_deref());
    (!master_rule.is_some_and(|m| same_rule(m, &r))).then_some(r)
}

fn send_updates_for(addresses: &[String], guests: &[Value]) -> &'static str {
    if addresses.is_empty() && guests.is_empty() { "none" } else { "all" }
}

impl GoogleCalendar {
    fn event_url(&self, calendar_id: &str, event_id: &str) -> String {
        format!("{}/calendars/{}/events/{}", self.api, urlencoding(calendar_id), urlencoding(event_id))
    }

    async fn get_raw(&self, token: &str, calendar_id: &str, event_id: &str) -> Result<Value, String> {
        let resp = self.http.get(self.event_url(calendar_id, event_id)).bearer_auth(token).send().await.map_err(|e| e.to_string())?;
        google_json(resp, "to show the series").await
    }

    async fn patch_raw(&self, token: &str, calendar_id: &str, event_id: &str, body: &Value, send: &str) -> Result<Value, String> {
        let mut req = self.http.patch(self.event_url(calendar_id, event_id)).bearer_auth(token).query(&[("sendUpdates", send)]);
        if body.get("conferenceData").is_some() {
            req = req.query(&[("conferenceDataVersion", "1")]);
        }
        let resp = req.json(body).send().await.map_err(|e| e.to_string())?;
        google_json(resp, "the change").await
    }

    async fn delete_raw(&self, token: &str, calendar_id: &str, event_id: &str, send: &str) -> Result<(), String> {
        let resp = self
            .http
            .delete(self.event_url(calendar_id, event_id))
            .bearer_auth(token)
            .query(&[("sendUpdates", send)])
            .send()
            .await
            .map_err(|e| e.to_string())?;
        // Already gone at Google is fine.
        let st = resp.status();
        if st.is_success() || st == reqwest::StatusCode::GONE || st == reqwest::StatusCode::NOT_FOUND {
            return Ok(());
        }
        Err(google_error(resp, "the deletion").await)
    }

    async fn current(&self, pool: &db::pool::DbPoolManager, user_hash: &str, account_id: i64, event_id: &str) -> Result<Current, String> {
        let ev = event_id.to_string();
        let cur = db::pool::with_user_db(pool, user_hash, move |conn| load(conn, account_id, &ev)).await?.ok_or("Unknown event")?;
        if !writable(&Self::calendar_role(pool, user_hash, account_id, &cur.calendar_id).await?) {
            return Err("This calendar is read-only".to_string());
        }
        Ok(cur)
    }

    /// Sync one calendar now (after a change to a series, whose instances
    /// changed at Google), then the series' rule.
    async fn resync(&self, pool: &db::pool::DbPoolManager, user_hash: &str, account_id: i64, token: &str, calendar_id: &str) -> Result<(), String> {
        let cal = calendar_id.to_string();
        let sync_token: Option<String> = db::pool::with_user_db(pool, user_hash, move |conn| {
            conn.query_row("SELECT sync_token FROM google_calendars WHERE account_id = ?1 AND calendar_id = ?2", params![account_id, cal], |r| r.get(0))
                .optional()
                .map(Option::flatten)
                .map_err(|e| e.to_string())
        })
        .await?;
        self.sync_calendar(pool, user_hash, account_id, token, calendar_id, sync_token).await
    }

    /// Fetch the rules of series whose instances were synced (`touched`)
    /// and of any series still without one, at most [`MAX_SERIES_FETCHES`].
    pub(super) async fn refresh_series(
        &self,
        pool: &db::pool::DbPoolManager,
        user_hash: &str,
        account_id: i64,
        token: &str,
        calendar_id: &str,
        touched: Vec<String>,
    ) -> Result<(), String> {
        let cal = calendar_id.to_string();
        let missing: Vec<String> = db::pool::with_user_db(pool, user_hash, move |conn| {
            // Series with no instance left are forgotten.
            conn.execute(
                "DELETE FROM google_series WHERE account_id = ?1 AND calendar_id = ?2
                   AND event_id NOT IN (SELECT recurring_event_id FROM google_events
                                        WHERE account_id = ?1 AND calendar_id = ?2 AND recurring_event_id IS NOT NULL)",
                params![account_id, cal],
            )
            .map_err(|e| e.to_string())?;
            conn.prepare(
                "SELECT DISTINCT e.recurring_event_id FROM google_events e
                 LEFT JOIN google_series s ON s.account_id = e.account_id AND s.event_id = e.recurring_event_id
                 WHERE e.account_id = ?1 AND e.calendar_id = ?2 AND e.recurring_event_id IS NOT NULL AND s.event_id IS NULL",
            )
            .and_then(|mut st| st.query_map(params![account_id, cal], |r| r.get(0))?.collect())
            .map_err(|e| e.to_string())
        })
        .await?;
        let mut ids = touched;
        ids.extend(missing);
        ids.sort();
        ids.dedup();
        for id in ids.into_iter().take(MAX_SERIES_FETCHES) {
            let rule = match self.get_raw(token, calendar_id, &id).await {
                Ok(master) => master.get("recurrence").and_then(Value::as_array).and_then(|l| rrule_of(l)),
                Err(e) => {
                    tracing::debug!(series = %id, error = %e, "Google series not fetched");
                    continue;
                }
            };
            let cal = calendar_id.to_string();
            db::pool::with_user_db(pool, user_hash, move |conn| {
                conn.execute(
                    "INSERT OR REPLACE INTO google_series (account_id, calendar_id, event_id, rule, fetched_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![account_id, cal, id, rule, now()],
                )
                .map(|_| ())
                .map_err(|e| e.to_string())
            })
            .await?;
        }
        Ok(())
    }

    /// Create an event in a Google calendar. Returns its Rave id (a recurring
    /// one's first instance, once synced).
    pub async fn create_event(
        &self,
        pool: &db::pool::DbPoolManager,
        user_hash: &str,
        account_id: i64,
        calendar_id: &str,
        input: &EventInput,
    ) -> Result<Option<String>, String> {
        if !writable(&Self::calendar_role(pool, user_hash, account_id, calendar_id).await?) {
            return Err("This calendar is read-only".to_string());
        }
        let token = self.access_token(pool, user_hash, account_id).await?;
        let resp = self
            .http
            .post(format!("{}/calendars/{}/events", self.api, urlencoding(calendar_id)))
            .bearer_auth(&token)
            .query(&[("sendUpdates", super::send_updates(input))])
            .json(&super::event_body(input))
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let ev: Event = google_json(resp, "the event").await?;
        if !input.repeats() {
            return self.store(pool, user_hash, account_id, calendar_id, ev).await.map(Some);
        }
        // A series: its instances come with a sync.
        let master = ev.id.clone();
        if let Err(e) = self.resync(pool, user_hash, account_id, &token, calendar_id).await {
            tracing::warn!(error = %e, "Google calendar sync after creating a series failed");
        }
        db::pool::with_user_db(pool, user_hash, move |conn| {
            conn.query_row(
                "SELECT event_id FROM google_events WHERE account_id = ?1 AND recurring_event_id = ?2 ORDER BY start_time LIMIT 1",
                params![account_id, master],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map(|o| o.map(|e| format!("google:{account_id}:{e}")))
            .map_err(|e| e.to_string())
        })
        .await
    }

    /// Change a Google event; for an instance of a series, `scope` says
    /// which instances. Returns the Rave id of the changed instance when it
    /// is known here after the change.
    pub async fn update_event(
        &self,
        pool: &db::pool::DbPoolManager,
        user_hash: &str,
        account_id: i64,
        event_id: &str,
        input: &EventInput,
        scope: Scope,
    ) -> Result<Option<String>, String> {
        let cur = self.current(pool, user_hash, account_id, event_id).await?;
        if cur.guest_copy {
            return Err(NOT_ORGANIZER.to_string());
        }
        let token = self.access_token(pool, user_hash, account_id).await?;
        let tz_name = input.time_zone.clone().unwrap_or_else(|| "UTC".into());
        let tz = zone(Some(&tz_name));
        let mut patch = changed_fields(input, &cur, tz, &tz_name);
        let send = if input.quiet { "none" } else { send_updates_for(&input.attendees, &cur.guests) };
        let cal = cur.calendar_id.clone();

        let Some(series) = cur.series.clone().filter(|_| scope != Scope::This) else {
            // One event, or one instance (Google keeps it as an exception).
            // An instance cannot get a rule of its own; a single event can.
            if cur.series.is_none()
                && let Some(lines) = input.recurrence_lines()
            {
                patch["recurrence"] = json!(lines);
                patch["start"] = google_wall(input_wall(input, tz).ok_or("Unreadable time")?.0, input.all_day, &tz_name);
                patch["end"] = google_wall(input_wall(input, tz).ok_or("Unreadable time")?.1, input.all_day, &tz_name);
            }
            if is_empty(&patch) {
                return Ok(Some(format!("google:{account_id}:{event_id}")));
            }
            let raw = self.patch_raw(&token, &cal, event_id, &patch, send).await?;
            if patch.get("recurrence").is_some() {
                // Now a series: its instances replace the single event here.
                let ev = event_id.to_string();
                db::pool::with_user_db(pool, user_hash, move |conn| {
                    conn.execute("DELETE FROM google_events WHERE account_id = ?1 AND event_id = ?2", params![account_id, ev])
                        .map(|_| ())
                        .map_err(|e| e.to_string())
                })
                .await?;
                self.resync(pool, user_hash, account_id, &token, &cal).await?;
                return Ok(None);
            }
            let ev: Event = serde_json::from_value(raw).map_err(|e| e.to_string())?;
            return self.store(pool, user_hash, account_id, &cal, ev).await.map(Some);
        };

        let master = self.get_raw(&token, &cal, &series).await?;
        let lines: Vec<Value> = master.get("recurrence").and_then(Value::as_array).cloned().unwrap_or_default();
        let master_rule = rrule_of(&lines);
        let (m_start, m_tz) = master.get("start").and_then(|s| google_start_wall(s, &tz_name)).ok_or("Unreadable series start")?;
        let original = cur.original_start.clone().unwrap_or_else(|| cur.start.clone());
        let split = stored_wall(&original, zone(Some(&m_tz))).ok_or("Unreadable instance start")?;
        let first = split <= m_start;
        let new_rule = changed_rule(input, master_rule.as_deref());

        if scope == Scope::All || first {
            // The series: times move by as much as this instance moved.
            if patch.get("start").is_some() || patch.get("end").is_some() {
                let shown = stored_wall(&cur.start, tz).ok_or("Unreadable start")?;
                let (s, e) = input_wall(input, tz).ok_or("Unreadable time")?;
                let ns = m_start + (s - shown);
                patch["start"] = google_wall(ns, input.all_day, &m_tz);
                patch["end"] = google_wall(ns + (e - s).max(Duration::zero()), input.all_day, &m_tz);
            }
            match new_rule.as_deref() {
                Some("") => patch["recurrence"] = json!([]),
                Some(r) => patch["recurrence"] = json!(with_rrule(&lines, r)),
                None => {}
            }
            if !is_empty(&patch) {
                self.patch_raw(&token, &cal, &series, &patch, send).await?;
            }
            self.resync(pool, user_hash, account_id, &token, &cal).await?;
            return Ok(None);
        }

        // This and following: a new series from this instance, then the old
        // one trimmed before it.
        let rule = master_rule.clone().ok_or("The series has no rule")?;
        let before = count_before(&series, &rule, m_start, TimeForm::Floating, split);
        let (form, split_at) = match db::calendar::parse_stored_time(&original) {
            Some((t, TimeForm::Date)) => (TimeForm::Date, t),
            Some((t, _)) => (TimeForm::Utc, t),
            None => return Err("Unreadable instance start".into()),
        };
        let (old_rule, rest_rule) = split_rules(&rule, split_at, form, before);
        let mut body = json!({});
        for k in SPLIT_COPY {
            if let Some(v) = master.get(k) {
                body[k] = v.clone();
            }
        }
        if let Some(a) = master.get("attendees").and_then(Value::as_array) {
            body["attendees"] = json!(a
                .iter()
                .map(|p| {
                    let mut o = json!({});
                    for k in ["email", "displayName", "optional"] {
                        if let Some(v) = p.get(k) {
                            o[k] = v.clone();
                        }
                    }
                    o
                })
                .collect::<Vec<_>>());
        }
        if let Some(obj) = patch.as_object() {
            for (k, v) in obj {
                body[k] = v.clone();
            }
        }
        let (s, e) = input_wall(input, tz).ok_or("Unreadable time")?;
        body["start"] = google_wall(s, input.all_day, &tz_name);
        body["end"] = google_wall(e, input.all_day, &tz_name);
        let rest = match new_rule.as_deref() {
            Some("") => None,
            Some(r) => Some(r.to_string()),
            None => Some(rest_rule),
        };
        if let Some(r) = &rest {
            body["recurrence"] = json!([format!("RRULE:{r}")]);
        }
        let mut req = self
            .http
            .post(format!("{}/calendars/{}/events", self.api, urlencoding(&cal)))
            .bearer_auth(&token)
            .query(&[("sendUpdates", send)]);
        if body.get("conferenceData").is_some() {
            req = req.query(&[("conferenceDataVersion", "1")]);
        }
        let created: Value = google_json(req.json(&body).send().await.map_err(|e| e.to_string())?, "the new series").await?;
        let trim = json!({ "recurrence": with_rrule(&lines, &old_rule) });
        if let Err(e) = self.patch_raw(&token, &cal, &series, &trim, send).await {
            // Undo: no duplicate series.
            if let Some(id) = created.get("id").and_then(Value::as_str)
                && let Err(undo) = self.delete_raw(&token, &cal, id, send).await
            {
                tracing::warn!(error = %undo, "Removing the new Google series after a failed split failed");
            }
            return Err(e);
        }
        self.resync(pool, user_hash, account_id, &token, &cal).await?;
        Ok(None)
    }

    /// Delete a Google event; for an instance of a series, `scope` says
    /// which instances. `quiet`: the guests are not told.
    pub async fn delete_event(
        &self,
        pool: &db::pool::DbPoolManager,
        user_hash: &str,
        account_id: i64,
        event_id: &str,
        scope: Scope,
        quiet: bool,
    ) -> Result<(), String> {
        let cur = self.current(pool, user_hash, account_id, event_id).await?;
        let token = self.access_token(pool, user_hash, account_id).await?;
        let cal = cur.calendar_id.clone();
        let target = match (&cur.series, scope) {
            (Some(series), Scope::All) => series.clone(),
            (Some(series), Scope::Following) => {
                let master = self.get_raw(&token, &cal, series).await?;
                let lines: Vec<Value> = master.get("recurrence").and_then(Value::as_array).cloned().unwrap_or_default();
                let (m_start, m_tz) = master.get("start").and_then(|s| google_start_wall(s, "UTC")).ok_or("Unreadable series start")?;
                let original = cur.original_start.clone().unwrap_or_else(|| cur.start.clone());
                let split = stored_wall(&original, zone(Some(&m_tz))).ok_or("Unreadable instance start")?;
                if split <= m_start {
                    series.clone()
                } else {
                    let rule = rrule_of(&lines).ok_or("The series has no rule")?;
                    let (form, split_at) = match db::calendar::parse_stored_time(&original) {
                        Some((t, TimeForm::Date)) => (TimeForm::Date, t),
                        Some((t, _)) => (TimeForm::Utc, t),
                        None => return Err("Unreadable instance start".into()),
                    };
                    let (old_rule, _) = split_rules(&rule, split_at, form, 0);
                    let send = if quiet { "none" } else { send_updates_for(&[], &cur.guests) };
                    self.patch_raw(&token, &cal, series, &json!({ "recurrence": with_rrule(&lines, &old_rule) }), send).await?;
                    self.resync(pool, user_hash, account_id, &token, &cal).await?;
                    return Ok(());
                }
            }
            _ => event_id.to_string(),
        };
        self.delete_raw(&token, &cal, &target, if quiet { "none" } else { "all" }).await?;
        if target == event_id {
            let ev = event_id.to_string();
            db::pool::with_user_db(pool, user_hash, move |conn| {
                conn.execute("DELETE FROM google_events WHERE account_id = ?1 AND event_id = ?2", params![account_id, ev])
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            })
            .await
        } else {
            self.resync(pool, user_hash, account_id, &token, &cal).await
        }
    }
}

#[cfg(test)]
#[path = "recurring_tests.rs"]
mod tests;
