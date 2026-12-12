//! Tasks as iCalendar VTODOs (RFC 5545 3.6.2): read into what Rave shows,
//! written new, and changed line by line ([`ical_edit`]) so whatever other
//! clients wrote (X- properties, categories, alarms of their own, overrides
//! of a repeating task, folding) stays as it was.
//!
//! - **Read** ([`parse`]): the first VTODO without RECURRENCE-ID. SUMMARY,
//!   DESCRIPTION, DUE (else DTSTART + DURATION), PRIORITY, STATUS and
//!   COMPLETED, RELATED-TO (RELTYPE=PARENT, the default; DEPENDS-ON,
//!   X-RAVE-BLOCKS and X-RAVE-RELATED as links, `tasks::links`), the first VALARM's
//!   TRIGGER, and `X-RAVE-MESSAGE` (the mail the task was made from: its
//!   Message-ID as the value, folder and UID as `X-RAVE-FOLDER`/`X-RAVE-UID`
//!   parameters; other clients keep or drop an X- property, never act on it),
//!   and `X-RAVE-COLUMN` (the board column of a task in a column without a
//!   STATUS of its own, `tasks::board`).
//!   Objects over [`MAX_RAW_BYTES`] are not read; texts are cut at
//!   [`MAX_TITLE_CHARS`] / [`MAX_NOTES_CHARS`]; all cutting is by characters.
//! - **Write** ([`apply`]): only the properties in the [`Patch`] are touched;
//!   LAST-MODIFIED and DTSTAMP are set. A due time with a zone is written as
//!   `TZID=<IANA>` with a VTIMEZONE. A changed reminder replaces the task's
//!   VALARMs with one DISPLAY alarm relative to DUE (`RELATED=END`).

use chrono::{DateTime, Duration, NaiveDate, NaiveDateTime, Utc};
use chrono_tz::Tz;

use crate::calendar::ical_edit::{self as ie, Component, Dt, Ical, Line};

/// Largest object read or written.
pub const MAX_RAW_BYTES: usize = 1024 * 1024;
pub const MAX_TITLE_CHARS: usize = 1000;
pub const MAX_NOTES_CHARS: usize = 50_000;
const MAX_UID_BYTES: usize = 1000;
const MAX_LINK_CHARS: usize = 1000;
/// Reminders at most this long before (or after) the due time.
pub const MAX_REMINDER_MINUTES: i64 = 28 * 24 * 60;

/// When a task is due.
#[derive(Debug, Clone, PartialEq)]
pub struct Due {
    /// `YYYY-MM-DD` (all day), `YYYY-MM-DDTHH:MM:SS` (wall time in `zone`, or
    /// floating) or `YYYY-MM-DDTHH:MM:SSZ`.
    pub value: String,
    pub all_day: bool,
    /// IANA zone of a zoned wall time.
    pub zone: Option<String>,
}

/// The mail a task was made from.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MailLink {
    pub message_id: Option<String>,
    pub folder: Option<String>,
    pub uid: Option<u32>,
}

/// A task as Rave reads it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Todo {
    pub uid: String,
    pub title: String,
    pub notes: String,
    pub due: Option<Due>,
    pub priority: i64,
    pub completed: bool,
    /// RFC 3339, UTC.
    pub completed_at: Option<String>,
    pub status: Option<String>,
    pub parent_uid: Option<String>,
    pub mail: Option<MailLink>,
    /// X-RAVE-COLUMN: the board column (an id), when STATUS alone does not say it.
    pub column: Option<String>,
    /// Minutes before DUE of the first alarm, when it is relative to DUE.
    pub reminder_minutes: Option<i64>,
    /// When the first alarm fires (unix seconds).
    pub reminder_at: Option<i64>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    /// CATEGORIES (every line, each value once, as written): on a board the
    /// ones named as its labels are those labels (`tasks::marks`).
    pub categories: Vec<String>,
    /// Links to other tasks of the list (`tasks::links`): RELATED-TO lines
    /// with RELTYPE=DEPENDS-ON (RFC 9253: this task is blocked by that one),
    /// X-RAVE-BLOCKS or X-RAVE-RELATED, as (type, UID).
    pub links: Vec<(String, String)>,
}

/// The RELTYPE a link of `kind` is written with (`tasks::links` types).
pub fn link_reltype(kind: &str) -> Option<&'static str> {
    match kind {
        "blocked_by" => Some("DEPENDS-ON"),
        "blocks" => Some("X-RAVE-BLOCKS"),
        "related" => Some("X-RAVE-RELATED"),
        _ => None,
    }
}

/// A RELATED-TO line's link type, when it is a link Rave reads.
fn link_kind(line: &Line) -> Option<&'static str> {
    let t = line.param("RELTYPE")?;
    ["blocked_by", "blocks", "related"].into_iter().find(|k| link_reltype(k).is_some_and(|r| r.eq_ignore_ascii_case(t.trim())))
}

/// Links a task keeps at most (more are not read).
pub const MAX_LINKS: usize = 100;

fn links_of(c: &Component) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for l in c.get_all("RELATED-TO") {
        let Some(kind) = link_kind(l) else { continue };
        let uid = l.value().trim().to_string();
        if uid.is_empty() || uid.len() > MAX_UID_BYTES || uid.chars().any(char::is_control) || out.len() >= MAX_LINKS {
            continue;
        }
        let item = (kind.to_string(), uid);
        if !out.contains(&item) {
            out.push(item);
        }
    }
    out
}

/// Categories a task keeps at most, and the longest one read.
pub const MAX_CATEGORIES: usize = 100;
const MAX_CATEGORY_CHARS: usize = 200;

/// The values of CATEGORIES lines (comma-separated, escaped commas kept).
fn categories_of(c: &Component) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in c.get_all("CATEGORIES") {
        let raw = line.value();
        let mut part = String::new();
        let mut chars = raw.chars().peekable();
        let mut parts = Vec::new();
        while let Some(ch) = chars.next() {
            match ch {
                '\\' => {
                    if let Some(n) = chars.next() {
                        part.push('\\');
                        part.push(n);
                    }
                }
                ',' => parts.push(std::mem::take(&mut part)),
                other => part.push(other),
            }
        }
        parts.push(part);
        for p in parts {
            let v = crate::calendar::ics::clip_chars(crate::calendar::feed::unescape(&p).trim(), MAX_CATEGORY_CHARS);
            if !v.is_empty() && !v.chars().any(char::is_control) && !out.contains(&v) && out.len() < MAX_CATEGORIES {
                out.push(v);
            }
        }
    }
    out
}

fn text_value(line: &Line, max: usize) -> String {
    let v = crate::calendar::feed::unescape(line.value());
    crate::calendar::ics::clip_chars(v.trim(), max)
}

fn rfc3339(dt: Dt) -> String {
    match dt {
        Dt::Utc(t) => t.and_utc().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        other => other.instant().and_utc().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
    }
}

fn due_of(dt: Dt) -> Due {
    match dt {
        Dt::Date(d) => Due { value: d.format("%Y-%m-%d").to_string(), all_day: true, zone: None },
        Dt::Utc(t) => Due { value: t.format("%Y-%m-%dT%H:%M:%SZ").to_string(), all_day: false, zone: None },
        Dt::Zoned(t, z) => Due { value: t.format("%Y-%m-%dT%H:%M:%S").to_string(), all_day: false, zone: Some(z.name().to_string()) },
        Dt::Floating(t) => Due { value: t.format("%Y-%m-%dT%H:%M:%S").to_string(), all_day: false, zone: None },
    }
}

/// The instant of a date or time (dates and floating times in `zone`).
fn instant_of(dt: Dt, zone: Tz) -> Option<DateTime<Utc>> {
    match dt {
        Dt::Utc(t) => Some(t.and_utc()),
        Dt::Zoned(t, z) => ie::instant_in(z, t),
        Dt::Floating(t) => ie::instant_in(zone, t),
        Dt::Date(d) => ie::instant_in(zone, d.and_hms_opt(0, 0, 0)?),
    }
}

/// The master VTODO of an object (no RECURRENCE-ID), else the first one.
fn master(cal: &Ical) -> Option<&Component> {
    let mut todos = cal.components().filter(|c| c.kind() == "VTODO");
    let first = todos.next()?;
    if first.get("RECURRENCE-ID").is_none() {
        return Some(first);
    }
    cal.components().filter(|c| c.kind() == "VTODO").find(|c| c.get("RECURRENCE-ID").is_none()).or(Some(first))
}

fn master_index(cal: &Ical) -> Option<usize> {
    let todos: Vec<(usize, bool)> =
        cal.components().enumerate().filter(|(_, c)| c.kind() == "VTODO").map(|(i, c)| (i, c.get("RECURRENCE-ID").is_none())).collect();
    todos.iter().find(|(_, m)| *m).or(todos.first()).map(|(i, _)| *i)
}

fn master_mut(cal: &mut Ical, i: usize) -> &mut Component {
    cal.components_mut().nth(i).expect("index from master_index")
}

/// RELATED-TO lines that name a parent (RELTYPE=PARENT is the default).
fn is_parent_link(line: &Line) -> bool {
    line.param("RELTYPE").is_none_or(|t| t.eq_ignore_ascii_case("PARENT"))
}

/// Read a task. `None`: not an iCalendar object with a VTODO (or too large).
/// `zone`: where dates and floating times are (for the reminder's instant).
pub fn parse(raw: &str, zone: Tz) -> Option<Todo> {
    if raw.len() > MAX_RAW_BYTES {
        return None;
    }
    let cal = Ical::parse(raw)?;
    let c = master(&cal)?;
    let uid = c.uid().filter(|u| !u.is_empty() && u.len() <= MAX_UID_BYTES)?.to_string();
    let mut t = Todo { uid, ..Todo::default() };
    t.title = c.get("SUMMARY").map(|l| text_value(l, MAX_TITLE_CHARS)).unwrap_or_default();
    t.notes = c.get("DESCRIPTION").map(|l| text_value(l, MAX_NOTES_CHARS)).unwrap_or_default();
    let start = c.get("DTSTART").and_then(|l| cal.dt(l)).map(|p| p.dt);
    let due_dt = c.get("DUE").and_then(|l| cal.dt(l)).map(|p| p.dt).or_else(|| {
        // DTSTART + DURATION (RFC 5545: instead of DUE).
        let s = start?;
        let secs = crate::calendar::ics::parse_duration_seconds(c.value("DURATION")?)?;
        let t = s.wall().checked_add_signed(Duration::seconds(secs))?;
        Some(if s.is_date() && secs % 86_400 == 0 { Dt::Date(t.date()) } else { s.with_wall(t) })
    });
    t.due = due_dt.map(due_of);
    t.priority = c.value("PRIORITY").and_then(|p| p.trim().parse::<i64>().ok()).filter(|p| (0..=9).contains(p)).unwrap_or(0);
    t.status = c.value("STATUS").map(|s| s.trim().to_ascii_uppercase()).filter(|s| !s.is_empty() && s.len() <= 32);
    let completed_line = c.get("COMPLETED").and_then(|l| cal.dt(l)).map(|p| p.dt);
    t.completed = matches!(t.status.as_deref(), Some("COMPLETED" | "CANCELLED")) || (completed_line.is_some() && t.status.is_none());
    t.completed_at = completed_line.map(rfc3339).filter(|_| t.completed);
    t.parent_uid = c
        .get_all("RELATED-TO")
        .into_iter()
        .find(|l| is_parent_link(l))
        .map(|l| l.value().trim().to_string())
        .filter(|u| !u.is_empty() && u.len() <= MAX_UID_BYTES);
    t.mail = c.get("X-RAVE-MESSAGE").map(|l| MailLink {
        message_id: Some(text_value(l, MAX_LINK_CHARS)).filter(|m| !m.is_empty()),
        folder: l.param("X-RAVE-FOLDER").map(|f| crate::calendar::ics::clip_chars(&f, MAX_LINK_CHARS)).filter(|f| !f.is_empty()),
        uid: l.param("X-RAVE-UID").and_then(|u| u.trim().parse::<u32>().ok()).filter(|u| *u > 0),
    });
    t.column = c.value("X-RAVE-COLUMN").map(str::trim).filter(|v| is_column_id(v)).map(str::to_string);
    t.created_at = c.get("CREATED").and_then(|l| cal.dt(l)).map(|p| rfc3339(p.dt));
    t.updated_at = c.get("LAST-MODIFIED").and_then(|l| cal.dt(l)).map(|p| rfc3339(p.dt));
    t.categories = categories_of(c);
    t.links = links_of(c);
    if let Some(alarm) = c.subs("VALARM").first() {
        read_alarm(&cal, alarm, start, due_dt, zone, &mut t);
    }
    Some(t)
}

/// The first alarm: how long before DUE, and when it fires.
fn read_alarm(cal: &Ical, alarm: &[String], start: Option<Dt>, due: Option<Dt>, zone: Tz, t: &mut Todo) {
    let Some(trigger) = alarm.iter().map(|l| Line::new(l, "\r\n")).find(|l| l.name() == "TRIGGER") else { return };
    if trigger.param("VALUE").is_some_and(|v| v.eq_ignore_ascii_case("DATE-TIME")) {
        t.reminder_at = cal.dt(&trigger).and_then(|p| instant_of(p.dt, zone)).map(|d| d.timestamp());
        // An absolute alarm on a task with a due time: as minutes before it.
        if let (Some(at), Some(d)) = (t.reminder_at, due.and_then(|d| instant_of(d, zone))) {
            let m = (d.timestamp() - at) / 60;
            t.reminder_minutes = Some(m).filter(|m| m.abs() <= MAX_REMINDER_MINUTES && (d.timestamp() - at) % 60 == 0);
        }
        return;
    }
    let Some(secs) = crate::calendar::ics::parse_duration_seconds(trigger.value()) else { return };
    let to_end = trigger.param("RELATED").is_some_and(|r| r.eq_ignore_ascii_case("END"));
    // For a task RELATED=END is DUE; START is DTSTART (DUE when there is none,
    // as most clients read it).
    let (anchor, of_due) = if to_end || start.is_none() { (due, true) } else { (start, false) };
    let Some(anchor) = anchor.and_then(|a| instant_of(a, zone)) else { return };
    t.reminder_at = anchor.checked_add_signed(Duration::seconds(secs)).map(|d| d.timestamp());
    if of_due && secs % 60 == 0 && (secs / 60).abs() <= MAX_REMINDER_MINUTES {
        t.reminder_minutes = Some(-secs / 60);
    }
}

/// A due date or time as the API gives it.
#[derive(Debug, Clone, PartialEq)]
pub struct DueInput {
    /// `YYYY-MM-DD`, or `YYYY-MM-DDTHH:MM[:SS]` (with a trailing `Z`: UTC).
    pub value: String,
    pub all_day: bool,
    /// IANA zone of a wall time; none: floating.
    pub zone: Option<String>,
}

impl DueInput {
    /// The date or time it names, checked.
    pub fn dt(&self) -> Option<(Dt, Option<Tz>)> {
        let v = self.value.trim();
        if self.all_day {
            return Some((Dt::Date(NaiveDate::parse_from_str(v.get(..10)?, "%Y-%m-%d").ok()?), None));
        }
        let (body, utc) = match v.strip_suffix(['Z', 'z']) {
            Some(b) => (b, true),
            None => (v, false),
        };
        let t = NaiveDateTime::parse_from_str(body, "%Y-%m-%dT%H:%M:%S").or_else(|_| NaiveDateTime::parse_from_str(body, "%Y-%m-%dT%H:%M")).ok()?;
        if utc {
            return Some((Dt::Utc(t), None));
        }
        match self.zone.as_deref().map(str::trim).filter(|z| !z.is_empty()) {
            Some(z) => {
                let tz: Tz = z.parse().ok()?;
                if tz == chrono_tz::UTC {
                    return Some((Dt::Utc(t), None));
                }
                Some((Dt::Zoned(t, tz), Some(tz)))
            }
            None => Some((Dt::Floating(t), None)),
        }
    }
}

/// The VTODO STATUS values a change can set (RFC 5545 3.8.1.11).
pub const STATUSES: [&str; 4] = ["NEEDS-ACTION", "IN-PROCESS", "COMPLETED", "CANCELLED"];

/// A board column id: 1 to 64 ASCII letters, digits, `-` or `_` (it is
/// written into VTODOs and, later, into Matrix state keys).
pub fn is_column_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// What a change sets (`None`: left as it is).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Patch {
    pub title: Option<String>,
    pub notes: Option<String>,
    /// Text added to the notes as they are when the change is written (on a
    /// line of its own, a blank line after notes already there; see
    /// [`append_notes`]). Not together with `notes`.
    pub notes_append: Option<String>,
    /// `Some(None)` removes the due date.
    pub due: Option<Option<DueInput>>,
    pub priority: Option<i64>,
    pub completed: Option<bool>,
    /// One of [`STATUSES`]; COMPLETED and NEEDS-ACTION do what `completed`
    /// does. Not together with `completed`.
    pub status: Option<String>,
    /// X-RAVE-COLUMN; `Some(None)` removes it.
    pub column: Option<Option<String>>,
    pub parent_uid: Option<Option<String>>,
    pub reminder_minutes: Option<Option<i64>>,
    pub mail: Option<Option<MailLink>>,
    /// CATEGORIES, all of them (replaces every CATEGORIES line; empty
    /// removes them).
    pub categories: Option<Vec<String>>,
    /// Links to other tasks (type, UID), all of them: replaces the
    /// RELATED-TO lines of the link types, other RELATED-TO lines stay.
    pub links: Option<Vec<(String, String)>>,
}

impl Patch {
    pub fn is_empty(&self) -> bool {
        *self == Patch::default()
    }

    /// The fields checked: lengths, values. Returns the field that is wrong.
    pub fn check(&self) -> Result<(), &'static str> {
        if self.title.as_ref().is_some_and(|t| t.chars().count() > MAX_TITLE_CHARS) {
            return Err("title");
        }
        if self.notes.as_ref().is_some_and(|t| t.chars().count() > MAX_NOTES_CHARS) {
            return Err("notes");
        }
        if let Some(add) = &self.notes_append
            && (self.notes.is_some() || add.trim().is_empty() || add.chars().count() > MAX_NOTES_CHARS)
        {
            return Err("notes_append");
        }
        if let Some(Some(d)) = &self.due
            && d.dt().is_none()
        {
            return Err("due");
        }
        if self.priority.is_some_and(|p| !(0..=9).contains(&p)) {
            return Err("priority");
        }
        if let Some(st) = &self.status
            && (self.completed.is_some() || !STATUSES.contains(&st.as_str()))
        {
            return Err("status");
        }
        if let Some(Some(c)) = &self.column
            && !is_column_id(c)
        {
            return Err("column");
        }
        if let Some(Some(m)) = self.reminder_minutes
            && m.abs() > MAX_REMINDER_MINUTES
        {
            return Err("reminder_minutes");
        }
        if let Some(Some(p)) = &self.parent_uid
            && (p.is_empty() || p.len() > MAX_UID_BYTES || p.chars().any(char::is_control))
        {
            return Err("parent_id");
        }
        if let Some(cats) = &self.categories
            && (cats.len() > MAX_CATEGORIES || cats.iter().any(|c| c.trim().is_empty() || c.chars().count() > MAX_CATEGORY_CHARS || c.chars().any(char::is_control)))
        {
            return Err("labels");
        }
        if let Some(links) = &self.links
            && (links.len() > MAX_LINKS
                || links.iter().any(|(k, u)| link_reltype(k).is_none() || u.trim().is_empty() || u.len() > MAX_UID_BYTES || u.chars().any(char::is_control)))
        {
            return Err("links");
        }
        Ok(())
    }
}

/// The notes with `add` appended: on a line of its own, a blank line
/// between it and notes already there.
pub fn append_notes(current: &str, add: &str) -> String {
    let (current, add) = (current.trim_end(), add.trim_matches(['\r', '\n']).trim_end());
    if current.trim().is_empty() { add.to_string() } else { format!("{current}\n\n{add}") }
}

/// The notes a change appends to are over the limit (the field the error names).
pub const NOTES_TOO_LONG: &str = "notes_append (the notes would be too long)";

fn vtimezone_for(cal: &mut Ical, zone: Tz, around: NaiveDateTime) {
    let tzid = zone.name();
    if cal.has_vtimezone(tzid) || zone == chrono_tz::UTC {
        return;
    }
    let lines = ie::vtimezone(zone, tzid, around - Duration::days(366), around + Duration::days(5 * 366));
    let eol = cal.eol().to_string();
    cal.add_component(Component::from_lines(&lines, &eol));
}

fn dt_line(name: &str, dt: Dt) -> String {
    match dt {
        Dt::Date(d) => format!("{name};VALUE=DATE:{}", d.format("%Y%m%d")),
        Dt::Utc(t) => format!("{name}:{}", t.format("%Y%m%dT%H%M%SZ")),
        Dt::Zoned(t, z) => format!("{name};TZID={}:{}", ie::param_value(z.name()), t.format("%Y%m%dT%H%M%S")),
        Dt::Floating(t) => format!("{name}:{}", t.format("%Y%m%dT%H%M%S")),
    }
}

fn alarm_lines(minutes: i64, title: &str) -> Vec<String> {
    let trigger = if minutes >= 0 { format!("-PT{minutes}M") } else { format!("PT{}M", -minutes) };
    let what = if title.trim().is_empty() { "Reminder".to_string() } else { ie::escape_text(&crate::calendar::ics::clip_chars(title, 200)) };
    vec![
        "BEGIN:VALARM".to_string(),
        "ACTION:DISPLAY".to_string(),
        format!("DESCRIPTION:{what}"),
        format!("TRIGGER;RELATED=END:{trigger}"),
        "END:VALARM".to_string(),
    ]
}

/// Why a change could not be written.
#[derive(Debug, Clone, PartialEq)]
pub enum ApplyError {
    /// Not an iCalendar object with a VTODO.
    Unreadable,
    /// A field's value (its name).
    Invalid(&'static str),
    /// The result would be over [`MAX_RAW_BYTES`].
    TooLarge,
}

/// The object with the patch applied (only what it names).
pub fn apply(raw: &str, patch: &Patch, now: DateTime<Utc>) -> Result<String, ApplyError> {
    patch.check().map_err(ApplyError::Invalid)?;
    if raw.len() > MAX_RAW_BYTES {
        return Err(ApplyError::TooLarge);
    }
    let mut cal = Ical::parse(raw).ok_or(ApplyError::Unreadable)?;
    let i = master_index(&cal).ok_or(ApplyError::Unreadable)?;
    let mut zone_needed: Option<(Tz, NaiveDateTime)> = None;
    let start_dt = master(&cal).and_then(|c| c.get("DTSTART")).and_then(|l| cal.dt(l)).map(|p| p.dt);
    {
        let c = master_mut(&mut cal, i);
        if let Some(title) = &patch.title {
            c.set("SUMMARY", &format!("SUMMARY:{}", ie::escape_text(title.trim())));
        }
        let appended = patch.notes_append.as_ref().map(|add| append_notes(&c.get("DESCRIPTION").map(|l| text_value(l, usize::MAX)).unwrap_or_default(), add));
        if appended.as_ref().is_some_and(|n| n.chars().count() > MAX_NOTES_CHARS) {
            return Err(ApplyError::Invalid(NOTES_TOO_LONG));
        }
        if let Some(notes) = patch.notes.as_ref().or(appended.as_ref()) {
            if notes.trim().is_empty() {
                c.remove("DESCRIPTION");
            } else {
                c.set("DESCRIPTION", &format!("DESCRIPTION:{}", ie::escape_text(notes)));
            }
        }
        if let Some(p) = patch.priority {
            if p == 0 {
                c.remove("PRIORITY");
            } else {
                c.set("PRIORITY", &format!("PRIORITY:{p}"));
            }
        }
        let status = patch.status.as_deref().or(match patch.completed {
            Some(true) => Some("COMPLETED"),
            Some(false) => Some("NEEDS-ACTION"),
            None => None,
        });
        match status {
            Some("COMPLETED") => {
                c.set("STATUS", "STATUS:COMPLETED");
                c.set("COMPLETED", &format!("COMPLETED:{}", ie::stamp(now)));
                c.set("PERCENT-COMPLETE", "PERCENT-COMPLETE:100");
            }
            Some("NEEDS-ACTION") => {
                c.set("STATUS", "STATUS:NEEDS-ACTION");
                c.remove("COMPLETED");
                c.remove("PERCENT-COMPLETE");
            }
            Some(other) => {
                // IN-PROCESS or CANCELLED: not completed; a progress of
                // 100 % would say it is.
                c.set("STATUS", &format!("STATUS:{other}"));
                c.remove("COMPLETED");
                if c.value("PERCENT-COMPLETE").is_some_and(|v| v.trim() == "100") {
                    c.remove("PERCENT-COMPLETE");
                }
            }
            None => {}
        }
        if let Some(column) = &patch.column {
            c.remove("X-RAVE-COLUMN");
            if let Some(id) = column {
                c.add(&format!("X-RAVE-COLUMN:{id}"));
            }
        }
        if let Some(cats) = &patch.categories {
            c.remove("CATEGORIES");
            if !cats.is_empty() {
                let v: Vec<String> = cats.iter().map(|x| ie::escape_text(x.trim())).collect();
                c.add(&format!("CATEGORIES:{}", v.join(",")));
            }
        }
        if let Some(links) = &patch.links {
            c.retain("RELATED-TO", |l| link_kind(l).is_none());
            for (kind, uid) in links {
                if let Some(t) = link_reltype(kind) {
                    c.add(&format!("RELATED-TO;RELTYPE={t}:{}", uid.trim()));
                }
            }
        }
        if let Some(parent) = &patch.parent_uid {
            c.retain("RELATED-TO", |l| !is_parent_link(l));
            if let Some(p) = parent {
                c.add(&format!("RELATED-TO;RELTYPE=PARENT:{p}"));
            }
        }
        if let Some(mail) = &patch.mail {
            c.remove("X-RAVE-MESSAGE");
            if let Some(m) = mail {
                let mut line = String::from("X-RAVE-MESSAGE");
                if let Some(f) = &m.folder {
                    line.push_str(&format!(";X-RAVE-FOLDER={}", ie::param_value(f)));
                }
                if let Some(u) = m.uid {
                    line.push_str(&format!(";X-RAVE-UID={u}"));
                }
                line.push(':');
                line.push_str(&ie::escape_text(m.message_id.as_deref().unwrap_or("")));
                c.add(&line);
            }
        }
        if let Some(due) = &patch.due {
            c.remove("DURATION");
            match due {
                None => c.remove("DUE"),
                Some(d) => {
                    let (dt, zone) = d.dt().ok_or(ApplyError::Invalid("due"))?;
                    c.set("DUE", &dt_line("DUE", dt));
                    if let Some(z) = zone {
                        zone_needed = Some((z, dt.wall()));
                    }
                    // DTSTART must be of DUE's kind and not after it.
                    if c.get("DTSTART").is_some() {
                        let clash = match start_dt {
                            Some(sd) => sd.is_date() != dt.is_date() || sd.instant() > dt.instant(),
                            None => true,
                        };
                        if clash {
                            c.set("DTSTART", &dt_line("DTSTART", dt));
                        }
                    }
                }
            }
        }
        let reminder_changed = patch.reminder_minutes.is_some();
        let has_due = c.get("DUE").is_some();
        if let Some(rem) = patch.reminder_minutes {
            c.remove_subs("VALARM");
            if let (Some(m), true) = (rem, has_due) {
                let title = c.get("SUMMARY").map(|l| crate::calendar::feed::unescape(l.value())).unwrap_or_default();
                c.add_sub(&alarm_lines(m, &title));
            }
        }
        if patch.due == Some(None) && !reminder_changed {
            // No due date: alarms relative to it have nothing to go by.
            let alarms = c.subs("VALARM");
            if alarms.iter().any(|a| a.iter().any(|l| l.to_ascii_uppercase().starts_with("TRIGGER;RELATED=END"))) {
                c.remove_subs("VALARM");
            }
        }
        c.set("LAST-MODIFIED", &format!("LAST-MODIFIED:{}", ie::stamp(now)));
        c.set("DTSTAMP", &format!("DTSTAMP:{}", ie::stamp(now)));
    }
    if let Some((z, around)) = zone_needed {
        vtimezone_for(&mut cal, z, around);
    }
    let out = cal.text();
    if out.len() > MAX_RAW_BYTES {
        return Err(ApplyError::TooLarge);
    }
    Ok(out)
}

/// A new task object: UID, CREATED, DTSTAMP, then the patch.
pub fn new_object(uid: &str, patch: &Patch, now: DateTime<Utc>) -> Result<String, ApplyError> {
    if uid.is_empty() || uid.len() > MAX_UID_BYTES || uid.chars().any(char::is_control) {
        return Err(ApplyError::Invalid("uid"));
    }
    let mut cal = Ical::empty();
    let stamp = ie::stamp(now);
    let lines = vec![
        "BEGIN:VTODO".to_string(),
        format!("UID:{uid}"),
        format!("DTSTAMP:{stamp}"),
        format!("CREATED:{stamp}"),
        "SUMMARY:".to_string(),
        "STATUS:NEEDS-ACTION".to_string(),
        "END:VTODO".to_string(),
    ];
    let eol = cal.eol().to_string();
    cal.add_component(Component::from_lines(&lines, &eol));
    apply(&cal.text(), patch, now)
}

/// Whether a task repeats: a repeat rule or dates on its master, or
/// overrides of its occurrences.
pub fn repeats(raw: &str) -> bool {
    let Some(cal) = Ical::parse(raw) else { return false };
    let todos: Vec<&Component> = cal.components().filter(|c| c.kind() == "VTODO").collect();
    todos.iter().any(|c| c.get("RECURRENCE-ID").is_some() || c.get("RRULE").is_some() || c.get("RDATE").is_some())
}

/// A task's object as a card on a shared board keeps it: everything but
/// what a card cannot carry, the repeat rule (and the overrides of its
/// occurrences) and the link to a parent task. `None`: not readable.
pub fn as_card(raw: &str) -> Option<String> {
    if raw.len() > MAX_RAW_BYTES {
        return None;
    }
    let mut cal = Ical::parse(raw)?;
    let i = master_index(&cal)?;
    let uid = master(&cal)?.uid()?.to_string();
    {
        let c = master_mut(&mut cal, i);
        for name in ["RRULE", "RDATE", "EXDATE", "EXRULE"] {
            c.remove(name);
        }
        // Links name tasks by UID: the card carries them by number.
        c.retain("RELATED-TO", |l| !is_parent_link(l) && link_kind(l).is_none());
    }
    cal.retain_components(|c| !(c.kind() == "VTODO" && c.get("RECURRENCE-ID").is_some() && c.uid() == Some(uid.as_str())));
    // Only overrides, no master: nothing to keep.
    cal.components().any(|c| c.kind() == "VTODO").then(|| cal.text())
}

/// A user's zone, or UTC.
pub fn zone_or_utc(z: Option<&str>) -> Tz {
    z.and_then(|z| z.parse().ok()).unwrap_or(chrono_tz::UTC)
}

/// The instant a stored due value names (dates at 00:00, floating in `zone`).
pub fn due_instant(due: &Due, zone: Tz) -> Option<DateTime<Utc>> {
    let input = DueInput { value: due.value.clone(), all_day: due.all_day, zone: due.zone.clone() };
    let (dt, _) = input.dt()?;
    instant_of(dt, zone)
}

#[cfg(test)]
#[path = "vtodo_tests.rs"]
mod tests;
