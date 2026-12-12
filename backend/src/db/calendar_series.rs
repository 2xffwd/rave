//! Recurring events in Rave's own calendar: checking a rule from the event
//! form, and changing or deleting one occurrence, this and the following ones,
//! or the whole series.
//!
//! Storage follows iCalendar: the master row keeps DTSTART and the RRULE; a
//! removed occurrence is listed in the master's `exdates`; a changed one is a
//! row of its own (an override, RECURRENCE-ID semantics) whose id is the
//! occurrence id `<master>_<original start>` and whose `series_id` /
//! `recurrence_id` name the series and the original start. "This and
//! following" splits the series: the old master ends before the occurrence
//! (UNTIL), and a new master starts at it.

use chrono::{Duration, NaiveDateTime, TimeZone};
use rusqlite::{params, Connection};
use uuid::Uuid;

use super::calendar::{
    format_stored_time, get_event, get_row, occurrence_id, occurrence_starts_max, parse_exdates, parse_stored_time,
    split_occurrence_id, virtual_occurrence, CalendarEvent, CreateEvent, TimeForm, UpdateEvent,
};

/// Which occurrences a change or deletion applies to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    /// Only this occurrence.
    #[default]
    This,
    /// This occurrence and the ones after it.
    Following,
    /// Every occurrence.
    All,
}

/// Longest rule the form may send.
const MAX_RULE_LEN: usize = 300;
/// Most occurrences a rule with COUNT may have.
pub const MAX_COUNT: u32 = 1000;
/// Largest INTERVAL.
const MAX_INTERVAL: u32 = 999;

/// Check and normalise a rule from the event form: an RFC 5545 RRULE value
/// (`FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,WE;UNTIL=20270331`), optionally with
/// `RRULE:` in front. Only daily to yearly rules with the parts a calendar
/// form offers; COUNT at most 1000; not both COUNT and UNTIL. Returns the
/// value without `RRULE:`, parts upper-cased.
pub fn validate_rule(rule: &str) -> Result<String, String> {
    let rule = rule.trim();
    let rule = rule.strip_prefix("RRULE:").or_else(|| rule.strip_prefix("rrule:")).unwrap_or(rule);
    if rule.is_empty() || rule.len() > MAX_RULE_LEN || rule.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("The repeat rule is empty, too long or not one line".into());
    }
    let mut parts: Vec<(String, String)> = Vec::new();
    for part in rule.split(';').filter(|p| !p.is_empty()) {
        let (k, v) = part.split_once('=').ok_or_else(|| format!("Not a rule part: {part}"))?;
        let (k, v) = (k.to_ascii_uppercase(), v.to_ascii_uppercase());
        if parts.iter().any(|(pk, _)| *pk == k) {
            return Err(format!("{k} given twice"));
        }
        let number = |max: u32| v.parse::<u32>().ok().filter(|n| (1..=max).contains(n)).ok_or_else(|| format!("{k} must be 1 to {max}"));
        match k.as_str() {
            "FREQ" => {
                if !matches!(v.as_str(), "DAILY" | "WEEKLY" | "MONTHLY" | "YEARLY") {
                    return Err(format!("Repeating {v} is not supported (daily to yearly only)"));
                }
            }
            "INTERVAL" => {
                number(MAX_INTERVAL)?;
            }
            "COUNT" => {
                number(MAX_COUNT)?;
            }
            "UNTIL" => {
                let ok = match v.len() {
                    8 => v.bytes().all(|b| b.is_ascii_digit()),
                    15 | 16 => v.as_bytes()[8] == b'T' && v[..8].bytes().chain(v[9..15].bytes()).all(|b| b.is_ascii_digit()) && (v.len() == 15 || v.ends_with('Z')),
                    _ => false,
                };
                if !ok {
                    return Err(format!("UNTIL is not a date: {v}"));
                }
            }
            "BYDAY" => {
                for d in v.split(',') {
                    let day = d.trim_start_matches(['+', '-', '0', '1', '2', '3', '4', '5', '6', '7', '8', '9']);
                    let n = &d[..d.len() - day.len()];
                    let n_ok = n.is_empty() || n.trim_start_matches(['+', '-']).parse::<i32>().is_ok_and(|n| (1..=5).contains(&n));
                    if !matches!(day, "MO" | "TU" | "WE" | "TH" | "FR" | "SA" | "SU") || !n_ok {
                        return Err(format!("Not a weekday: {d}"));
                    }
                }
            }
            "BYMONTHDAY" => {
                for d in v.split(',') {
                    if !d.parse::<i32>().is_ok_and(|n| n != 0 && (-31..=31).contains(&n)) {
                        return Err(format!("Not a day of the month: {d}"));
                    }
                }
            }
            "BYMONTH" => {
                for m in v.split(',') {
                    if !m.parse::<u32>().is_ok_and(|n| (1..=12).contains(&n)) {
                        return Err(format!("Not a month: {m}"));
                    }
                }
            }
            "BYSETPOS" => {
                if !v.parse::<i32>().is_ok_and(|n| n != 0 && (-5..=5).contains(&n)) {
                    return Err(format!("BYSETPOS out of range: {v}"));
                }
            }
            "WKST" => {
                if !matches!(v.as_str(), "MO" | "TU" | "WE" | "TH" | "FR" | "SA" | "SU") {
                    return Err(format!("Not a weekday: {v}"));
                }
            }
            // BYHOUR, BYMINUTE, BYSECOND, BYYEARDAY, BYWEEKNO and anything
            // else: not something the form makes, and BY* time parts can
            // multiply occurrences far beyond COUNT's intent.
            _ => return Err(format!("{k} is not supported in a repeat rule")),
        }
        parts.push((k, v));
    }
    if !parts.iter().any(|(k, _)| k == "FREQ") {
        return Err("The repeat rule has no FREQ".into());
    }
    if parts.iter().any(|(k, _)| k == "COUNT") && parts.iter().any(|(k, _)| k == "UNTIL") {
        return Err("A repeat rule ends either after a number of times or on a date, not both".into());
    }
    // FREQ first, as calendars write it.
    parts.sort_by_key(|(k, _)| k != "FREQ");
    let out = parts.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(";");
    // The rrule crate must read it too (it is what expands it).
    format!("DTSTART:20260101T090000Z\nRRULE:{}", super::calendar::utc_until(&localize_until(&out, TimeForm::Floating, None)))
        .parse::<rrule::RRuleSet>()
        .map_err(|e| format!("Not a valid repeat rule: {e}"))?;
    Ok(out)
}

/// Whether two rules say the same (parts in any order and case).
pub fn same_rule(a: &str, b: &str) -> bool {
    let parts = |r: &str| {
        let r = r.trim();
        let r = r.strip_prefix("RRULE:").unwrap_or(r);
        let mut v: Vec<String> = r.split(';').filter(|p| !p.is_empty()).map(str::to_ascii_uppercase).collect();
        v.sort();
        v
    };
    parts(a) == parts(b)
}

/// The rule the form sent, unless it is the series' own (the form sends the
/// rule it shows also when the repetition was not touched): `Some("")` ends
/// the repetition.
fn changed_rule(data: &UpdateEvent, master: &CalendarEvent, form: TimeForm, tz: Option<&str>) -> Option<String> {
    let r = data.recurrence_rule.as_deref()?;
    if r.trim().is_empty() {
        return Some(String::new());
    }
    let r = localize_until(r, form, tz);
    (!master.recurrence_rule.as_deref().is_some_and(|m| same_rule(m, &r))).then_some(r)
}

/// The value of one part of a rule.
pub fn rule_part<'a>(rule: &'a str, key: &str) -> Option<&'a str> {
    rule.split(';').find_map(|p| p.split_once('=').filter(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v))
}

/// `rule` without the parts named in `drop`, plus `add`.
pub fn rule_with(rule: &str, drop: &[&str], add: &[(&str, String)]) -> String {
    let mut parts: Vec<String> = rule
        .split(';')
        .filter(|p| !p.is_empty())
        .filter(|p| !drop.iter().any(|d| p.split_once('=').is_some_and(|(k, _)| k.eq_ignore_ascii_case(d))))
        .map(str::to_string)
        .collect();
    parts.extend(add.iter().map(|(k, v)| format!("{k}={v}")));
    parts.join(";")
}

/// A date-only UNTIL (what the form sends: "ends on 31 March") made to match
/// the series' start, as RFC 5545 asks: kept for all-day events, the end of
/// that day as wall-clock time for floating ones, and that instant in UTC
/// (in `tz`) for UTC ones.
pub fn localize_until(rule: &str, form: TimeForm, tz: Option<&str>) -> String {
    let Some(until) = rule_part(rule, "UNTIL").filter(|u| u.len() == 8) else { return rule.to_string() };
    let Ok(day) = chrono::NaiveDate::parse_from_str(until, "%Y%m%d") else { return rule.to_string() };
    let end = day.and_hms_opt(23, 59, 59).unwrap_or_default();
    let value = match form {
        TimeForm::Date => return rule.to_string(),
        TimeForm::Floating => end.format("%Y%m%dT%H%M%S").to_string(),
        TimeForm::Utc => {
            let zone: chrono_tz::Tz = tz.and_then(|z| z.parse().ok()).unwrap_or(chrono_tz::UTC);
            let at = zone.from_local_datetime(&end).earliest().map_or(end, |d| d.naive_utc());
            at.format("%Y%m%dT%H%M%SZ").to_string()
        }
    };
    rule_with(rule, &["UNTIL"], &[("UNTIL", value)])
}

/// UNTIL for a series that must end before `split` (an occurrence's start):
/// the day before for all-day series, one second before otherwise.
fn until_before(split: NaiveDateTime, form: TimeForm) -> String {
    match form {
        TimeForm::Date => (split.date() - Duration::days(1)).format("%Y%m%d").to_string(),
        TimeForm::Floating => (split - Duration::seconds(1)).format("%Y%m%dT%H%M%S").to_string(),
        TimeForm::Utc => (split - Duration::seconds(1)).format("%Y%m%dT%H%M%SZ").to_string(),
    }
}

/// Occurrences of a series starting before `split`.
pub fn count_before(id: &str, rule: &str, start: NaiveDateTime, form: TimeForm, split: NaiveDateTime) -> usize {
    if split <= start {
        return 0;
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(200);
    occurrence_starts_max(id, rule, start, form, (start, split - Duration::seconds(1)), deadline, MAX_COUNT as usize + 1)
        .map_or(0, |v| v.len())
}

/// The rules of the two halves of a series split at an occurrence: the old
/// one ends before it (COUNT becomes UNTIL), the new one keeps the rest of a
/// COUNT. `count_before`: occurrences before the split.
pub fn split_rules(rule: &str, split: NaiveDateTime, form: TimeForm, count_before: usize) -> (String, String) {
    let old = rule_with(rule, &["UNTIL", "COUNT"], &[("UNTIL", until_before(split, form))]);
    let new = match rule_part(rule, "COUNT").and_then(|c| c.parse::<usize>().ok()) {
        Some(n) => rule_with(rule, &["COUNT"], &[("COUNT", n.saturating_sub(count_before).max(1).to_string())]),
        None => rule.to_string(),
    };
    (old, new)
}

/// What an id names in Rave's own calendar.
enum Target {
    /// An event that does not repeat (or an id nothing is known about).
    Single,
    /// An occurrence of a series: its master, original start (as stored) and
    /// the override row when it was changed before.
    Occurrence { master: Box<CalendarEvent>, rid: String, changed: Option<Box<CalendarEvent>> },
}

fn locate(conn: &Connection, id: &str) -> Result<Option<Target>, String> {
    if let Some(row) = get_row(conn, id)? {
        // A master: its first occurrence.
        if row.recurrence_rule.is_some() && row.series_id.is_none() {
            let rid = row.start_time.clone();
            return Ok(Some(Target::Occurrence { master: Box::new(row), rid, changed: None }));
        }
        // A changed occurrence of a series that still exists.
        if let (Some(sid), Some(rid)) = (row.series_id.clone(), row.recurrence_id.clone())
            && let Some(master) = get_row(conn, &sid)?
        {
            return Ok(Some(Target::Occurrence { master: Box::new(master), rid, changed: Some(Box::new(row)) }));
        }
        return Ok(Some(Target::Single));
    }
    let Some((master_id, rid)) = split_occurrence_id(id) else { return Ok(None) };
    let Some(master) = get_row(conn, master_id)?.filter(|m| m.recurrence_rule.is_some()) else { return Ok(None) };
    if virtual_occurrence(&master, &rid).is_none() {
        return Ok(None);
    }
    Ok(Some(Target::Occurrence { master: Box::new(master), rid, changed: None }))
}

/// Read a time from the form in a series' form: floating form times are
/// converted to UTC (in `tz`) for a UTC series.
fn in_form(value: &str, form: TimeForm, tz: Option<&str>) -> Option<NaiveDateTime> {
    let (t, f) = parse_stored_time(value)?;
    Some(match (f, form) {
        (TimeForm::Floating, TimeForm::Utc) => {
            let zone: chrono_tz::Tz = tz.and_then(|z| z.parse().ok()).unwrap_or(chrono_tz::UTC);
            zone.from_local_datetime(&t).earliest().map_or(t, |d| d.naive_utc())
        }
        (TimeForm::Utc, TimeForm::Floating) => {
            let zone: chrono_tz::Tz = tz.and_then(|z| z.parse().ok()).unwrap_or(chrono_tz::UTC);
            zone.from_utc_datetime(&t).naive_local()
        }
        _ => t,
    })
}

/// `base` with the fields of `data` that are set.
fn merged(base: &CalendarEvent, data: &UpdateEvent) -> CalendarEvent {
    let mut e = base.clone();
    macro_rules! take {
        ($($f:ident),*) => { $( if let Some(v) = &data.$f { e.$f = v.clone(); } )* };
    }
    take!(title, description, location, start_time, end_time, attendees, organizer, status);
    if let Some(v) = data.all_day {
        e.all_day = v;
    }
    if let Some(v) = &data.meeting_url {
        e.meeting_url = Some(v.clone());
    }
    if let Some(v) = &data.color {
        e.color = Some(v.clone());
    }
    if data.reminder_minutes.is_some() {
        e.reminder_minutes = data.reminder_minutes;
    }
    if let Some(tz) = super::calendar::valid_time_zone(data.time_zone.as_deref()) {
        e.time_zone = Some(tz);
    }
    e
}

/// Write a whole event row (insert or replace) with the series columns.
fn write_row(conn: &Connection, e: &CalendarEvent) -> Result<(), String> {
    conn.execute(
        "INSERT OR REPLACE INTO calendar_events
            (id, title, description, location, start_time, end_time, all_day, recurrence_rule, attendees, organizer,
             status, source, source_uid, source_message_uid, source_message_folder, meeting_url, color, reminder_minutes,
             created_at, updated_at, time_zone, series_id, recurrence_id, exdates)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18,
                 COALESCE(NULLIF(?19, ''), strftime('%Y-%m-%dT%H:%M:%SZ', 'now')), strftime('%Y-%m-%dT%H:%M:%SZ', 'now'),
                 ?20, ?21, ?22, ?23)",
        params![
            e.id,
            e.title,
            e.description,
            e.location,
            e.start_time,
            e.end_time,
            e.all_day as i32,
            e.recurrence_rule,
            e.attendees,
            e.organizer,
            e.status,
            e.source,
            e.source_uid,
            e.source_message_uid,
            e.source_message_folder,
            e.meeting_url.as_deref().and_then(|u| crate::calendar::safe_link(u, false)),
            e.color,
            e.reminder_minutes,
            e.created_at,
            super::calendar::valid_time_zone(e.time_zone.as_deref()),
            e.series_id,
            e.recurrence_id,
            e.exdates,
        ],
    )
    .map(|_| ())
    .map_err(|e| format!("Failed to save event: {e}"))
}

/// Override rows of a series.
fn overrides(conn: &Connection, master: &str) -> Result<Vec<CalendarEvent>, String> {
    let ids: Vec<String> = conn
        .prepare("SELECT id FROM calendar_events WHERE series_id = ?1")
        .and_then(|mut st| st.query_map([master], |r| r.get(0))?.collect())
        .map_err(|e| format!("Failed to read changed occurrences: {e}"))?;
    let mut out = Vec::new();
    for id in ids {
        if let Some(row) = get_row(conn, &id)? {
            out.push(row);
        }
    }
    Ok(out)
}

fn delete_row(conn: &Connection, id: &str) -> Result<(), String> {
    conn.execute("DELETE FROM calendar_events WHERE id = ?1", [id]).map(|_| ()).map_err(|e| format!("Failed to delete event: {e}"))
}

fn exdates_json(list: &[String]) -> Option<String> {
    (!list.is_empty()).then(|| serde_json::to_string(list).unwrap_or_else(|_| "[]".into()))
}

/// Start, end and form of an event, as naive times.
fn times(e: &CalendarEvent) -> Option<(NaiveDateTime, NaiveDateTime, TimeForm)> {
    let (s, form) = parse_stored_time(&e.start_time)?;
    let end = parse_stored_time(&e.end_time).map_or(s, |(t, _)| t);
    Some((s, end, form))
}

/// Change an event; for an occurrence of a series, `scope` says which ones.
/// `data.recurrence_rule` must already be checked ([`validate_rule`]); an
/// empty rule ends the repetition. Returns the changed event (for "all", the
/// edited occurrence where it still exists, else the master).
pub fn update_scoped(conn: &Connection, id: &str, data: &UpdateEvent, scope: Scope) -> Result<Option<CalendarEvent>, String> {
    let tx = crate::db::write_tx(conn).map_err(|e| e.to_string())?;
    let out = match locate(&tx, id)? {
        None => return Ok(None),
        Some(Target::Single) => {
            let updated = super::calendar::update_event(&tx, id, data)?;
            // A rule given to a single event: its UNTIL fitted to the start.
            match updated {
                Some(e) if e.recurrence_rule.is_some() => {
                    let form = parse_stored_time(&e.start_time).map_or(TimeForm::Floating, |(_, f)| f);
                    let rule = localize_until(e.recurrence_rule.as_deref().unwrap_or_default(), form, e.time_zone.as_deref());
                    tx.execute("UPDATE calendar_events SET recurrence_rule = ?2 WHERE id = ?1", params![id, rule]).map_err(|e| e.to_string())?;
                    get_row(&tx, id)?
                }
                other => other,
            }
        }
        Some(Target::Occurrence { master, rid, changed }) => {
            let first = parse_stored_time(&rid).map(|(t, _)| t) == parse_stored_time(&master.start_time).map(|(t, _)| t);
            match scope {
                Scope::This => Some(update_this(&tx, &master, &rid, changed.as_deref(), data)?),
                Scope::Following if !first => Some(update_following(&tx, &master, &rid, changed.as_deref(), data)?),
                _ => Some(update_all(&tx, &master, &rid, changed.as_deref(), data)?),
            }
        }
    };
    tx.commit().map_err(|e| e.to_string())?;
    Ok(out)
}

fn update_this(conn: &Connection, master: &CalendarEvent, rid: &str, changed: Option<&CalendarEvent>, data: &UpdateEvent) -> Result<CalendarEvent, String> {
    let base = match changed {
        Some(c) => c.clone(),
        None => virtual_occurrence(master, rid).ok_or("Occurrence not found")?,
    };
    let mut e = merged(&base, data);
    e.id = occurrence_id(&master.id, rid);
    e.recurrence_rule = None;
    e.series_id = Some(master.id.clone());
    e.recurrence_id = Some(rid.to_string());
    e.exdates = None;
    e.created_at = changed.map(|c| c.created_at.clone()).unwrap_or_default();
    write_row(conn, &e)?;
    get_event(conn, &e.id)?.ok_or_else(|| "Changed occurrence not found".to_string())
}

fn update_following(
    conn: &Connection,
    master: &CalendarEvent,
    rid: &str,
    changed: Option<&CalendarEvent>,
    data: &UpdateEvent,
) -> Result<CalendarEvent, String> {
    let (m_start, _, form) = times(master).ok_or("Unreadable series start")?;
    let (split, _) = parse_stored_time(rid).ok_or("Unreadable occurrence")?;
    let rule = master.recurrence_rule.clone().unwrap_or_default();
    let before = count_before(&master.id, &rule, m_start, form, split);
    let (old_rule, rest_rule) = split_rules(&rule, split, form, before);

    // The new series: this occurrence as edited, with the rest of the rule
    // or the rule the form sent.
    let base = match changed {
        Some(c) => c.clone(),
        None => virtual_occurrence(master, rid).ok_or("Occurrence not found")?,
    };
    let mut new = merged(&base, data);
    new.id = Uuid::new_v4().to_string();
    new.series_id = None;
    new.recurrence_id = None;
    new.created_at = String::new();
    let new_rule = changed_rule(data, master, parse_stored_time(&new.start_time).map_or(form, |(_, f)| f), new.time_zone.as_deref());
    new.recurrence_rule = match &new_rule {
        Some(r) if r.is_empty() => None,
        Some(r) => Some(r.clone()),
        None => Some(rest_rule),
    };
    // Exceptions after the split follow the new series while its occurrences
    // stay where they were; otherwise they are dropped.
    let same_times = parse_stored_time(&new.start_time).map(|(t, _)| t) == Some(split) && new_rule.is_none();
    let (keep, moved): (Vec<String>, Vec<String>) = master
        .exdates
        .as_deref()
        .map(parse_exdates)
        .unwrap_or_default()
        .into_iter()
        .partition(|x| parse_stored_time(x).is_some_and(|(t, _)| t < split));
    new.exdates = if same_times && new.recurrence_rule.is_some() { exdates_json(&moved) } else { None };
    write_row(conn, &new)?;

    for o in overrides(conn, &master.id)? {
        let Some((orid, _)) = o.recurrence_id.as_deref().and_then(parse_stored_time) else { continue };
        if orid < split {
            continue;
        }
        delete_row(conn, &o.id)?;
        if same_times && new.recurrence_rule.is_some() && o.id != base.id {
            let mut o = o.clone();
            let r = o.recurrence_id.clone().unwrap_or_default();
            o.id = occurrence_id(&new.id, &r);
            o.series_id = Some(new.id.clone());
            write_row(conn, &o)?;
        }
    }

    // The old series ends before this occurrence.
    let mut old = master.clone();
    old.recurrence_rule = Some(old_rule);
    old.exdates = exdates_json(&keep);
    write_row(conn, &old)?;

    get_event(conn, &new.id)?.ok_or_else(|| "New series not found".to_string())
}

fn update_all(conn: &Connection, master: &CalendarEvent, rid: &str, changed: Option<&CalendarEvent>, data: &UpdateEvent) -> Result<CalendarEvent, String> {
    let (m_start, m_end, form) = times(master).ok_or("Unreadable series start")?;
    let tz = super::calendar::valid_time_zone(data.time_zone.as_deref()).or(master.time_zone.clone());
    let (rid_t, _) = parse_stored_time(rid).ok_or("Unreadable occurrence")?;
    // What the user saw: the occurrence as it was shown.
    let (shown_start, shown_end) = match changed {
        Some(c) => (
            in_form(&c.start_time, form, tz.as_deref()).unwrap_or(rid_t),
            in_form(&c.end_time, form, tz.as_deref()).unwrap_or(rid_t + (m_end - m_start)),
        ),
        None => (rid_t, rid_t + (m_end - m_start)),
    };
    let new_start = data.start_time.as_deref().and_then(|s| in_form(s, form, tz.as_deref())).unwrap_or(shown_start);
    let new_end = data.end_time.as_deref().and_then(|s| in_form(s, form, tz.as_deref())).unwrap_or(shown_end);
    // A moved occurrence moves the series by as much; the length is the new one.
    let delta = new_start - shown_start;
    let duration = (new_end - new_start).max(Duration::zero());

    let old = master.clone();
    let mut m = merged(master, data);
    m.start_time = format_stored_time(m_start + delta, form);
    m.end_time = format_stored_time(m_start + delta + duration, form);
    let new_rule = changed_rule(data, master, form, tz.as_deref());
    let rule_changed = new_rule.is_some();
    match new_rule {
        Some(r) if r.is_empty() => m.recurrence_rule = None,
        Some(r) => m.recurrence_rule = Some(r),
        None => m.recurrence_rule = master.recurrence_rule.clone(),
    }
    let shift = |x: &str| parse_stored_time(x).map(|(t, f)| format_stored_time(t + delta, f));
    m.exdates = match &m.recurrence_rule {
        None => None,
        Some(_) => exdates_json(&old.exdates.as_deref().map(parse_exdates).unwrap_or_default().iter().filter_map(|x| shift(x)).collect::<Vec<_>>()),
    };
    write_row(conn, &m)?;

    for o in overrides(conn, &master.id)? {
        delete_row(conn, &o.id)?;
        // No longer a series (or the edited occurrence itself): the changes go.
        if m.recurrence_rule.is_none() || changed.is_some_and(|c| c.id == o.id) {
            continue;
        }
        let Some(orid) = o.recurrence_id.as_deref().and_then(shift) else { continue };
        let mut n = o.clone();
        // Fields the occurrence kept from the series follow the series.
        macro_rules! follow {
            ($($f:ident),*) => { $( if n.$f == old.$f { n.$f = m.$f.clone(); } )* };
        }
        follow!(title, description, location, attendees, organizer, status, meeting_url, color, reminder_minutes, all_day);
        // An occurrence that was not moved moves with the series.
        let was = o.recurrence_id.as_deref().and_then(parse_stored_time).map(|(t, _)| t);
        if in_form(&o.start_time, form, tz.as_deref()) == was && !rule_changed {
            let (t, f) = parse_stored_time(&orid).unwrap_or((m_start, form));
            n.start_time = orid.clone();
            n.end_time = format_stored_time(t + duration, f);
        }
        n.id = occurrence_id(&m.id, &orid);
        n.recurrence_id = Some(orid);
        write_row(conn, &n)?;
    }

    let edited = occurrence_id(&m.id, &format_stored_time(rid_t + delta, form));
    Ok(match get_event(conn, &edited)? {
        Some(e) => e,
        None => get_event(conn, &m.id)?.ok_or("Series not found")?,
    })
}

/// Delete an event; for an occurrence of a series, `scope` says which ones.
/// Returns whether anything was deleted.
pub fn delete_scoped(conn: &Connection, id: &str, scope: Scope) -> Result<bool, String> {
    let tx = crate::db::write_tx(conn).map_err(|e| e.to_string())?;
    let done = match locate(&tx, id)? {
        None => false,
        Some(Target::Single) => {
            // A changed occurrence whose series is gone, or a plain event.
            delete_row(&tx, id)?;
            true
        }
        Some(Target::Occurrence { master, rid, changed }) => {
            let first = parse_stored_time(&rid).map(|(t, _)| t) == parse_stored_time(&master.start_time).map(|(t, _)| t);
            match scope {
                Scope::This => {
                    if let Some(c) = changed {
                        delete_row(&tx, &c.id)?;
                    }
                    let mut list = master.exdates.as_deref().map(parse_exdates).unwrap_or_default();
                    if !list.contains(&rid) {
                        list.push(rid);
                    }
                    tx.execute("UPDATE calendar_events SET exdates = ?2, updated_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now') WHERE id = ?1", params![master.id, exdates_json(&list)])
                        .map_err(|e| e.to_string())?;
                }
                Scope::Following if !first => {
                    let (m_start, _, form) = times(&master).ok_or("Unreadable series start")?;
                    let (split, _) = parse_stored_time(&rid).ok_or("Unreadable occurrence")?;
                    let rule = master.recurrence_rule.clone().unwrap_or_default();
                    let (old_rule, _) = split_rules(&rule, split, form, count_before(&master.id, &rule, m_start, form, split));
                    let keep: Vec<String> = master
                        .exdates
                        .as_deref()
                        .map(parse_exdates)
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|x| parse_stored_time(x).is_some_and(|(t, _)| t < split))
                        .collect();
                    tx.execute(
                        "UPDATE calendar_events SET recurrence_rule = ?2, exdates = ?3, updated_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now') WHERE id = ?1",
                        params![master.id, old_rule, exdates_json(&keep)],
                    )
                    .map_err(|e| e.to_string())?;
                    for o in overrides(&tx, &master.id)? {
                        if o.recurrence_id.as_deref().and_then(parse_stored_time).is_some_and(|(t, _)| t >= split) {
                            delete_row(&tx, &o.id)?;
                        }
                    }
                }
                _ => {
                    tx.execute("DELETE FROM calendar_events WHERE id = ?1 OR series_id = ?1", [&master.id]).map_err(|e| e.to_string())?;
                }
            }
            true
        }
    };
    tx.commit().map_err(|e| e.to_string())?;
    Ok(done)
}

/// A new event's rule, checked, with a date-only UNTIL fitted to its start.
pub fn prepare_new_rule(data: &mut CreateEvent) -> Result<(), String> {
    data.recurrence_rule = match data.recurrence_rule.take().filter(|r| !r.trim().is_empty()) {
        None => None,
        Some(r) => {
            let r = validate_rule(&r)?;
            let form = parse_stored_time(&data.start_time).map_or(TimeForm::Floating, |(_, f)| f);
            Some(localize_until(&r, form, data.time_zone.as_deref()))
        }
    };
    Ok(())
}

#[cfg(test)]
#[path = "calendar_series_tests.rs"]
mod tests;
