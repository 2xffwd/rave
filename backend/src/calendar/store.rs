//! Reading events from other calendars (Google and the sources of
//! `cal_sources`) through one place: the `remote_events` view (V080). The
//! calendar views, single events and reminders read it; each provider keeps
//! writing its own tables.

use rusqlite::{params, Connection, OptionalExtension};

use super::reminders::DueReminder;
use crate::db;
use crate::db::calendar::TimeForm;

const COLS: &str = "id, kind, ical_uid, summary, description, location, start_time, end_time, all_day, status,
    organizer, attendees, meeting_url, color, writable, is_primary, is_owner, reminders, guests,
    recurrence, series_id, guest_copy, recurrence_id, my_response";

/// Rave's event colours (Tailwind 500 shades) and the nearest one to a calendar colour.
pub const PALETTE: [(&str, (i32, i32, i32)); 8] = [
    ("blue", (0x3b, 0x82, 0xf6)),
    ("red", (0xef, 0x44, 0x44)),
    ("green", (0x22, 0xc5, 0x5e)),
    ("yellow", (0xea, 0xb3, 0x08)),
    ("purple", (0xa8, 0x55, 0xf7)),
    ("pink", (0xec, 0x48, 0x99)),
    ("orange", (0xf9, 0x73, 0x16)),
    ("teal", (0x14, 0xb8, 0xa6)),
];

/// A palette name as it is, or the nearest palette colour to `#rrggbb`.
pub fn nearest_color(color: &str) -> &'static str {
    if let Some((name, _)) = PALETTE.iter().find(|(n, _)| *n == color) {
        return name;
    }
    let h = color.trim_start_matches('#');
    if h.len() != 6 {
        return "blue";
    }
    let (Ok(r), Ok(g), Ok(b)) = (
        i32::from_str_radix(h.get(0..2).unwrap_or("0"), 16),
        i32::from_str_radix(h.get(2..4).unwrap_or("0"), 16),
        i32::from_str_radix(h.get(4..6).unwrap_or("0"), 16),
    ) else {
        return "blue";
    };
    PALETTE
        .iter()
        .min_by_key(|(_, (pr, pg, pb))| (r - pr).pow(2) + (g - pg).pow(2) + (b - pb).pow(2))
        .map_or("blue", |(name, _)| name)
}

/// Times as Rave's calendar expects them. All-day events are stored with the
/// day after the last as their end (as Google and iCalendar give it); Rave's
/// own all-day events run from 00:00 on the first day to 23:59:59 on the last.
pub fn shown_times(start: String, end: String, all_day: bool) -> (String, String) {
    if !all_day {
        return (start, end);
    }
    let last = chrono::NaiveDate::parse_from_str(&end, "%Y-%m-%d")
        .ok()
        .and_then(|d| d.pred_opt())
        .map_or(end.clone(), |d| d.format("%Y-%m-%d").to_string());
    let last = if last < start { start.clone() } else { last };
    (format!("{start}T00:00:00"), format!("{last}T23:59:59"))
}

/// What the API calls an event's source: `google` (writable), `google-readonly`,
/// `caldav` (a CalDAV calendar the user may write to), `caldav-readonly`,
/// `graph` / `graph-readonly` (Outlook.com / Microsoft 365) or
/// `subscription` (an ICS feed, read-only).
fn source_name(kind: &str, writable: bool) -> &'static str {
    match (kind, writable) {
        ("google", true) => "google",
        ("google", false) => "google-readonly",
        ("caldav", true) => "caldav",
        ("caldav", false) => "caldav-readonly",
        ("graph", true) => "graph",
        ("graph", false) => "graph-readonly",
        _ => "subscription",
    }
}

/// One row as a calendar event, and its dedupe key (`uid|start`).
fn row_to_event(r: &rusqlite::Row<'_>) -> rusqlite::Result<(Option<String>, db::calendar::CalendarEvent)> {
    let kind: String = r.get(1)?;
    let ical_uid: Option<String> = r.get(2)?;
    let all_day = r.get::<_, i64>(8)? != 0;
    let (start_time, end_time) = shown_times(r.get(6)?, r.get(7)?, all_day);
    let writable = r.get::<_, i64>(14)? != 0;
    Ok((
        ical_uid.clone().map(|u| format!("{u}|{start_time}")),
        db::calendar::CalendarEvent {
            id: r.get(0)?,
            title: r.get::<_, String>(3).map(|s| if s.is_empty() { "(No title)".to_string() } else { s })?,
            description: r.get(4)?,
            location: r.get(5)?,
            start_time,
            end_time,
            all_day,
            recurrence_rule: r.get(19)?,
            attendees: r.get(11)?,
            organizer: r.get(10)?,
            status: r.get(9)?,
            source: source_name(&kind, writable).to_string(),
            source_uid: ical_uid,
            source_message_uid: None,
            source_message_folder: None,
            meeting_url: r.get::<_, Option<String>>(12)?.and_then(|u| super::safe_link(&u, false)),
            color: r.get::<_, Option<String>>(13)?.map(|c| nearest_color(&c).to_string()),
            reminder_minutes: None,
            time_zone: None,
            created_at: String::new(),
            updated_at: String::new(),
            series_id: r.get(20)?,
            recurrence_id: r.get(22)?,
            guest_copy: r.get::<_, i64>(21)? != 0,
            exdates: None,
            my_response: r.get(23)?,
        },
    ))
}

/// Events of the shown calendars overlapping `[start, end)`. The same
/// meeting seen through two calendars (two Google accounts, or a calendar
/// also subscribed to as a feed) is listed once: Google's primary and owned
/// calendars first.
pub fn events_in_range(conn: &Connection, start: &str, end: &str) -> Result<Vec<db::calendar::CalendarEvent>, String> {
    let mut st = conn
        .prepare(&format!(
            "SELECT {COLS} FROM remote_events
             WHERE visible = 1 AND start_time < ?2 AND end_time > ?1
             ORDER BY kind = 'google' DESC, is_primary DESC, is_owner DESC, start_time"
        ))
        .map_err(|e| e.to_string())?;
    let rows = st.query_map(params![start, end], row_to_event).map_err(|e| e.to_string())?;
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for row in rows {
        let (key, event) = row.map_err(|e| e.to_string())?;
        if let Some(k) = key
            && !seen.insert(k)
        {
            continue;
        }
        out.push(event);
    }
    Ok(out)
}

/// Events of the shown calendars with every word of `q` in the title,
/// location or description (see [`db::calendar::search_events`]); the latest
/// `limit` by start, each series once.
pub fn search_events(conn: &Connection, q: &str, limit: usize) -> Result<Vec<db::calendar::CalendarEvent>, String> {
    let patterns = db::calendar::search_patterns(q);
    if patterns.is_empty() {
        return Ok(Vec::new());
    }
    let mut st = conn
        .prepare(&format!(
            "SELECT {COLS} FROM remote_events WHERE visible = 1 AND {} ORDER BY start_time DESC LIMIT {}",
            db::calendar::search_where(["summary", "location", "description"], patterns.len(), 1),
            limit.min(500) * 4
        ))
        .map_err(|e| e.to_string())?;
    let rows = st.query_map(rusqlite::params_from_iter(patterns.iter()), row_to_event).map_err(|e| e.to_string())?;
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for row in rows {
        let (key, event) = row.map_err(|e| e.to_string())?;
        // One meeting seen through two calendars, or the occurrences of one series.
        let series = event.series_id.clone().map(|s| format!("series|{s}"));
        if series.or(key).is_some_and(|k| !seen.insert(k)) {
            continue;
        }
        out.push(event);
        if out.len() >= limit {
            break;
        }
    }
    Ok(out)
}

/// One event by its id (`google:<account>:<event>` or `cal:<calendar>:<event>`).
pub fn get_event(conn: &Connection, id: &str) -> Result<Option<db::calendar::CalendarEvent>, String> {
    if !is_remote_id(id) {
        return Ok(None);
    }
    conn.query_row(&format!("SELECT {COLS} FROM remote_events WHERE id = ?1"), params![id], row_to_event)
        .optional()
        .map(|o| o.map(|(_, e)| e))
        .map_err(|e| e.to_string())
}

/// The kind of source (`ics`, `caldav`, `graph`) a `cal_calendars` calendar belongs to.
pub fn calendar_kind(conn: &Connection, cal: i64) -> Result<Option<String>, String> {
    conn.query_row("SELECT s.kind FROM cal_calendars c JOIN cal_sources s ON s.id = c.source_id WHERE c.id = ?1", [cal], |r| r.get(0))
        .optional()
        .map_err(|e| e.to_string())
}

/// Whether an id names an event of another calendar.
pub fn is_remote_id(id: &str) -> bool {
    id.starts_with("google:") || id.starts_with("cal:")
}

/// The id of an event from a `cal_sources` calendar: (calendar id, event id).
pub fn parse_cal_id(id: &str) -> Option<(i64, &str)> {
    let (cal, event) = id.strip_prefix("cal:")?.split_once(':')?;
    Some((cal.parse().ok()?, event))
}

#[derive(serde::Deserialize)]
struct GuestAnswer {
    #[serde(rename = "self")]
    is_self: Option<bool>,
    #[serde(rename = "responseStatus")]
    response_status: Option<String>,
}

/// Reminders of shown events from other calendars that fire in `(from, to]`
/// (unix seconds): Google's popup reminders (the event's own, else the
/// calendar's defaults) and a subscribed calendar's "N minutes before".
/// All-day events are left out (their reminders depend on the reader's
/// zone), and so are meetings you declined. Floating times are read in the
/// zone the user's browser last reported. A meeting seen through two
/// calendars reminds once.
pub fn due_reminders(conn: &Connection, from: i64, to: i64) -> Result<Vec<DueReminder>, String> {
    let ts = |t: i64| chrono::DateTime::from_timestamp(t, 0).unwrap_or_default().format("%Y-%m-%dT%H:%M:%SZ").to_string();
    // Reminders reach at most four weeks ahead (Google's limit); a day of
    // slack on each side for floating times in any zone.
    let (lo, hi) = (ts(from - 24 * 3600), ts(to + 29 * 24 * 3600));
    let mut st = conn
        .prepare(&format!(
            "SELECT {COLS} FROM remote_events
             WHERE visible = 1 AND all_day = 0 AND status != 'cancelled' AND reminders IS NOT NULL
               AND start_time > ?1 AND start_time <= ?2
             ORDER BY kind = 'google' DESC, is_primary DESC"
        ))
        .map_err(|e| e.to_string())?;
    let rows = st
        .query_map(params![lo, hi], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(6)?,
                r.get::<_, String>(5)?,
                r.get::<_, Option<String>>(12)?,
                r.get::<_, Option<String>>(17)?,
                r.get::<_, Option<String>>(18)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    let zone: chrono_tz::Tz = db::calendar::saved_time_zone(conn).and_then(|z| z.parse().ok()).unwrap_or(chrono_tz::UTC);
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for row in rows {
        let (id, ical, title, start, location, meeting_url, reminders, guests) = row.map_err(|e| e.to_string())?;
        let Some((t, form)) = db::calendar::parse_stored_time(&start) else { continue };
        let start_at = match form {
            TimeForm::Utc => t.and_utc(),
            TimeForm::Floating => match super::tz::to_utc(zone, t) {
                Some(s) => s,
                None => continue,
            },
            TimeForm::Date => continue,
        };
        let start_utc = start_at.format("%Y-%m-%dT%H:%M:%SZ").to_string();
        if let Some(uid) = &ical
            && !seen.insert(format!("{uid}|{start_utc}"))
        {
            continue;
        }
        let declined = guests
            .as_deref()
            .and_then(|g| serde_json::from_str::<Vec<GuestAnswer>>(g).ok())
            .is_some_and(|g| g.iter().any(|p| p.is_self == Some(true) && p.response_status.as_deref() == Some("declined")));
        if declined {
            continue;
        }
        let minutes: Vec<i64> = reminders.and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default();
        for m in minutes.into_iter().filter(|m| (0..=28 * 24 * 60).contains(m)) {
            let fire = start_at.timestamp() - m * 60;
            if fire > from && fire <= to {
                out.push(DueReminder {
                    id: id.clone(),
                    ical_uid: ical.clone(),
                    title: if title.is_empty() { "(No title)".to_string() } else { title.clone() },
                    start: start_utc.clone(),
                    location: location.clone(),
                    meeting_url: meeting_url.as_deref().and_then(|u| super::safe_link(u, false)),
                    minutes_before: m,
                });
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> i64 {
        chrono::DateTime::parse_from_rfc3339(s).unwrap().timestamp()
    }

    fn google_fixture(conn: &Connection) {
        conn.execute_batch(
            "INSERT INTO google_accounts (id, email, refresh_token_enc) VALUES (1, 'a@example.com', x'00');
             INSERT INTO google_calendars (account_id, calendar_id, summary, selected, default_reminders, access_role, color)
               VALUES (1, 'a@example.com', 'A', 1, '[10]', 'owner', '#039be5');
             INSERT INTO google_events (account_id, calendar_id, event_id, ical_uid, summary, start_time, end_time, all_day, reminders)
               VALUES (1, 'a@example.com', 'e1', 'u1', 'Standup', '2026-12-03T09:00:00Z', '2026-12-03T09:15:00Z', 0, NULL),
                      (1, 'a@example.com', 'e2', 'u2', 'Lunch', '2026-12-03T11:00:00Z', '2026-12-03T12:00:00Z', 0, '[30,5]'),
                      (1, 'a@example.com', 'e3', 'u3', 'Holiday', '2026-12-03', '2026-12-04', 1, NULL);",
        )
        .unwrap();
    }

    fn feed_fixture(conn: &Connection, reminder: Option<i64>) {
        conn.execute(
            "INSERT INTO cal_sources (id, kind, name, url_enc) VALUES (7, 'ics', 'Football', x'00')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO cal_calendars (id, source_id, name, color, reminder_minutes) VALUES (3, 7, 'Football', 'green', ?1)",
            [reminder],
        )
        .unwrap();
        conn.execute_batch(
            "INSERT INTO cal_events (calendar_id, event_id, ical_uid, summary, start_time, end_time, all_day)
               VALUES (3, 'k1', 'match-1@example.com', 'Home match', '2026-12-03T18:00:00Z', '2026-12-03T20:00:00Z', 0),
                      (3, 'k2', 'u1', 'Standup (also in Google)', '2026-12-03T09:00:00Z', '2026-12-03T09:15:00Z', 0),
                      (3, 'k3', NULL, 'Cup day', '2026-12-05', '2026-12-06', 1),
                      (3, 'k4', NULL, 'Local kick-off', '2026-12-04T10:00:00', '2026-12-04T12:00:00', 0);",
        )
        .unwrap();
    }

    #[test]
    fn the_view_lists_google_and_subscribed_events_once() {
        let conn = db::pool::open_test_db();
        google_fixture(&conn);
        feed_fixture(&conn, None);
        let events = events_in_range(&conn, "2026-12-01T00:00:00", "2026-12-08T00:00:00").unwrap();
        let titles: Vec<&str> = events.iter().map(|e| e.title.as_str()).collect();
        assert!(titles.contains(&"Standup") && !titles.contains(&"Standup (also in Google)"), "{titles:?}");
        let home = events.iter().find(|e| e.title == "Home match").unwrap();
        assert_eq!((home.id.as_str(), home.source.as_str(), home.color.as_deref()), ("cal:3:k1", "subscription", Some("green")));
        let cup = events.iter().find(|e| e.title == "Cup day").unwrap();
        assert_eq!((cup.start_time.as_str(), cup.end_time.as_str()), ("2026-12-05T00:00:00", "2026-12-05T23:59:59"));
        let standup = events.iter().find(|e| e.title == "Standup").unwrap();
        assert_eq!((standup.source.as_str(), standup.color.as_deref()), ("google", Some("blue")));
        assert_eq!(get_event(&conn, "cal:3:k1").unwrap().unwrap().title, "Home match");
        assert_eq!(get_event(&conn, "google:1:e2").unwrap().unwrap().title, "Lunch");
        assert!(get_event(&conn, "cal:3:nope").unwrap().is_none());
        assert_eq!(parse_cal_id("cal:3:k1"), Some((3, "k1")));
        // A hidden calendar shows nothing.
        conn.execute("UPDATE cal_calendars SET visible = 0", []).unwrap();
        let events = events_in_range(&conn, "2026-12-01T00:00:00", "2026-12-08T00:00:00").unwrap();
        assert!(!events.iter().any(|e| e.source == "subscription"));
    }

    #[test]
    fn google_reminders_fire_once_in_their_window() {
        let conn = db::pool::open_test_db();
        google_fixture(&conn);
        // 08:50 is Standup's default reminder (10 min).
        let due = due_reminders(&conn, at("2026-12-03T08:49:00Z"), at("2026-12-03T08:50:00Z")).unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!((due[0].title.as_str(), due[0].minutes_before, due[0].id.as_str()), ("Standup", 10, "google:1:e1"));
        // Lunch's own reminders (30 and 5 min) replace the default.
        let due = due_reminders(&conn, at("2026-12-03T10:00:00Z"), at("2026-12-03T11:00:00Z")).unwrap();
        let mut mins: Vec<i64> = due.iter().map(|d| d.minutes_before).collect();
        mins.sort();
        assert_eq!(mins, vec![5, 30]);
        assert!(due_reminders(&conn, at("2026-12-03T08:50:00Z"), at("2026-12-03T08:51:00Z")).unwrap().is_empty());
    }

    #[test]
    fn subscriptions_remind_only_when_asked() {
        let conn = db::pool::open_test_db();
        feed_fixture(&conn, None);
        assert!(due_reminders(&conn, at("2026-12-03T17:00:00Z"), at("2026-12-03T18:00:00Z")).unwrap().is_empty());
        conn.execute("UPDATE cal_calendars SET reminder_minutes = 15", []).unwrap();
        let due = due_reminders(&conn, at("2026-12-03T17:44:00Z"), at("2026-12-03T17:45:00Z")).unwrap();
        assert_eq!(due.iter().map(|d| (d.title.as_str(), d.minutes_before)).collect::<Vec<_>>(), [("Home match", 15)]);
        // Floating times in the user's zone (Stockholm: 10:00 = 09:00Z).
        db::calendar::remember_time_zone(&conn, Some("Europe/Stockholm")).unwrap();
        let due = due_reminders(&conn, at("2026-12-04T08:44:00Z"), at("2026-12-04T08:45:00Z")).unwrap();
        assert_eq!(due.iter().map(|d| d.title.as_str()).collect::<Vec<_>>(), ["Local kick-off"]);
        assert_eq!(due[0].start, "2026-12-04T09:00:00Z");
    }

    #[test]
    fn colours_map_to_the_palette() {
        assert_eq!(nearest_color("#039be5"), "blue");
        assert_eq!(nearest_color("#d50000"), "red");
        assert_eq!(nearest_color("#33b679"), "green");
        assert_eq!(nearest_color("teal"), "teal");
        assert_eq!(nearest_color("bad"), "blue");
    }

    #[test]
    fn all_day_events_end_on_their_last_day() {
        assert_eq!(
            shown_times("2026-12-24".into(), "2026-12-25".into(), true),
            ("2026-12-24T00:00:00".to_string(), "2026-12-24T23:59:59".to_string())
        );
        let timed = ("2026-12-03T08:30:00Z".to_string(), "2026-12-03T09:30:00Z".to_string());
        assert_eq!(shown_times(timed.0.clone(), timed.1.clone(), false), timed);
    }
}
