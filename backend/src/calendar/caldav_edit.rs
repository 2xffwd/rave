//! Changing events in CalDAV calendars from Rave (calendars the server lets
//! the user write to: `cal_calendars.writable`, from
//! `current-user-privilege-set`).
//!
//! - **Writes** over the account's WebDAV session (credentials pinned to its
//!   origins, never redirected): a new event is `PUT <calendar>/<uuid>.ics`
//!   with `If-None-Match: *`, a change `PUT` with `If-Match: <etag>`, a
//!   deletion `DELETE` with `If-Match`. A 412 (changed on the server since)
//!   fetches the object, applies the same change to it and tries once more;
//!   a second 412 is a conflict: the fresh copy is stored, so the calendar
//!   shows what the server has, and the user is told. A PUT answered without
//!   an ETag may have been changed by the server: the object is fetched.
//!   The stored copy and its instances are updated from what the server
//!   holds after the write.
//! - **Surgical edits** ([`ical_edit`](super::super::ical_edit)): only the
//!   properties the user changed are written (SUMMARY, DTSTART/DTEND with
//!   their TZID, LOCATION, DESCRIPTION, URL, RRULE, EXDATE, ATTENDEE); every
//!   other line stays as the server sent it. SEQUENCE is raised, DTSTAMP and
//!   LAST-MODIFIED set. New events: PRODID `-//Rave//EN`, `TZID=<IANA>` with
//!   a generated VTIMEZONE, UID `<uuid>@<host>`.
//! - **Recurrence** as Rave's own calendar and Google: *this* adds or
//!   changes a RECURRENCE-ID override in the same object (deleting it adds an
//!   EXDATE to the master and drops the override, never the object); *this
//!   and following* ends the master with UNTIL (COUNT becomes UNTIL; later
//!   EXDATEs and overrides go with the rest) and creates a new object for the
//!   rest, undone if the old one cannot be written; *all* changes the master,
//!   a moved occurrence moving the series by as much on its own wall clock
//!   (so 09:00 stays 09:00 across daylight saving), EXDATEs and overrides
//!   moving with it. Rules are checked with `calendar_series::validate_rule`.
//! - **Meetings:** only the organizer changes one (an attendee's copy is
//!   refused); answering an invitation sets the user's PARTSTAT in their
//!   copy ([`CalDavAccounts::respond`]): a server that schedules
//!   (`calendar-auto-schedule`) tells the organizer, otherwise the caller
//!   mails the iMIP REPLY.

use chrono::{DateTime, Duration, NaiveDate, NaiveDateTime, Utc};
use chrono_tz::Tz;
use rusqlite::{params, Connection, OptionalExtension};

use super::super::caldav::{self, Fetched, Precondition, Written};
use super::super::ical_edit::{self as ie, Component, Dt, DtProp, Ical};
use super::*;
use crate::db::calendar::{parse_stored_time, TimeForm};
use crate::db::calendar_series::{count_before, localize_until, rule_part, rule_with, split_rules, Scope};

/// Why a change was not made.
#[derive(Debug, Clone, PartialEq)]
pub enum EditError {
    NotFound,
    /// A subscription, a calendar the server does not let the user write to.
    ReadOnly,
    /// A meeting someone else organizes.
    NotOrganizer,
    /// Changed on the server meanwhile (the fresh copy is stored).
    Conflict,
    /// Not something Rave can write (a series without a rule, no UID).
    Invalid(String),
    /// The server failed or refused.
    Server(FetchFail),
    Internal(String),
}

impl From<FetchFail> for EditError {
    fn from(f: FetchFail) -> Self {
        EditError::Server(f)
    }
}

pub(crate) fn internal(e: String) -> EditError {
    EditError::Internal(e)
}

/// What the event form says (every field; an update merges the stored ones).
#[derive(Debug, Clone)]
pub struct EventInput {
    pub title: String,
    pub description: String,
    pub location: String,
    /// The form's times: floating in `zone` (`YYYY-MM-DDTHH:MM:SS`), or with
    /// an offset; all-day events from 00:00 on the first day to the last day.
    pub start: String,
    pub end: String,
    pub all_day: bool,
    /// The browser's zone.
    pub zone: Tz,
    pub meeting_url: Option<String>,
    pub attendees: Vec<String>,
    /// A checked rule: `Some("")` ends the repetition, `None` leaves it.
    pub rule: Option<String>,
    pub reminder_minutes: Option<i64>,
}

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

/// A form or stored time as an instant (floating ones in `zone`).
fn instant(v: &str, zone: Tz) -> Option<DateTime<Utc>> {
    if let Ok(dt) = DateTime::parse_from_rfc3339(v.trim()) {
        return Some(dt.with_timezone(&Utc));
    }
    match parse_stored_time(v)? {
        (t, TimeForm::Utc) => Some(t.and_utc()),
        (t, _) => ie::instant_in(zone, t),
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
        let e = instant(&input.end, input.zone)?;
        Some(Times::Timed(s, e.max(s)))
    }

    /// As stored in `cal_events` (dates with the day after the last).
    fn of_stored(start: &str, end: &str, all_day: bool, zone: Tz) -> Option<Times> {
        if all_day {
            let s = day(start)?;
            return Some(Times::Dates(s, day(end).unwrap_or(s).max(s.succ_opt()?)));
        }
        let s = instant(start, zone)?;
        Some(Times::Timed(s, instant(end, zone).unwrap_or(s).max(s)))
    }
}

/// What the user changed, against what they were shown.
#[derive(Debug, Clone, Default, PartialEq)]
struct Change {
    summary: Option<String>,
    description: Option<String>,
    location: Option<String>,
    url: Option<String>,
    times: Option<Times>,
    rule: Option<String>,
    attendees: Option<Vec<String>>,
    reminder: Option<i64>,
}

fn addresses(list: &[String]) -> Vec<String> {
    let mut v: Vec<String> = list.iter().map(|a| a.trim().to_lowercase()).filter(|a| a.contains('@')).collect();
    v.sort();
    v.dedup();
    v
}

/// The event as the user saw it (a `cal_events` row and its object).
#[derive(Debug, Clone)]
struct Shown {
    cal: i64,
    source: i64,
    /// The calendar collection's URL.
    collection: String,
    href: String,
    url_path: String,
    etag: Option<String>,
    raw: String,
    uid: Option<String>,
    occurrence: Option<String>,
    summary: String,
    description: String,
    location: String,
    start: String,
    end: String,
    all_day: bool,
    meeting_url: Option<String>,
    attendees: Vec<String>,
    rule: Option<String>,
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
    if let Some(u) = input.meeting_url.as_deref().map(str::trim).filter(|u| !u.is_empty())
        && shown.meeting_url.as_deref() != Some(u)
    {
        c.url = Some(u.to_string());
    }
    let asked = Times::of_form(input);
    if asked.is_some() && asked != Times::of_stored(&shown.start, &shown.end, shown.all_day, input.zone) {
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
    c.reminder = input.reminder_minutes.filter(|m| (0..=40_320).contains(m));
    c
}

/// What a change needs besides the object.
#[derive(Debug, Clone)]
struct Ctx {
    zone: Tz,
    now: DateTime<Utc>,
    /// The user's addresses (lower case): attendee and organizer matching.
    me: Vec<String>,
    /// `@host` part of new UIDs.
    uid_host: String,
}

/// What to write.
#[derive(Debug, Clone, PartialEq)]
enum Plan {
    /// The object as changed.
    Put(String),
    /// The whole object goes.
    Delete,
    /// "This and following": a new object for the rest (created first),
    /// then the old one written back.
    Split { old: String, new: String },
}

fn mail_of(v: &str) -> String {
    let v = v.trim();
    v.get(..7).filter(|p| p.eq_ignore_ascii_case("mailto:")).map_or(v, |_| &v[7..]).trim().to_lowercase()
}

/// An attendee's copy of someone else's meeting.
fn guest_copy(comp: &Component, me: &[String]) -> bool {
    let Some(org) = comp.get("ORGANIZER") else { return false };
    !comp.get_all("ATTENDEE").is_empty() && !me.contains(&mail_of(org.value()))
}

fn occurrence_key_of(cal: &Ical, comp: &Component) -> Option<Dt> {
    cal.dt(comp.get("RECURRENCE-ID")?).map(|p| p.dt)
}

/// Whether a RECURRENCE-ID (or EXDATE) names the occurrence `key`: same
/// instant, or the same day when one of them is a date.
fn names(key: &str, dt: Dt) -> bool {
    if dt.key() == key {
        return true;
    }
    let key_is_date = key.starts_with('D');
    key_is_date != dt.is_date() && key.get(1..9) == Some(&dt.wall().format("%Y%m%d").to_string())
}

/// The occurrence `key` on the clock and in the shape of the series' start.
fn occurrence_dt(key: &str, start: &DtProp) -> Option<Dt> {
    let body = key.get(1..)?;
    match key.as_bytes().first()? {
        b'D' => {
            let d = NaiveDate::parse_from_str(body, "%Y%m%d").ok()?;
            Some(if start.dt.is_date() { Dt::Date(d) } else { start.dt.with_wall(d.and_time(start.dt.wall().time())) })
        }
        b'T' => {
            let t = NaiveDateTime::parse_from_str(body, "%Y%m%dT%H%M%S").ok()?;
            Some(match start.dt {
                Dt::Zoned(_, z) => Dt::Zoned(t.and_utc().with_timezone(&z).naive_local(), z),
                Dt::Date(_) => Dt::Date(t.date()),
                other => other.with_wall(t),
            })
        }
        b'F' => Some(start.dt.with_wall(NaiveDateTime::parse_from_str(body, "%Y%m%dT%H%M%S").ok()?)),
        _ => None,
    }
}

/// An end `shape` for a start `new` lasting what `old_start`..`old_end` lasted
/// (exactly for instants, on the wall clock for floating times and dates).
fn end_after(new: Dt, old_start: Dt, old_end: &DtProp) -> Dt {
    match (new, old_end.dt) {
        (Dt::Utc(_) | Dt::Zoned(..), Dt::Utc(_) | Dt::Zoned(..)) => {
            let at = new.instant() + (old_end.dt.instant() - old_start.instant());
            old_end.dt.at(at.and_utc(), chrono_tz::UTC)
        }
        _ => old_end.dt.with_wall(new.wall() + (old_end.dt.wall() - old_start.wall())),
    }
}

/// Where a component is among the object's components.
fn index_of(cal: &Ical, uid: &str, occurrence: Option<&str>) -> Option<usize> {
    cal.components().position(|c| {
        c.kind() == "VEVENT"
            && c.uid() == Some(uid)
            && match occurrence {
                None => c.get("RECURRENCE-ID").is_none(),
                Some(k) => occurrence_key_of(cal, c).is_some_and(|d| names(k, d)),
            }
    })
}

fn comp_mut(cal: &mut Ical, i: usize) -> &mut Component {
    cal.components_mut().nth(i).expect("component index")
}

/// SEQUENCE raised, DTSTAMP and LAST-MODIFIED now.
fn bump(comp: &mut Component, now: DateTime<Utc>) {
    let seq = comp.value("SEQUENCE").and_then(|s| s.trim().parse::<i64>().ok()).unwrap_or(0);
    comp.set("SEQUENCE", &format!("SEQUENCE:{}", seq + 1));
    touch(comp, now);
}

fn touch(comp: &mut Component, now: DateTime<Utc>) {
    comp.set("DTSTAMP", &format!("DTSTAMP:{}", ie::stamp(now)));
    comp.set("LAST-MODIFIED", &format!("LAST-MODIFIED:{}", ie::stamp(now)));
}

/// A VTIMEZONE for a zone written as `TZID=<tzid>`, if the object has none.
fn ensure_vtimezone(cal: &mut Ical, tzid: &str, zone: Tz, around: NaiveDateTime) {
    if cal.has_vtimezone(tzid) || zone == chrono_tz::UTC {
        return;
    }
    let lines = ie::vtimezone(zone, tzid, around - Duration::days(366), around + Duration::days(5 * 366));
    let eol = cal.eol().to_string();
    cal.add_component(Component::from_lines(&lines, &eol));
}

/// The UNTIL form a rule needs with this start.
fn until_form(start: Dt) -> (TimeForm, Option<String>) {
    match start {
        Dt::Date(_) => (TimeForm::Date, None),
        Dt::Floating(_) => (TimeForm::Floating, None),
        Dt::Utc(_) => (TimeForm::Utc, Some("UTC".into())),
        Dt::Zoned(_, z) => (TimeForm::Utc, Some(z.name().to_string())),
    }
}

/// A rule from the form (date-only UNTIL) fitted to the component's start.
fn fitted_rule(rule: &str, start: Dt) -> String {
    let (form, tz) = until_form(start);
    localize_until(rule, form, tz.as_deref())
}

/// Apply the user's changes to one component (its rule only with
/// `with_rule`). `fresh`: a new object (SEQUENCE stays 0).
fn apply(cal: &mut Ical, i: usize, change: &Change, ctx: &Ctx, with_rule: bool, fresh: bool) {
    let comp = cal.components().nth(i).expect("component index").clone();
    let start = comp.get("DTSTART").and_then(|l| cal.dt(l));
    let end = comp.get("DTEND").and_then(|l| cal.dt(l));
    let mut zone_needed: Option<(String, Tz, NaiveDateTime)> = None;
    let mut new_start = start.as_ref().map(|s| s.dt);
    let mut lines: Vec<(&str, Option<String>)> = Vec::new();
    if let Some(times) = change.times {
        match times {
            Times::Dates(s, e) => {
                lines.push(("DTSTART", Some(DtProp { dt: Dt::Date(s), tzid: None }.line("DTSTART"))));
                lines.push(("DTEND", Some(DtProp { dt: Dt::Date(e), tzid: None }.line("DTEND"))));
                new_start = Some(Dt::Date(s));
            }
            Times::Timed(s, e) => {
                // The event's own clock, or the user's zone for an all-day event made timed.
                let shape = match &start {
                    Some(p) if !p.dt.is_date() => p.clone(),
                    _ => DtProp { dt: Dt::Zoned(NaiveDateTime::default(), ctx.zone), tzid: Some(ctx.zone.name().to_string()) },
                };
                let end_shape = match &end {
                    Some(p) if !p.dt.is_date() => p.clone(),
                    _ => shape.clone(),
                };
                let ns = shape.with(shape.dt.at(s, ctx.zone));
                let ne = end_shape.with(end_shape.dt.at(e, ctx.zone));
                for p in [&ns, &ne] {
                    if let (Some(id), Dt::Zoned(t, z)) = (p.zone_id(), p.dt) {
                        zone_needed = Some((id, z, t));
                    }
                }
                lines.push(("DTSTART", Some(ns.line("DTSTART"))));
                lines.push(("DTEND", Some(ne.line("DTEND"))));
                new_start = Some(ns.dt);
            }
        }
    }
    let text = |name: &str, v: &Option<String>| v.as_ref().map(|v| (name.to_string(), (!v.is_empty()).then(|| format!("{name}:{}", ie::escape_text(v)))));
    let texts: Vec<(String, Option<String>)> =
        [text("SUMMARY", &change.summary), text("DESCRIPTION", &change.description), text("LOCATION", &change.location)].into_iter().flatten().collect();

    let c = comp_mut(cal, i);
    for (name, line) in lines {
        match line {
            Some(l) => c.set(name, &l),
            None => c.remove(name),
        }
    }
    if change.times.is_some() {
        c.remove("DURATION");
    }
    for (name, line) in texts {
        match line {
            Some(l) => c.set(&name, &l),
            None if name == "SUMMARY" => c.set("SUMMARY", "SUMMARY:"),
            None => c.remove(&name),
        }
        if name == "DESCRIPTION" {
            // Outlook's HTML copy of the description would contradict it.
            c.remove("X-ALT-DESC");
        }
    }
    if let Some(u) = &change.url {
        c.set("URL", &format!("URL:{}", u.replace(['\r', '\n'], "")));
    }
    if with_rule && let Some(r) = &change.rule {
        if r.is_empty() {
            for n in ["RRULE", "RDATE", "EXDATE", "EXRULE"] {
                c.remove(n);
            }
        } else if let Some(s) = new_start {
            c.set("RRULE", &format!("RRULE:{}", fitted_rule(r, s)));
        }
    }
    if let Some(list) = &change.attendees {
        let had: Vec<String> = c.get_all("ATTENDEE").iter().map(|l| mail_of(l.value())).collect();
        c.retain("ATTENDEE", |l| list.contains(&mail_of(l.value())) || ctx.me.contains(&mail_of(l.value())));
        for a in list.iter().filter(|a| !had.contains(a)) {
            c.add(&format!("ATTENDEE;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:{a}"));
        }
        if !list.is_empty()
            && c.get("ORGANIZER").is_none()
            && let Some(me) = ctx.me.first()
        {
            c.set("ORGANIZER", &format!("ORGANIZER:mailto:{me}"));
        }
    }
    if let Some(m) = change.reminder
        && !c.has_sub("VALARM")
    {
        c.add_sub(&[
            "BEGIN:VALARM".into(),
            "ACTION:DISPLAY".into(),
            "DESCRIPTION:Reminder".into(),
            format!("TRIGGER:-PT{m}M"),
            "END:VALARM".into(),
        ]);
    }
    if fresh { touch(c, ctx.now) } else { bump(c, ctx.now) }
    if let Some((id, z, t)) = zone_needed {
        ensure_vtimezone(cal, &id, z, t);
    }
}

/// Rewrite the EXDATE (or RDATE) lines of a component: each value through
/// `f` (dropped when it gives `None`), written in the master's shape.
fn rewrite_dates(cal: &mut Ical, i: usize, name: &str, start: &DtProp, f: impl Fn(Dt) -> Option<Dt>) -> Vec<Dt> {
    let comp = cal.components().nth(i).expect("component index").clone();
    let mut kept = Vec::new();
    let mut dropped = Vec::new();
    for line in comp.get_all(name) {
        for v in cal.dts(line) {
            match f(v.dt) {
                Some(d) => kept.push(start.with(d)),
                None => dropped.push(v.dt),
            }
        }
    }
    if comp.get(name).is_none() {
        return dropped;
    }
    let c = comp_mut(cal, i);
    c.remove(name);
    if let Some(line) = DtProp::list_line(name, &kept) {
        c.add(&line);
    }
    dropped
}

/// The series' start, end and rule.
struct Master {
    i: usize,
    comp: Component,
    start: DtProp,
    end: Option<DtProp>,
}

fn master_of(cal: &Ical, uid: &str) -> Option<Master> {
    let i = index_of(cal, uid, None)?;
    let comp = cal.components().nth(i)?.clone();
    let start = cal.dt(comp.get("DTSTART")?)?;
    let end = comp.get("DTEND").and_then(|l| cal.dt(l));
    Some(Master { i, comp, start, end })
}

/// Overrides of `uid` for which `pick` says yes, taken out of the object.
fn take_overrides(cal: &mut Ical, uid: &str, pick: impl Fn(Dt) -> bool) -> Vec<Component> {
    let chosen: Vec<Component> =
        cal.events_of(uid).filter(|c| occurrence_key_of(cal, c).is_some_and(&pick)).cloned().collect();
    cal.retain_components(|c| !chosen.contains(c));
    chosen
}

/// "This occurrence": its override changed, or one made from the master.
fn edit_this(cal: &mut Ical, uid: &str, key: &str, change: &Change, ctx: &Ctx) -> Result<(), EditError> {
    let mut change = change.clone();
    change.rule = None;
    if let Some(i) = index_of(cal, uid, Some(key)) {
        if guest_copy(cal.components().nth(i).expect("component index"), &ctx.me) {
            return Err(EditError::NotOrganizer);
        }
        apply(cal, i, &change, ctx, false, false);
        return Ok(());
    }
    let m = master_of(cal, uid).ok_or(EditError::NotFound)?;
    if guest_copy(&m.comp, &ctx.me) {
        return Err(EditError::NotOrganizer);
    }
    let occ = occurrence_dt(key, &m.start).ok_or(EditError::NotFound)?;
    let mut o = m.comp.clone();
    for n in ["RRULE", "RDATE", "EXDATE", "EXRULE", "RECURRENCE-ID"] {
        o.remove(n);
    }
    o.set("DTSTART", &m.start.with(occ).line("DTSTART"));
    o.set("RECURRENCE-ID", &m.start.with(occ).line("RECURRENCE-ID"));
    if let Some(end) = &m.end {
        o.set("DTEND", &end.with(end_after(occ, m.start.dt, end)).line("DTEND"));
    }
    cal.add_component(o);
    let i = index_of(cal, uid, Some(key)).ok_or(EditError::NotFound)?;
    apply(cal, i, &change, ctx, false, false);
    Ok(())
}

/// End the series before the occurrence `key`: (rule of the rest, EXDATEs
/// and overrides of the rest).
fn trim_before(cal: &mut Ical, uid: &str, key: &str, ctx: &Ctx) -> Result<(String, Vec<Dt>, Vec<Component>), EditError> {
    let m = master_of(cal, uid).ok_or(EditError::NotFound)?;
    let rule = m.comp.value("RRULE").map(|r| r.trim().to_string()).ok_or_else(|| EditError::Invalid("The series has no repeat rule".into()))?;
    let occ = occurrence_dt(key, &m.start).ok_or(EditError::NotFound)?;
    let (form, split_at, count_form) = match m.start.dt {
        Dt::Date(_) => (TimeForm::Date, occ.wall(), TimeForm::Date),
        Dt::Floating(_) => (TimeForm::Floating, occ.wall(), TimeForm::Floating),
        Dt::Utc(_) => (TimeForm::Utc, occ.instant(), TimeForm::Utc),
        Dt::Zoned(..) => (TimeForm::Utc, occ.instant(), TimeForm::Floating),
    };
    let before = if rule_part(&rule, "COUNT").is_some() { count_before(uid, &rule, m.start.dt.wall(), count_form, occ.wall()) } else { 0 };
    let (old_rule, rest_rule) = split_rules(&rule, split_at, form, before);
    let split = occ.instant();
    let moved_ex = rewrite_dates(cal, m.i, "EXDATE", &m.start, |d| (d.instant() < split).then_some(d));
    rewrite_dates(cal, m.i, "RDATE", &m.start, |d| (d.instant() < split).then_some(d));
    let c = comp_mut(cal, m.i);
    c.set("RRULE", &format!("RRULE:{old_rule}"));
    bump(c, ctx.now);
    let moved = take_overrides(cal, uid, |d| d.instant() >= split);
    Ok((rest_rule, moved_ex, moved))
}

/// "This and following": the master ends before the occurrence, a new
/// object (new UID) carries the rest with the changes.
fn edit_following(cal: &mut Ical, uid: &str, key: &str, change: &Change, ctx: &Ctx) -> Result<Ical, EditError> {
    let m = master_of(cal, uid).ok_or(EditError::NotFound)?;
    if guest_copy(&m.comp, &ctx.me) {
        return Err(EditError::NotOrganizer);
    }
    let occ = occurrence_dt(key, &m.start).ok_or(EditError::NotFound)?;
    let (rest_rule, moved_ex, moved) = trim_before(cal, uid, key, ctx)?;

    let mut new = cal.shell();
    for vt in cal.components().filter(|c| c.kind() == "VTIMEZONE") {
        new.add_component(vt.clone());
    }
    let new_uid = format!("{}@{}", uuid::Uuid::new_v4(), ctx.uid_host);
    let mut nm = m.comp.clone();
    for n in ["RECURRENCE-ID", "EXDATE", "RDATE", "EXRULE"] {
        nm.remove(n);
    }
    nm.set("UID", &format!("UID:{new_uid}"));
    nm.set("DTSTART", &m.start.with(occ).line("DTSTART"));
    if let Some(end) = &m.end {
        nm.set("DTEND", &end.with(end_after(occ, m.start.dt, end)).line("DTEND"));
    }
    nm.set("SEQUENCE", "SEQUENCE:0");
    nm.set("CREATED", &format!("CREATED:{}", ie::stamp(ctx.now)));
    // Guests answer the new series afresh.
    for a in nm.get_all("ATTENDEE").into_iter().cloned().collect::<Vec<_>>() {
        if !ctx.me.contains(&mail_of(a.value())) {
            nm.replace_line(&a, &a.with_param("PARTSTAT", "NEEDS-ACTION"));
        }
    }
    let same_times = change.times.is_none() && change.rule.is_none();
    match change.rule.as_deref() {
        Some(_) => {}
        None => nm.set("RRULE", &format!("RRULE:{rest_rule}")),
    }
    if same_times && let Some(line) = DtProp::list_line("EXDATE", &moved_ex.iter().map(|d| m.start.with(*d)).collect::<Vec<_>>()) {
        nm.add(&line);
    }
    new.add_component(nm);
    let i = index_of(&new, &new_uid, None).ok_or(EditError::NotFound)?;
    apply(&mut new, i, change, ctx, true, true);
    if same_times {
        for mut o in moved {
            o.set("UID", &format!("UID:{new_uid}"));
            new.add_component(o);
        }
    }
    Ok(new)
}

/// The whole series: the master changed; a moved occurrence moves the series
/// by as much on the series' wall clock; EXDATEs and overrides follow.
fn edit_all(cal: &mut Ical, uid: &str, key: &str, shown: Times, change: &Change, ctx: &Ctx) -> Result<(), EditError> {
    let m = master_of(cal, uid).ok_or(EditError::NotFound)?;
    if guest_copy(&m.comp, &ctx.me) {
        return Err(EditError::NotOrganizer);
    }
    let mut master_change = change.clone();
    let mut delta = Duration::zero();
    let mut kind_changed = false;
    if let Some(times) = change.times {
        let start = m.start.dt;
        let (new_start, dur): (Dt, Option<Duration>) = match (times, shown) {
            (Times::Dates(s, e), Times::Dates(ss, _)) if start.is_date() => {
                let ns = Dt::Date(start.wall().date() + (s - ss));
                (ns, Some(e - s))
            }
            (Times::Timed(s, e), Times::Timed(ss, _)) if !start.is_date() => {
                let d = start.at(s, ctx.zone).wall() - start.at(ss, ctx.zone).wall();
                (start.with_wall(start.wall() + d), Some(e - s))
            }
            // All day made timed or the reverse: the series' start moves by
            // as many days, at the new time of day.
            (Times::Dates(s, e), Times::Timed(ss, _)) => {
                let days = s - ss.with_timezone(&ctx.zone).date_naive();
                kind_changed = true;
                (Dt::Date(start.wall().date() + days), Some(e - s))
            }
            (Times::Timed(s, e), Times::Dates(ss, _)) => {
                let local = s.with_timezone(&ctx.zone).naive_local();
                let days = local.date() - ss;
                kind_changed = true;
                (Dt::Zoned((start.wall().date() + days).and_time(local.time()), ctx.zone), Some(e - s))
            }
            _ => (start, None),
        };
        if !kind_changed {
            delta = new_start.wall() - start.wall();
        }
        master_change.times = dur.map(|d| match new_start {
            Dt::Date(ds) => Times::Dates(ds, ds + d),
            other => {
                let at = match other {
                    Dt::Floating(t) => ie::instant_in(ctx.zone, t).unwrap_or_else(|| t.and_utc()),
                    o => o.instant().and_utc(),
                };
                Times::Timed(at, at + d)
            }
        });
    }
    let old_values: Vec<(&str, Option<String>)> =
        ["SUMMARY", "DESCRIPTION", "LOCATION", "URL"].iter().map(|n| (*n, m.comp.value(n).map(str::to_string))).collect();

    // The edited occurrence's own changes go into the series.
    let edited = index_of(cal, uid, Some(key));
    if let Some(i) = edited {
        let c = cal.components().nth(i).expect("component index").clone();
        cal.retain_components(|x| *x != c);
    }
    let m = master_of(cal, uid).ok_or(EditError::NotFound)?;
    let rule_changed = change.rule.is_some() || kind_changed;
    if kind_changed && change.rule.is_none()
        && let Some(r) = m.comp.value("RRULE")
        && let Some(until) = rule_part(r, "UNTIL").filter(|u| u.len() >= 8)
    {
        // The end date as a date again, fitted to the new start below.
        master_change.rule = Some(rule_with(r.trim(), &["UNTIL"], &[("UNTIL", until[..8].to_string())]));
    }
    apply(cal, m.i, &master_change, ctx, true, false);

    if rule_changed {
        // Other occurrences: what they were no longer exists.
        take_overrides(cal, uid, |_| true);
        let i = index_of(cal, uid, None).ok_or(EditError::NotFound)?;
        comp_mut(cal, i).remove("EXDATE");
        return Ok(());
    }
    let start = master_of(cal, uid).ok_or(EditError::NotFound)?.start;
    let new_values: Vec<Option<String>> = {
        let mm = master_of(cal, uid).ok_or(EditError::NotFound)?;
        ["SUMMARY", "DESCRIPTION", "LOCATION", "URL"].iter().map(|n| mm.comp.value(n).map(str::to_string)).collect()
    };
    if delta != Duration::zero() {
        let mi = index_of(cal, uid, None).ok_or(EditError::NotFound)?;
        // EXDATEs, on the series' clock, by as much.
        rewrite_dates(cal, mi, "EXDATE", &start, |d| occurrence_dt(&d.key(), &start).map(|o| o.with_wall(o.wall() + delta)));
    }
    let overrides: Vec<Component> = cal.events_of(uid).filter(|c| c.get("RECURRENCE-ID").is_some()).cloned().collect();
    for o in overrides {
        let Some(rid) = occurrence_key_of(cal, &o) else { continue };
        let mut n = o.clone();
        let mut changed = false;
        for ((name, old), new) in old_values.iter().zip(&new_values) {
            if o.value(name).map(str::to_string) == *old && old != new {
                match new {
                    Some(v) => n.set(name, &format!("{name}:{v}")),
                    None => n.remove(name),
                }
                changed = true;
            }
        }
        if delta != Duration::zero()
            && let Some(was) = occurrence_dt(&rid.key(), &start)
        {
            let now_at = was.with_wall(was.wall() + delta);
            let o_start = o.get("DTSTART").and_then(|l| cal.dt(l));
            // Not moved before: moves with the series.
            if let Some(os) = o_start.filter(|s| s.dt.instant() == rid.instant()) {
                n.set("DTSTART", &start.with(now_at).line("DTSTART"));
                if let Some(oe) = o.get("DTEND").and_then(|l| cal.dt(l)) {
                    n.set("DTEND", &oe.with(end_after(now_at, os.dt, &oe)).line("DTEND"));
                }
            }
            n.set("RECURRENCE-ID", &start.with(now_at).line("RECURRENCE-ID"));
            changed = true;
        }
        if changed {
            bump(&mut n, ctx.now);
            cal.retain_components(|x| *x != o);
            cal.add_component(n);
        }
    }
    Ok(())
}

/// What an update writes.
fn plan_update(raw: &str, uid: &str, occurrence: Option<&str>, shown: Times, change: &Change, scope: Scope, ctx: &Ctx) -> Result<Plan, EditError> {
    let mut cal = Ical::parse(raw).ok_or_else(|| EditError::Invalid("The stored event is not iCalendar".into()))?;
    let Some(key) = occurrence else {
        let i = index_of(&cal, uid, None).or_else(|| cal.components().position(|c| c.kind() == "VEVENT" && c.uid() == Some(uid))).ok_or(EditError::NotFound)?;
        if guest_copy(cal.components().nth(i).expect("component index"), &ctx.me) {
            return Err(EditError::NotOrganizer);
        }
        apply(&mut cal, i, change, ctx, true, false);
        return Ok(Plan::Put(cal.text()));
    };
    let master = master_of(&cal, uid);
    let first = master.as_ref().is_some_and(|m| names(key, m.start.dt));
    match (scope, master.is_some()) {
        (Scope::This, _) => {
            edit_this(&mut cal, uid, key, change, ctx)?;
            Ok(Plan::Put(cal.text()))
        }
        (Scope::Following, true) if !first => {
            let new = edit_following(&mut cal, uid, key, change, ctx)?;
            Ok(Plan::Split { old: cal.text(), new: new.text() })
        }
        (_, true) => {
            edit_all(&mut cal, uid, key, shown, change, ctx)?;
            Ok(Plan::Put(cal.text()))
        }
        // Only an occurrence (invited to one): that is all there is.
        (_, false) => {
            edit_this(&mut cal, uid, key, change, ctx)?;
            Ok(Plan::Put(cal.text()))
        }
    }
}

/// What a deletion writes. Deleting one occurrence never deletes the object.
fn plan_delete(raw: &str, uid: &str, occurrence: Option<&str>, scope: Scope, ctx: &Ctx) -> Result<Plan, EditError> {
    let Some(key) = occurrence else { return Ok(Plan::Delete) };
    let mut cal = Ical::parse(raw).ok_or_else(|| EditError::Invalid("The stored event is not iCalendar".into()))?;
    let master = master_of(&cal, uid);
    let first = master.as_ref().is_some_and(|m| names(key, m.start.dt));
    match (scope, master) {
        (Scope::This, master) => {
            take_overrides(&mut cal, uid, |d| names(key, d));
            match master {
                Some(m) => {
                    let occ = occurrence_dt(key, &m.start).ok_or(EditError::NotFound)?;
                    let i = index_of(&cal, uid, None).ok_or(EditError::NotFound)?;
                    let c = comp_mut(&mut cal, i);
                    c.add(&m.start.with(occ).line("EXDATE"));
                    bump(c, ctx.now);
                }
                None if cal.events_of(uid).next().is_none() => return Ok(Plan::Delete),
                None => {}
            }
            Ok(Plan::Put(cal.text()))
        }
        (Scope::Following, Some(_)) if !first => {
            trim_before(&mut cal, uid, key, ctx)?;
            Ok(Plan::Put(cal.text()))
        }
        _ => Ok(Plan::Delete),
    }
}

/// A new event's object.
fn new_object(input: &EventInput, uid: &str, ctx: &Ctx) -> Result<String, EditError> {
    let times = Times::of_form(input).ok_or_else(|| EditError::Invalid("Unreadable time".into()))?;
    let mut cal = Ical::empty();
    let (start, end) = match times {
        Times::Dates(s, e) => (DtProp { dt: Dt::Date(s), tzid: None }, DtProp { dt: Dt::Date(e), tzid: None }),
        Times::Timed(s, e) => {
            let shape = DtProp { dt: Dt::Zoned(NaiveDateTime::default(), input.zone), tzid: Some(input.zone.name().to_string()) };
            let shape = if input.zone == chrono_tz::UTC { DtProp { dt: Dt::Utc(NaiveDateTime::default()), tzid: None } } else { shape };
            (shape.with(shape.dt.at(s, input.zone)), shape.with(shape.dt.at(e, input.zone)))
        }
    };
    let now = ie::stamp(ctx.now);
    let mut lines = vec![
        "BEGIN:VEVENT".to_string(),
        format!("UID:{uid}"),
        format!("DTSTAMP:{now}"),
        format!("CREATED:{now}"),
        format!("LAST-MODIFIED:{now}"),
        "SEQUENCE:0".to_string(),
        start.line("DTSTART"),
        end.line("DTEND"),
        format!("SUMMARY:{}", ie::escape_text(input.title.trim())),
    ];
    if !input.location.trim().is_empty() {
        lines.push(format!("LOCATION:{}", ie::escape_text(input.location.trim())));
    }
    if !input.description.trim().is_empty() {
        lines.push(format!("DESCRIPTION:{}", ie::escape_text(input.description.trim())));
    }
    if let Some(u) = input.meeting_url.as_deref().map(str::trim).filter(|u| !u.is_empty()) {
        lines.push(format!("URL:{}", u.replace(['\r', '\n'], "")));
    }
    if let Some(r) = input.rule.as_deref().filter(|r| !r.is_empty()) {
        lines.push(format!("RRULE:{}", fitted_rule(r, start.dt)));
    }
    let guests = addresses(&input.attendees);
    if !guests.is_empty()
        && let Some(me) = ctx.me.first()
    {
        lines.push(format!("ORGANIZER:mailto:{me}"));
        for g in &guests {
            lines.push(format!("ATTENDEE;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:{g}"));
        }
    }
    if let Some(m) = input.reminder_minutes.filter(|m| (0..=40_320).contains(m)) {
        lines.extend(["BEGIN:VALARM".into(), "ACTION:DISPLAY".into(), "DESCRIPTION:Reminder".into(), format!("TRIGGER:-PT{m}M"), "END:VALARM".into()]);
    }
    lines.push("END:VEVENT".to_string());
    if let (Some(id), Dt::Zoned(t, z)) = (start.zone_id(), start.dt) {
        ensure_vtimezone(&mut cal, &id, z, t);
    }
    let eol = cal.eol().to_string();
    cal.add_component(Component::from_lines(&lines, &eol));
    Ok(cal.text())
}

/// The user's answer in their copy of a meeting: PARTSTAT on their ATTENDEE
/// line in every component of the UID (no SEQUENCE change: an answer is not
/// a change of the meeting). Returns the object and the attendee address.
fn plan_answer(raw: &str, uid: &str, partstat: &str, ctx: &Ctx) -> Result<(String, String), EditError> {
    let mut cal = Ical::parse(raw).ok_or_else(|| EditError::Invalid("The stored event is not iCalendar".into()))?;
    let mut who = None;
    for c in cal.events_of_mut(uid) {
        let mine: Vec<_> = c.get_all("ATTENDEE").into_iter().filter(|l| ctx.me.contains(&mail_of(l.value()))).cloned().collect();
        for l in mine {
            who.get_or_insert_with(|| mail_of(l.value()));
            c.replace_line(&l, &l.with_param("PARTSTAT", partstat));
        }
        touch(c, ctx.now);
    }
    let who = who.ok_or_else(|| EditError::Invalid("None of your addresses is invited".into()))?;
    Ok((cal.text(), who))
}

// ---------------------------------------------------------------------------
// Database
// ---------------------------------------------------------------------------

fn load_shown(conn: &Connection, cal: i64, event: &str) -> Result<Option<(Shown, String, bool)>, String> {
    conn.query_row(
        "SELECT e.object_href, e.recurrence_id, e.ical_uid, e.summary, e.description, e.location, e.start_time, e.end_time, e.all_day,
                e.meeting_url, e.attendees, e.rrule, o.url_path, o.etag, o.raw, c.remote_id, c.writable, c.source_id, s.kind
         FROM cal_events e
         JOIN cal_calendars c ON c.id = e.calendar_id
         JOIN cal_sources s ON s.id = c.source_id
         LEFT JOIN cal_objects o ON o.calendar_id = e.calendar_id AND o.href = e.object_href
         WHERE e.calendar_id = ?1 AND e.event_id = ?2",
        params![cal, event],
        |r| {
            Ok((
                Shown {
                    cal,
                    source: r.get(17)?,
                    collection: r.get(15)?,
                    href: r.get::<_, Option<String>>(0)?.unwrap_or_default(),
                    url_path: r.get::<_, Option<String>>(12)?.unwrap_or_default(),
                    etag: r.get(13)?,
                    raw: r.get::<_, Option<String>>(14)?.unwrap_or_default(),
                    uid: r.get(2)?,
                    occurrence: r.get(1)?,
                    summary: r.get(3)?,
                    description: r.get(4)?,
                    location: r.get(5)?,
                    start: r.get(6)?,
                    end: r.get(7)?,
                    all_day: r.get::<_, i64>(8)? != 0,
                    meeting_url: r.get(9)?,
                    attendees: serde_json::from_str(&r.get::<_, String>(10)?).unwrap_or_default(),
                    rule: r.get(11)?,
                },
                r.get::<_, String>(18)?,
                r.get::<_, i64>(16)? != 0,
            ))
        },
    )
    .optional()
    .map_err(|e| e.to_string())
}

/// How the user stands to a CalDAV event (`cal:<calendar>:<event>`): whether
/// it is a meeting someone else organizes (no editing then), and the user's
/// answer in it (accepted, tentative, declined, needsAction) when they are
/// invited. `None` when the event or its object is not there.
pub fn viewer_state(conn: &Connection, id: &str, me: &[String]) -> Result<Option<(bool, Option<String>)>, String> {
    let Some((cal, event)) = super::super::store::parse_cal_id(id) else { return Ok(None) };
    let Some((shown, kind, _)) = load_shown(conn, cal, event)? else { return Ok(None) };
    if kind != "caldav" {
        return Ok(None);
    }
    let login: String = conn
        .query_row("SELECT COALESCE(login, '') FROM cal_sources WHERE id = ?1", [shown.source], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    let me = my_addresses(me, &login);
    let (Some(cal_obj), Some(uid)) = (Ical::parse(&shown.raw), shown.uid.as_deref()) else { return Ok(None) };
    let comps: Vec<&Component> = cal_obj.events_of(uid).collect();
    // The occurrence's own override when there is one, else the master.
    let comp = shown
        .occurrence
        .as_deref()
        .and_then(|key| comps.iter().find(|c| occurrence_key_of(&cal_obj, c).is_some_and(|dt| names(key, dt))))
        .or_else(|| comps.iter().find(|c| c.get("RECURRENCE-ID").is_none()))
        .or(comps.first());
    let Some(comp) = comp else { return Ok(None) };
    let guest = guest_copy(comp, &me);
    let answer = guest
        .then(|| {
            comp.get_all("ATTENDEE").into_iter().find(|l| me.contains(&mail_of(l.value()))).map(|l| {
                match l.param("PARTSTAT").map(|p| p.to_ascii_uppercase()).as_deref() {
                    Some("ACCEPTED") => "accepted",
                    Some("TENTATIVE") => "tentative",
                    Some("DECLINED") => "declined",
                    _ => "needsAction",
                }
                .to_string()
            })
        })
        .flatten();
    Ok(Some((guest, answer)))
}

/// A CalDAV calendar the user may write to: (source, collection URL).
fn writable_calendar(conn: &Connection, cal: i64) -> Result<Option<(i64, String, bool)>, String> {
    conn.query_row(
        "SELECT c.source_id, c.remote_id, c.writable FROM cal_calendars c JOIN cal_sources s ON s.id = c.source_id
         WHERE c.id = ?1 AND s.kind = 'caldav'",
        [cal],
        |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? != 0)),
    )
    .optional()
    .map_err(|e| e.to_string())
}

/// Store an object as the server has it, with its instances.
fn put_object(conn: &Connection, cal: i64, href: &str, path: &str, etag: Option<&str>, raw: &str, events: &[feed::FeedEvent]) -> Result<(), String> {
    let tx = crate::db::write_tx(conn).map_err(|e| e.to_string())?;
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
    tx.commit().map_err(|e| e.to_string())
}

fn drop_object(conn: &Connection, cal: i64, href: &str) -> Result<(), String> {
    conn.execute("DELETE FROM cal_events WHERE calendar_id = ?1 AND object_href = ?2", params![cal, href]).map_err(|e| e.to_string())?;
    conn.execute("DELETE FROM cal_objects WHERE calendar_id = ?1 AND href = ?2", params![cal, href]).map_err(|e| e.to_string())?;
    Ok(())
}

/// The Rave id of an object's instance after a write: the occurrence `key`
/// when it still exists, else the object's first instance.
fn instance_id(conn: &Connection, cal: i64, href: &str, key: Option<&str>) -> Result<Option<String>, String> {
    let by_key: Option<String> = match key {
        Some(k) => conn
            .query_row("SELECT event_id FROM cal_events WHERE calendar_id = ?1 AND object_href = ?2 AND recurrence_id = ?3", params![cal, href, k], |r| r.get(0))
            .optional()
            .map_err(|e| e.to_string())?,
        None => None,
    };
    let id = match by_key {
        Some(id) => Some(id),
        None => conn
            .query_row("SELECT event_id FROM cal_events WHERE calendar_id = ?1 AND object_href = ?2 ORDER BY start_time LIMIT 1", params![cal, href], |r| r.get(0))
            .optional()
            .map_err(|e| e.to_string())?,
    };
    Ok(id.map(|e: String| format!("cal:{cal}:{e}")))
}

// ---------------------------------------------------------------------------
// Service
// ---------------------------------------------------------------------------

/// Where an object lives.
struct Target {
    cal: i64,
    source: i64,
    /// Compared path ([`dav::path_key`]).
    href: String,
    url: url::Url,
}

/// How answering an invitation went.
#[derive(Debug)]
pub struct Answered {
    /// The server tells the organizer (`calendar-auto-schedule`).
    pub scheduled: bool,
    /// The object after the answer (for a REPLY by mail).
    pub ics: String,
    /// The attendee address that answered.
    pub attendee: String,
}

/// The user's addresses as compared with ORGANIZER and ATTENDEE.
fn my_addresses(me: &[String], login: &str) -> Vec<String> {
    let mut v: Vec<String> = me.iter().map(|a| a.trim().to_lowercase()).filter(|a| a.contains('@')).collect();
    if login.contains('@') {
        v.push(login.trim().to_lowercase());
    }
    let mut seen = HashSet::new();
    v.retain(|a| seen.insert(a.clone()));
    v
}

impl CalDavAccounts {
    /// The account's session (refused while its password is refused).
    pub(crate) async fn edit_session(&self, user: &str, source: i64) -> Result<(Row, String), EditError> {
        let row = db::pool::with_user_db(&self.pool, user, move |c| load(c, source)).await.map_err(internal)?.ok_or(EditError::NotFound)?;
        let status: String = db::pool::with_user_db(&self.pool, user, move |c| {
            c.query_row("SELECT status FROM cal_sources WHERE id = ?1", [source], |r| r.get(0)).map_err(|e| e.to_string())
        })
        .await
        .map_err(internal)?;
        if status == "needs_auth" {
            return Err(EditError::Server(FetchFail::new(codes::AUTH)));
        }
        let password = row
            .secret_enc
            .as_deref()
            .and_then(|s| self.secrets.open(&password_aad(user, source), s))
            .map(|(p, _)| String::from_utf8_lossy(&p).into_owned())
            .ok_or_else(|| EditError::Server(FetchFail::new(codes::AUTH).detail("unreadable")))?;
        Ok((row, password))
    }

    /// A refused password stops the account, as a sync does.
    pub(crate) async fn note_failure(&self, user: &str, source: i64, row: &Row, e: &EditError) {
        if let EditError::Server(f) = e
            && f.code == codes::AUTH
        {
            self.failed(user, source, row, f).await;
        }
    }

    /// Fetch an object and store it (the server's copy after a write or a
    /// conflict). `None`: it is gone (removed here too).
    async fn refetch(&self, user: &str, session: &DavSession<'_>, t: &Target) -> Result<Option<(String, Option<String>)>, EditError> {
        let (cal, href) = (t.cal, t.href.clone());
        match caldav::get(session, &t.url).await? {
            Fetched::Object { etag, data } => {
                self.store_written(user, t, etag.as_deref(), &data).await?;
                Ok(Some((data, etag)))
            }
            Fetched::Gone => {
                db::pool::with_user_db(&self.pool, user, move |c| drop_object(c, cal, &href)).await.map_err(internal)?;
                Ok(None)
            }
            Fetched::Skipped => Err(EditError::Server(FetchFail::new(codes::TOO_LARGE))),
        }
    }

    async fn store_written(&self, user: &str, t: &Target, etag: Option<&str>, raw: &str) -> Result<(), EditError> {
        let (cal, href, path, etag, raw) = (t.cal, t.href.clone(), t.url.path().to_string(), etag.map(str::to_string), raw.to_string());
        db::pool::with_user_db(&self.pool, user, move |c| {
            let prefer = db::calendar::saved_time_zone(c).and_then(|z| z.parse::<Tz>().ok());
            let events = feed::parse_feed(&raw, Utc::now(), prefer).map(|p| p.events).unwrap_or_default();
            put_object(c, cal, &href, &path, etag.as_deref(), &raw, &events)
        })
        .await
        .map_err(internal)
    }

    /// Store what was written: the body sent when the server gave an etag
    /// for it, else the server's copy.
    async fn after_put(&self, user: &str, session: &DavSession<'_>, t: &Target, etag: Option<String>, body: &str) -> Result<(), EditError> {
        match etag {
            Some(e) => self.store_written(user, t, Some(&e), body).await,
            None => self.refetch(user, session, t).await.map(|_| ()),
        }
    }

    /// Create an event in a CalDAV calendar. Returns its Rave id.
    pub async fn create_event(&self, user: &str, calendar: i64, input: &EventInput, me: &[String]) -> Result<Option<String>, EditError> {
        let (source, collection, writable) =
            db::pool::with_user_db(&self.pool, user, move |c| writable_calendar(c, calendar)).await.map_err(internal)?.ok_or(EditError::NotFound)?;
        if !writable {
            return Err(EditError::ReadOnly);
        }
        let (row, password) = self.edit_session(user, source).await?;
        let me = my_addresses(me, &row.login);
        let host = me.first().and_then(|a| a.rsplit_once('@')).map_or_else(|| "rave.invalid".to_string(), |(_, d)| d.to_string());
        let ctx = Ctx { zone: input.zone, now: Utc::now(), me, uid_host: host.clone() };
        let id = uuid::Uuid::new_v4();
        let body = new_object(input, &format!("{id}@{host}"), &ctx)?;
        let cal_url = url::Url::parse(&collection).map_err(|_| EditError::NotFound)?;
        let url = object_url(&cal_url, &format!("{id}.ics"))?;
        let session = DavSession::new(&self.http, &row.login, &password, row.origins.clone(), AuthState::from_stored(row.auth.as_deref()));
        let t = Target { cal: calendar, source, href: dav::path_key(url.path()), url };
        let r = async {
            match caldav::put(&session, &t.url, &body, Precondition::Create).await? {
                Written::Done { etag } => self.after_put(user, &session, &t, etag, &body).await,
                Written::Conflict | Written::Gone => Err(EditError::Conflict),
            }
        }
        .await;
        if let Err(e) = &r {
            self.note_failure(user, source, &row, e).await;
        }
        r?;
        let href = t.href.clone();
        db::pool::with_user_db(&self.pool, user, move |c| instance_id(c, calendar, &href, None)).await.map_err(internal)
    }

    /// Change a CalDAV event; for an occurrence of a series, `scope` says
    /// which. Returns the Rave id of the changed event when it is known.
    pub async fn update_event(&self, user: &str, id: &str, input: &EventInput, scope: Scope, me: &[String]) -> Result<Option<String>, EditError> {
        let (shown, t, row, password) = self.locate(user, id).await?;
        let me = my_addresses(me, &row.login);
        let host = me.first().and_then(|a| a.rsplit_once('@')).map_or_else(|| "rave.invalid".to_string(), |(_, d)| d.to_string());
        let ctx = Ctx { zone: input.zone, now: Utc::now(), me, uid_host: host };
        let change = change_of(input, &shown);
        let uid = shown.uid.clone().ok_or_else(|| EditError::Invalid("The event has no UID".into()))?;
        let shown_times = Times::of_stored(&shown.start, &shown.end, shown.all_day, input.zone).ok_or_else(|| EditError::Invalid("Unreadable time".into()))?;
        if change == Change::default() {
            return Ok(Some(id.to_string()));
        }
        let occurrence = shown.occurrence.clone();
        let session = DavSession::new(&self.http, &row.login, &password, row.origins.clone(), AuthState::from_stored(row.auth.as_deref()));
        let plan = |raw: &str| plan_update(raw, &uid, occurrence.as_deref(), shown_times, &change, scope, &ctx);
        let r = self.write(user, &session, &t, &shown, plan).await;
        if let Err(e) = &r {
            self.note_failure(user, t.source, &row, e).await;
        }
        r?;
        // A series changed as a whole or split: its instances moved.
        if scope != Scope::This && shown.occurrence.is_some() {
            return Ok(None);
        }
        let (cal, href, key) = (t.cal, t.href.clone(), shown.occurrence.clone());
        db::pool::with_user_db(&self.pool, user, move |c| instance_id(c, cal, &href, key.as_deref())).await.map_err(internal)
    }

    /// Delete a CalDAV event; for an occurrence of a series, `scope` says which.
    pub async fn delete_event(&self, user: &str, id: &str, scope: Scope, me: &[String]) -> Result<(), EditError> {
        let (shown, t, row, password) = self.locate(user, id).await?;
        let me = my_addresses(me, &row.login);
        let ctx = Ctx { zone: chrono_tz::UTC, now: Utc::now(), me, uid_host: String::new() };
        let uid = shown.uid.clone().unwrap_or_default();
        let occurrence = shown.occurrence.clone();
        let session = DavSession::new(&self.http, &row.login, &password, row.origins.clone(), AuthState::from_stored(row.auth.as_deref()));
        let plan = |raw: &str| plan_delete(raw, &uid, occurrence.as_deref(), scope, &ctx);
        let r = self.write(user, &session, &t, &shown, plan).await;
        if let Err(e) = &r {
            self.note_failure(user, t.source, &row, e).await;
        }
        r
    }

    /// Whether the server of a writable CalDAV calendar sends invitations
    /// itself (`calendar-auto-schedule`): then guests written into an event
    /// are mailed by the server.
    pub async fn schedules(&self, user: &str, calendar: i64) -> Result<bool, EditError> {
        let (source, collection, writable) =
            db::pool::with_user_db(&self.pool, user, move |c| writable_calendar(c, calendar)).await.map_err(internal)?.ok_or(EditError::NotFound)?;
        if !writable {
            return Err(EditError::ReadOnly);
        }
        let (row, password) = self.edit_session(user, source).await?;
        let cal_url = url::Url::parse(&collection).map_err(|_| EditError::NotFound)?;
        let session = DavSession::new(&self.http, &row.login, &password, row.origins.clone(), AuthState::from_stored(row.auth.as_deref()));
        Ok(caldav::auto_schedule(&session, &cal_url).await?)
    }

    /// Answer an invitation in the user's copy (the event `id`): their
    /// PARTSTAT set and written back. `partstat`: ACCEPTED, TENTATIVE or DECLINED.
    pub async fn respond(&self, user: &str, id: &str, partstat: &str, me: &[String]) -> Result<Answered, EditError> {
        let (shown, t, row, password) = self.locate(user, id).await?;
        let me = my_addresses(me, &row.login);
        let ctx = Ctx { zone: chrono_tz::UTC, now: Utc::now(), me, uid_host: String::new() };
        let uid = shown.uid.clone().ok_or_else(|| EditError::Invalid("The event has no UID".into()))?;
        let session = DavSession::new(&self.http, &row.login, &password, row.origins.clone(), AuthState::from_stored(row.auth.as_deref()));
        let who = std::sync::Mutex::new(String::new());
        let ics = std::sync::Mutex::new(String::new());
        let plan = |raw: &str| {
            let (text, attendee) = plan_answer(raw, &uid, partstat, &ctx)?;
            *who.lock().unwrap() = attendee;
            *ics.lock().unwrap() = text.clone();
            Ok(Plan::Put(text))
        };
        let r = async {
            self.write(user, &session, &t, &shown, plan).await?;
            let cal_url = url::Url::parse(&shown.collection).map_err(|_| EditError::NotFound)?;
            // Not knowing is not scheduling: the reply then goes by mail.
            let scheduled = caldav::auto_schedule(&session, &cal_url).await.unwrap_or(false);
            Ok(scheduled)
        }
        .await;
        if let Err(e) = &r {
            self.note_failure(user, t.source, &row, e).await;
        }
        let scheduled = r?;
        let attendee = who.into_inner().unwrap_or_default();
        Ok(Answered { scheduled, ics: ics.into_inner().unwrap_or_default(), attendee })
    }

    /// The writable CalDAV event an id names, its object and the session's credentials.
    async fn locate(&self, user: &str, id: &str) -> Result<(Shown, Target, Row, String), EditError> {
        let (cal, event) = super::super::store::parse_cal_id(id).ok_or(EditError::NotFound)?;
        let event = event.to_string();
        let (shown, kind, writable) =
            db::pool::with_user_db(&self.pool, user, move |c| load_shown(c, cal, &event)).await.map_err(internal)?.ok_or(EditError::NotFound)?;
        if kind != "caldav" || !writable {
            return Err(EditError::ReadOnly);
        }
        if shown.raw.is_empty() || shown.url_path.is_empty() {
            return Err(EditError::NotFound);
        }
        let cal_url = url::Url::parse(&shown.collection).map_err(|_| EditError::NotFound)?;
        let mut url = cal_url.clone();
        url.set_path(&shown.url_path);
        url.set_query(None);
        let t = Target { cal: shown.cal, source: shown.source, href: shown.href.clone(), url };
        let (row, password) = self.edit_session(user, shown.source).await?;
        Ok((shown, t, row, password))
    }

    /// Write a plan with the object's etag; a 412 fetches the object, plans
    /// again on it and tries once more.
    async fn write(
        &self,
        user: &str,
        session: &DavSession<'_>,
        t: &Target,
        shown: &Shown,
        plan: impl Fn(&str) -> Result<Plan, EditError>,
    ) -> Result<(), EditError> {
        let mut raw = shown.raw.clone();
        let mut etag = shown.etag.clone();
        for attempt in 0..2 {
            if etag.is_none() {
                match self.refetch(user, session, t).await? {
                    Some((r, e)) => {
                        raw = r;
                        etag = e;
                    }
                    None => return Err(EditError::Conflict),
                }
            }
            let Some(current) = etag.clone() else { return Err(EditError::Server(FetchFail::new(codes::BAD_RESPONSE).detail("no etag"))) };
            let plan = plan(&raw)?;
            // The rest of a split series first: nothing is lost if the old
            // one then cannot be written (the new one is taken back).
            let mut created: Option<(Target, Option<String>, String)> = None;
            if let Plan::Split { new, .. } = &plan {
                let cal_url = url::Url::parse(&shown.collection).map_err(|_| EditError::NotFound)?;
                let url = object_url(&cal_url, &format!("{}.ics", uuid::Uuid::new_v4()))?;
                let nt = Target { cal: t.cal, source: t.source, href: dav::path_key(url.path()), url };
                match caldav::put(session, &nt.url, new, Precondition::Create).await? {
                    Written::Done { etag } => created = Some((nt, etag, new.clone())),
                    Written::Conflict | Written::Gone => return Err(EditError::Conflict),
                }
            }
            let result = match &plan {
                Plan::Put(body) | Plan::Split { old: body, .. } => caldav::put(session, &t.url, body, Precondition::Match(&current)).await,
                Plan::Delete => caldav::delete(session, &t.url, &current).await,
            };
            let outcome = match result {
                Ok(w) => w,
                Err(f) => {
                    self.undo(session, created.as_ref()).await;
                    return Err(f.into());
                }
            };
            match outcome {
                Written::Done { etag: new_etag } => {
                    match &plan {
                        Plan::Delete => {
                            let (cal, href) = (t.cal, t.href.clone());
                            db::pool::with_user_db(&self.pool, user, move |c| drop_object(c, cal, &href)).await.map_err(internal)?;
                        }
                        Plan::Put(body) | Plan::Split { old: body, .. } => self.after_put(user, session, t, new_etag, body).await?,
                    }
                    if let Some((nt, e, body)) = created {
                        self.after_put(user, session, &nt, e, &body).await?;
                    }
                    return Ok(());
                }
                Written::Gone => {
                    self.undo(session, created.as_ref()).await;
                    let (cal, href) = (t.cal, t.href.clone());
                    db::pool::with_user_db(&self.pool, user, move |c| drop_object(c, cal, &href)).await.map_err(internal)?;
                    // Deleting what is already gone is done.
                    return if plan == Plan::Delete { Ok(()) } else { Err(EditError::Conflict) };
                }
                Written::Conflict => {
                    self.undo(session, created.as_ref()).await;
                    // Changed elsewhere: the server's copy, then once more.
                    match self.refetch(user, session, t).await? {
                        Some((r, e)) if attempt == 0 => {
                            raw = r;
                            etag = e;
                        }
                        _ => return Err(EditError::Conflict),
                    }
                }
            }
        }
        Err(EditError::Conflict)
    }

    /// Take back the new object of a split whose second half failed.
    async fn undo(&self, session: &DavSession<'_>, created: Option<&(Target, Option<String>, String)>) {
        let Some((nt, etag, _)) = created else { return };
        let r = match etag {
            Some(e) => caldav::delete(session, &nt.url, e).await,
            None => match caldav::get(session, &nt.url).await {
                Ok(Fetched::Object { etag: Some(e), .. }) => caldav::delete(session, &nt.url, &e).await,
                _ => Ok(Written::Gone),
            },
        };
        if let Err(e) = r {
            tracing::warn!(error = %e, "Removing the new CalDAV series after a failed split failed");
        }
    }
}

/// `<calendar>/<name>` (the calendar URL ends in a slash or gets one).
fn object_url(cal: &url::Url, name: &str) -> Result<url::Url, EditError> {
    let mut base = cal.clone();
    if !base.path().ends_with('/') {
        let p = format!("{}/", base.path());
        base.set_path(&p);
    }
    base.join(name).map_err(|_| EditError::Invalid("Bad calendar URL".into()))
}

#[cfg(test)]
#[path = "caldav_edit_tests.rs"]
mod tests;
