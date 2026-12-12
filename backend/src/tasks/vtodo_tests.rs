use super::*;

fn at(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
}

const STOCKHOLM: Tz = chrono_tz::Europe::Stockholm;

/// A task as another client writes it: unknown properties, an alarm, a
/// category, a folded description, a sibling link.
const THEIRS: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Example//Tasks//EN\r\n\
BEGIN:VTODO\r\nUID:todo-1@example.com\r\nDTSTAMP:20270101T080000Z\r\nCREATED:20270101T080000Z\r\nSUMMARY:Buy paint\\, white\r\n\
DESCRIPTION:Two litres for the hall. This line is long enough that it has t\r\n o be folded over two lines\r\n\
DUE;TZID=Europe/Stockholm:20270305T170000\r\nPRIORITY:1\r\nCATEGORIES:Home\r\nX-OTHER-APP-COLOR:#ff0000\r\n\
RELATED-TO;RELTYPE=PARENT:project-9@example.com\r\nRELATED-TO;RELTYPE=SIBLING:other@example.com\r\n\
BEGIN:VALARM\r\nACTION:DISPLAY\r\nDESCRIPTION:Paint\r\nTRIGGER;RELATED=END:-PT30M\r\nEND:VALARM\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";

#[test]
fn reads_what_rave_shows() {
    let t = parse(THEIRS, STOCKHOLM).unwrap();
    assert_eq!(t.uid, "todo-1@example.com");
    assert_eq!(t.title, "Buy paint, white");
    assert_eq!(t.notes, "Two litres for the hall. This line is long enough that it has to be folded over two lines");
    assert_eq!(t.due, Some(Due { value: "2027-03-05T17:00:00".into(), all_day: false, zone: Some("Europe/Stockholm".into()) }));
    assert_eq!(t.priority, 1);
    assert!(!t.completed);
    assert_eq!(t.parent_uid.as_deref(), Some("project-9@example.com"));
    assert_eq!(t.reminder_minutes, Some(30));
    // 17:00 in Stockholm (UTC+1) = 16:00Z, 30 minutes before.
    assert_eq!(t.reminder_at, Some(at("2027-03-05T15:30:00Z").timestamp()));
    assert_eq!(t.created_at.as_deref(), Some("2027-01-01T08:00:00Z"));
}

#[test]
fn a_change_keeps_everything_else_byte_for_byte() {
    let patch = Patch { title: Some("Buy paint".into()), completed: Some(true), ..Patch::default() };
    let out = apply(THEIRS, &patch, at("2027-03-01T10:00:00Z")).unwrap();
    for kept in [
        "X-OTHER-APP-COLOR:#ff0000",
        "CATEGORIES:Home",
        "RELATED-TO;RELTYPE=SIBLING:other@example.com",
        "DESCRIPTION:Two litres for the hall. This line is long enough that it has t\r\n o be folded over two lines",
        "TRIGGER;RELATED=END:-PT30M",
        "PRODID:-//Example//Tasks//EN",
        "DUE;TZID=Europe/Stockholm:20270305T170000",
    ] {
        assert!(out.contains(kept), "{kept} kept in\n{out}");
    }
    assert!(out.contains("SUMMARY:Buy paint\r\n"));
    assert!(out.contains("STATUS:COMPLETED\r\n") && out.contains("COMPLETED:20270301T100000Z") && out.contains("PERCENT-COMPLETE:100"));
    assert!(out.contains("LAST-MODIFIED:20270301T100000Z"));
    let t = parse(&out, STOCKHOLM).unwrap();
    assert!(t.completed);
    assert_eq!(t.completed_at.as_deref(), Some("2027-03-01T10:00:00Z"));
    // Not done again: no COMPLETED left.
    let back = apply(&out, &Patch { completed: Some(false), ..Patch::default() }, at("2027-03-02T10:00:00Z")).unwrap();
    assert!(!back.contains("\r\nCOMPLETED:") && back.contains("STATUS:NEEDS-ACTION") && !back.contains("PERCENT-COMPLETE"));
    assert!(!parse(&back, STOCKHOLM).unwrap().completed);
}

#[test]
fn notes_are_appended_to_what_the_object_holds() {
    let raw = new_object("n-1", &Patch { title: Some("Call".into()), ..Patch::default() }, at("2027-05-01T12:00:00Z")).unwrap();
    let add = |raw: &str, text: &str| apply(raw, &Patch { notes_append: Some(text.into()), ..Patch::default() }, at("2027-05-02T12:00:00Z"));
    let once = add(&raw, "Rang Alice; no answer").unwrap();
    assert_eq!(parse(&once, chrono_tz::UTC).unwrap().notes, "Rang Alice; no answer", "no blank line before the first");
    let twice = add(&once, "\nMailed Bob\n").unwrap();
    assert_eq!(parse(&twice, chrono_tz::UTC).unwrap().notes, "Rang Alice; no answer\n\nMailed Bob");
    // Not with notes, not empty; too long then: refused, nothing cut.
    let both = Patch { notes: Some("x".into()), notes_append: Some("y".into()), ..Patch::default() };
    assert_eq!(both.check(), Err("notes_append"));
    assert_eq!(add(&twice, " \n "), Err(ApplyError::Invalid("notes_append")));
    let full = apply(&raw, &Patch { notes: Some("x".repeat(MAX_NOTES_CHARS - 2)), ..Patch::default() }, at("2027-05-02T12:00:00Z")).unwrap();
    assert_eq!(add(&full, "y"), Err(ApplyError::Invalid(NOTES_TOO_LONG)));
}

#[test]
fn new_tasks_round_trip_every_field() {
    let patch = Patch {
        title: Some("Réserver la salle; vite, svp".into()),
        notes: Some("Line one\nLine two: ÅÄÖ 🎉".into()),
        notes_append: None,
        due: Some(Some(DueInput { value: "2027-06-01T09:30".into(), all_day: false, zone: Some("Europe/Stockholm".into()) })),
        priority: Some(5),
        completed: Some(false),
        parent_uid: Some(Some("parent-1".into())),
        reminder_minutes: Some(Some(15)),
        mail: Some(Some(MailLink { message_id: Some("<abc@example.com>".into()), folder: Some("INBOX/Projects".into()), uid: Some(42) })),
        status: None,
        column: Some(Some("review".into())),
        categories: Some(vec!["Bug, urgent".into(), "Docs".into()]),
        links: Some(vec![("blocked_by".into(), "other-1".into()), ("related".into(), "other-2".into())]),
    };
    let out = new_object("new-1", &patch, at("2027-05-01T12:00:00Z")).unwrap();
    assert!(out.contains("BEGIN:VTIMEZONE") && out.contains("TZID:Europe/Stockholm"), "a zone of its own");
    assert!(out.contains("DUE;TZID=Europe/Stockholm:20270601T093000"));
    assert!(out.contains("TRIGGER;RELATED=END:-PT15M"));
    assert!(out.contains("X-RAVE-MESSAGE;X-RAVE-FOLDER=INBOX/Projects;X-RAVE-UID=42:<abc@example.com>"), "{out}");
    let t = parse(&out, chrono_tz::UTC).unwrap();
    assert_eq!(t.uid, "new-1");
    assert_eq!(t.title, "Réserver la salle; vite, svp");
    assert_eq!(t.notes, "Line one\nLine two: ÅÄÖ 🎉");
    assert_eq!(t.due.as_ref().map(|d| (d.value.as_str(), d.all_day, d.zone.as_deref())), Some(("2027-06-01T09:30:00", false, Some("Europe/Stockholm"))));
    assert_eq!((t.priority, t.parent_uid.as_deref(), t.reminder_minutes), (5, Some("parent-1"), Some(15)));
    assert!(out.contains("CATEGORIES:Bug\\, urgent,Docs"), "{out}");
    assert_eq!(t.categories, ["Bug, urgent", "Docs"], "an escaped comma stays in its category");
    assert_eq!(t.links, [("blocked_by".to_string(), "other-1".to_string()), ("related".to_string(), "other-2".to_string())], "links as RELATED-TO");
    assert!(out.contains("RELATED-TO;RELTYPE=DEPENDS-ON:other-1") && out.contains("RELATED-TO;RELTYPE=X-RAVE-RELATED:other-2"));
    assert_eq!(t.parent_uid.as_deref(), Some("parent-1"), "a link is no parent");
    assert_eq!(t.mail, Some(MailLink { message_id: Some("<abc@example.com>".into()), folder: Some("INBOX/Projects".into()), uid: Some(42) }));
    assert_eq!(t.column.as_deref(), Some("review"));
    // 09:30 Stockholm summer time = 07:30Z; 15 min before.
    assert_eq!(t.reminder_at, Some(at("2027-06-01T07:15:00Z").timestamp()));
    // Folded at 75 octets, never inside a character.
    for line in out.split("\r\n") {
        assert!(line.len() <= 75, "{line:?}");
    }
}

#[test]
fn all_day_dates_and_their_reminders() {
    let p = Patch {
        title: Some("Pay rent".into()),
        due: Some(Some(DueInput { value: "2027-02-01".into(), all_day: true, zone: None })),
        // On the day at 09:00.
        reminder_minutes: Some(Some(-540)),
        ..Patch::default()
    };
    let out = new_object("rent", &p, at("2027-01-01T00:00:00Z")).unwrap();
    assert!(out.contains("DUE;VALUE=DATE:20270201") && out.contains("TRIGGER;RELATED=END:PT540M"), "{out}");
    let t = parse(&out, STOCKHOLM).unwrap();
    assert_eq!(t.due, Some(Due { value: "2027-02-01".into(), all_day: true, zone: None }));
    assert_eq!(t.reminder_minutes, Some(-540));
    assert_eq!(t.reminder_at, Some(at("2027-02-01T08:00:00Z").timestamp()), "09:00 in the user's zone");
    // The due date removed: its relative alarm goes too.
    let out = apply(&out, &Patch { due: Some(None), ..Patch::default() }, at("2027-01-02T00:00:00Z")).unwrap();
    let t = parse(&out, STOCKHOLM).unwrap();
    assert!(t.due.is_none() && t.reminder_at.is_none() && !out.contains("VALARM"));
}

#[test]
fn dtstart_follows_a_due_of_another_kind() {
    let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\nUID:s\r\nDTSTART:20270310T090000Z\r\nDUE:20270311T090000Z\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";
    let p = Patch { due: Some(Some(DueInput { value: "2027-03-05".into(), all_day: true, zone: None })), ..Patch::default() };
    let out = apply(raw, &p, at("2027-03-01T00:00:00Z")).unwrap();
    assert!(out.contains("DTSTART;VALUE=DATE:20270305") && out.contains("DUE;VALUE=DATE:20270305"), "{out}");
    // DTSTART + DURATION in place of DUE is read as the due time.
    let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\nUID:d\r\nDTSTART:20270310T090000Z\r\nDURATION:PT2H\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";
    assert_eq!(parse(raw, STOCKHOLM).unwrap().due.unwrap().value, "2027-03-10T11:00:00Z");
}

#[test]
fn absolute_alarms_and_start_relative_ones() {
    let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\nUID:a\r\nDUE:20270310T120000Z\r\n\
BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER;VALUE=DATE-TIME:20270310T110000Z\r\nEND:VALARM\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";
    let t = parse(raw, STOCKHOLM).unwrap();
    assert_eq!((t.reminder_at, t.reminder_minutes), (Some(at("2027-03-10T11:00:00Z").timestamp()), Some(60)));
    let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\nUID:b\r\nDTSTART:20270309T080000Z\r\nDUE:20270310T120000Z\r\n\
BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT10M\r\nEND:VALARM\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";
    let t = parse(raw, STOCKHOLM).unwrap();
    assert_eq!(t.reminder_at, Some(at("2027-03-09T07:50:00Z").timestamp()), "relative to DTSTART");
    assert_eq!(t.reminder_minutes, None, "not expressible as minutes before the due time");
}

#[test]
fn the_master_of_a_repeating_task_is_read_and_changed() {
    let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\n\
BEGIN:VTODO\r\nUID:r\r\nRECURRENCE-ID:20270308T090000Z\r\nSUMMARY:Override\r\nEND:VTODO\r\n\
BEGIN:VTODO\r\nUID:r\r\nDTSTART:20270301T090000Z\r\nRRULE:FREQ=WEEKLY\r\nSUMMARY:Weekly report\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";
    assert_eq!(parse(raw, STOCKHOLM).unwrap().title, "Weekly report");
    let out = apply(raw, &Patch { title: Some("Weekly summary".into()), ..Patch::default() }, at("2027-03-01T00:00:00Z")).unwrap();
    assert!(out.contains("SUMMARY:Override") && out.contains("SUMMARY:Weekly summary") && out.contains("RRULE:FREQ=WEEKLY"));
}

#[test]
fn hostile_and_huge_input_is_refused_or_cut_without_panics() {
    // Not iCalendar, no VTODO, no UID.
    assert!(parse("<html>login</html>", STOCKHOLM).is_none());
    assert!(parse("BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:e\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n", STOCKHOLM).is_none());
    assert!(parse("BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\nSUMMARY:x\r\nEND:VTODO\r\nEND:VCALENDAR\r\n", STOCKHOLM).is_none());
    // Over the cap: not read, not written.
    let big = format!("BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\nUID:big\r\nDESCRIPTION:{}\r\nEND:VTODO\r\nEND:VCALENDAR\r\n", "x".repeat(MAX_RAW_BYTES));
    assert!(parse(&big, STOCKHOLM).is_none());
    assert_eq!(apply(&big, &Patch { title: Some("t".into()), ..Patch::default() }, Utc::now()), Err(ApplyError::TooLarge));
    // Long texts are cut by characters (multi-byte ones at the edge).
    let long = format!(
        "BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\nUID:long\r\nSUMMARY:{}\r\nDESCRIPTION:{}\r\nEND:VTODO\r\nEND:VCALENDAR\r\n",
        "Ö".repeat(MAX_TITLE_CHARS + 10),
        "é".repeat(MAX_NOTES_CHARS + 10)
    );
    let t = parse(&long, STOCKHOLM).unwrap();
    assert_eq!((t.title.chars().count(), t.notes.chars().count()), (MAX_TITLE_CHARS, MAX_NOTES_CHARS));
    // Odd, non-ASCII values where dates and numbers belong: ignored, no panic.
    let odd = "BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\nUID:ödd\r\nDUE:2027ÅÄÖ\r\nDTSTART;VALUE=DATE:1.Mär90\r\nPRIORITY:högst\r\nCOMPLETED:ännu\r\n\
X-RAVE-MESSAGE;X-RAVE-UID=élva:\r\nBEGIN:VALARM\r\nTRIGGER:-PTÅM\r\nEND:VALARM\r\nBEGIN:VALARM\r\nTRIGGER;VALUE=DATE-TIME:€€€\r\nEND:VALARM\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";
    let t = parse(odd, STOCKHOLM).unwrap();
    assert_eq!((t.uid.as_str(), t.due.is_none(), t.priority, t.reminder_at), ("ödd", true, 0, None));
    assert_eq!(t.mail, Some(MailLink::default()));
    let out = apply(odd, &Patch { title: Some("ok".into()), ..Patch::default() }, Utc::now()).unwrap();
    assert!(out.contains("DUE:2027ÅÄÖ"), "what Rave does not touch stays, even when it cannot read it");
    let out = apply(odd, &Patch { due: Some(Some(DueInput { value: "2027-01-01".into(), all_day: true, zone: None })), ..Patch::default() }, Utc::now()).unwrap();
    assert!(out.contains("DUE;VALUE=DATE:20270101"));
    // Unbalanced components: no panic either way.
    let _ = parse("BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\nUID:x\r\nEND:VCALENDAR\r\n", STOCKHOLM);
    assert!(parse("BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\nUID:x\r\nBEGIN:VALARM\r\n", STOCKHOLM).is_none());
}

#[test]
fn patches_are_checked() {
    let bad = |p: Patch| p.check().unwrap_err();
    assert_eq!(bad(Patch { title: Some("x".repeat(MAX_TITLE_CHARS + 1)), ..Patch::default() }), "title");
    assert_eq!(bad(Patch { priority: Some(10), ..Patch::default() }), "priority");
    assert_eq!(bad(Patch { reminder_minutes: Some(Some(MAX_REMINDER_MINUTES + 1)), ..Patch::default() }), "reminder_minutes");
    assert_eq!(bad(Patch { due: Some(Some(DueInput { value: "tomorrow".into(), all_day: false, zone: None })), ..Patch::default() }), "due");
    assert_eq!(bad(Patch { due: Some(Some(DueInput { value: "2027-01-01T10:00".into(), all_day: false, zone: Some("Mars/Base".into()) })), ..Patch::default() }), "due");
    assert_eq!(bad(Patch { due: Some(Some(DueInput { value: "2027-01-0Ä".into(), all_day: true, zone: None })), ..Patch::default() }), "due");
    assert_eq!(bad(Patch { parent_uid: Some(Some("a\r\nX-EVIL:1".into())), ..Patch::default() }), "parent_id");
    // Text can never add a line.
    let out = new_object("n", &Patch { title: Some("a\r\nX-EVIL:1".into()), ..Patch::default() }, Utc::now()).unwrap();
    assert!(!out.contains("\r\nX-EVIL"), "{out}");
}

#[test]
fn utc_due_times_stay_utc() {
    let p = Patch { due: Some(Some(DueInput { value: "2027-01-01T10:00:00Z".into(), all_day: false, zone: None })), ..Patch::default() };
    let out = new_object("u", &p, Utc::now()).unwrap();
    assert!(out.contains("DUE:20270101T100000Z") && !out.contains("VTIMEZONE"));
    assert_eq!(parse(&out, STOCKHOLM).unwrap().due.unwrap().value, "2027-01-01T10:00:00Z");
}

#[test]
fn board_moves_set_status_and_column_and_keep_the_rest() {
    let now = at("2027-03-01T10:00:00Z");
    let set = |raw: &str, status: Option<&str>, column: Option<Option<&str>>| {
        let p = Patch { status: status.map(str::to_string), column: column.map(|c| c.map(str::to_string)), ..Patch::default() };
        apply(raw, &p, now).unwrap()
    };
    let doing = set(THEIRS, Some("IN-PROCESS"), None);
    let t = parse(&doing, STOCKHOLM).unwrap();
    assert_eq!((t.status.as_deref(), t.completed, t.column.as_deref()), (Some("IN-PROCESS"), false, None));
    for kept in ["CATEGORIES:Home", "X-OTHER-APP-COLOR:#ff0000", "RELATED-TO;RELTYPE=SIBLING:other@example.com", "TRIGGER;RELATED=END:-PT30M"] {
        assert!(doing.contains(kept), "{kept} kept: {doing}");
    }
    // A column without a status of its own: NEEDS-ACTION plus X-RAVE-COLUMN.
    let review = set(&doing, Some("NEEDS-ACTION"), Some(Some("review")));
    let t = parse(&review, STOCKHOLM).unwrap();
    assert_eq!((t.status.as_deref(), t.column.as_deref()), (Some("NEEDS-ACTION"), Some("review")));
    assert_eq!(review.matches("X-RAVE-COLUMN").count(), 1);
    let again = set(&review, None, Some(Some("qa")));
    assert_eq!((again.matches("X-RAVE-COLUMN").count(), parse(&again, STOCKHOLM).unwrap().column.as_deref()), (1, Some("qa")));
    // Done: COMPLETED with its time; back out of done: no COMPLETED left.
    let done = set(&review, Some("COMPLETED"), Some(None));
    let t = parse(&done, STOCKHOLM).unwrap();
    assert!(t.completed && t.completed_at.is_some() && t.column.is_none());
    assert!(done.contains("PERCENT-COMPLETE:100"));
    let cancelled = set(&done, Some("CANCELLED"), None);
    let t = parse(&cancelled, STOCKHOLM).unwrap();
    assert_eq!((t.status.as_deref(), t.completed, t.completed_at.as_deref()), (Some("CANCELLED"), true, None));
    assert!(!cancelled.contains("PERCENT-COMPLETE:100") && !cancelled.contains("\r\nCOMPLETED:"));
    let open = set(&done, Some("NEEDS-ACTION"), None);
    assert!(!parse(&open, STOCKHOLM).unwrap().completed && !open.contains("\r\nCOMPLETED:"));
    // Checked: a known status, not with `completed`; a column id that cannot add a line.
    let bad = |p: Patch| p.check().unwrap_err();
    assert_eq!(bad(Patch { status: Some("DONE".into()), ..Patch::default() }), "status");
    assert_eq!(bad(Patch { status: Some("COMPLETED".into()), completed: Some(true), ..Patch::default() }), "status");
    assert_eq!(bad(Patch { column: Some(Some("a\r\nX-EVIL:1".into())), ..Patch::default() }), "column");
    // An X-RAVE-COLUMN Rave would not write is not read.
    let odd = THEIRS.replace("CATEGORIES:Home\r\n", "X-RAVE-COLUMN:not a column!\r\n");
    assert_eq!(parse(&odd, STOCKHOLM).unwrap().column, None);
}

#[test]
fn categories_are_read_from_every_line_and_replaced_whole() {
    let raw = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\nUID:c-1\r\nSUMMARY:T\r\nCATEGORIES:Work,Home\r\nCATEGORIES:home, Later \r\nX-OTHER:kept\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";
    let t = parse(raw, chrono_tz::UTC).unwrap();
    assert_eq!(t.categories, ["Work", "Home", "home", "Later"]);
    let out = apply(raw, &Patch { categories: Some(vec!["Bug".into()]), ..Patch::default() }, at("2027-05-01T12:00:00Z")).unwrap();
    assert_eq!(parse(&out, chrono_tz::UTC).unwrap().categories, ["Bug"]);
    assert!(out.contains("X-OTHER:kept"));
    let none = apply(&out, &Patch { categories: Some(Vec::new()), ..Patch::default() }, at("2027-05-01T12:00:00Z")).unwrap();
    assert!(!none.contains("CATEGORIES"));
    assert_eq!(Patch { categories: Some(vec!["a\u{7}".into()]), ..Patch::default() }.check(), Err("labels"));
}
