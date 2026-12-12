use super::*;
use crate::calendar::reminders::due_local_reminders;
use crate::db::calendar::{create_event, list_events};
use crate::db::pool::open_test_db;

const TZ: &str = "Europe/Stockholm";

fn at(s: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(s).unwrap().timestamp()
}

/// A series from the form: floating times in Stockholm, a 10-minute reminder.
fn series(conn: &Connection, title: &str, start: &str, end: &str, rule: &str) -> CalendarEvent {
    let mut data = CreateEvent {
        title: title.into(),
        description: String::new(),
        location: "Room 1".into(),
        start_time: start.into(),
        end_time: end.into(),
        all_day: false,
        recurrence_rule: Some(rule.into()),
        attendees: "[]".into(),
        organizer: String::new(),
        status: "confirmed".into(),
        source: "manual".into(),
        source_uid: None,
        source_message_uid: None,
        source_message_folder: None,
        meeting_url: None,
        color: Some("blue".into()),
        reminder_minutes: Some(10),
        time_zone: Some(TZ.into()),
    };
    prepare_new_rule(&mut data).unwrap();
    create_event(conn, &data).unwrap()
}

fn list(conn: &Connection, from: &str, to: &str) -> Vec<(String, String, String)> {
    list_events(conn, from, to).unwrap().into_iter().map(|e| (e.start_time, e.title, e.id)).collect()
}

fn starts(conn: &Connection, from: &str, to: &str) -> Vec<String> {
    list(conn, from, to).into_iter().map(|(s, _, _)| s).collect()
}

fn titled(title: &str) -> UpdateEvent {
    UpdateEvent { title: Some(title.into()), time_zone: Some(TZ.into()), ..Default::default() }
}

fn moved(start: &str, end: &str) -> UpdateEvent {
    UpdateEvent { start_time: Some(start.into()), end_time: Some(end.into()), time_zone: Some(TZ.into()), ..Default::default() }
}

#[test]
fn rules_from_the_form_are_checked_and_normalised() {
    assert_eq!(validate_rule("rrule:freq=weekly;interval=2;byday=mo,we").unwrap(), "FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,WE");
    assert_eq!(validate_rule("BYDAY=MO,TU,WE,TH,FR;FREQ=WEEKLY").unwrap(), "FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR");
    for ok in [
        "FREQ=DAILY",
        "FREQ=MONTHLY;BYMONTHDAY=15",
        "FREQ=MONTHLY;BYDAY=3TU",
        "FREQ=MONTHLY;BYDAY=-1FR",
        "FREQ=YEARLY;BYMONTH=6;BYMONTHDAY=1",
        "FREQ=WEEKLY;COUNT=1000",
        "FREQ=WEEKLY;UNTIL=20270331",
        "FREQ=WEEKLY;UNTIL=20270331T225959Z",
    ] {
        assert!(validate_rule(ok).is_ok(), "{ok}: {:?}", validate_rule(ok));
    }
    for bad in [
        "",
        "FREQ=HOURLY",
        "FREQ=MINUTELY",
        "FREQ=SECONDLY",
        "INTERVAL=2",
        "FREQ=DAILY;COUNT=1001",
        "FREQ=DAILY;COUNT=0",
        "FREQ=DAILY;INTERVAL=0",
        "FREQ=DAILY;BYHOUR=1,2,3",
        "FREQ=DAILY;BYMINUTE=5",
        "FREQ=DAILY;COUNT=3;UNTIL=20270101",
        "FREQ=WEEKLY;BYDAY=XX",
        "FREQ=WEEKLY;BYDAY=9MO",
        "FREQ=DAILY;UNTIL=tomorrow",
        "FREQ=DAILY\nRRULE:FREQ=DAILY",
        "FREQ=DAILY;FREQ=WEEKLY",
    ] {
        assert!(validate_rule(bad).is_err(), "{bad} should be refused");
    }
    assert!(validate_rule(&format!("FREQ=WEEKLY;BYDAY={}", vec!["MO"; 200].join(","))).is_err(), "too long");
}

#[test]
fn a_date_only_until_fits_the_series_start() {
    let r = "FREQ=WEEKLY;UNTIL=20270331";
    assert_eq!(localize_until(r, TimeForm::Floating, None), "FREQ=WEEKLY;UNTIL=20270331T235959");
    assert_eq!(localize_until(r, TimeForm::Date, None), r);
    // The end of 31 March in Stockholm (summer time) is 21:59:59Z.
    assert_eq!(localize_until(r, TimeForm::Utc, Some(TZ)), "FREQ=WEEKLY;UNTIL=20270331T215959Z");
    assert_eq!(localize_until("FREQ=DAILY", TimeForm::Utc, Some(TZ)), "FREQ=DAILY");
    assert!(same_rule("FREQ=WEEKLY;BYDAY=MO,WE", "byday=MO,WE;FREQ=WEEKLY"));
    assert!(!same_rule("FREQ=WEEKLY;BYDAY=MO", "FREQ=WEEKLY;BYDAY=TU"));
}

#[test]
fn occurrences_have_their_own_ids() {
    let conn = open_test_db();
    let m = series(&conn, "Standup", "2027-01-04T09:00:00", "2027-01-04T09:15:00", "FREQ=WEEKLY;BYDAY=MO,WE;UNTIL=20270113");
    assert_eq!(m.recurrence_rule.as_deref(), Some("FREQ=WEEKLY;BYDAY=MO,WE;UNTIL=20270113T235959"));
    let shown = list(&conn, "2027-01-01T00:00:00", "2027-01-31T00:00:00");
    let ids: Vec<&str> = shown.iter().map(|(_, _, id)| id.as_str()).collect();
    assert_eq!(
        ids,
        [
            format!("{}_20270104T090000", m.id),
            format!("{}_20270106T090000", m.id),
            format!("{}_20270111T090000", m.id),
            format!("{}_20270113T090000", m.id),
        ]
    );
    let occ = get_event(&conn, ids[1]).unwrap().unwrap();
    assert_eq!((occ.start_time.as_str(), occ.end_time.as_str()), ("2027-01-06T09:00:00", "2027-01-06T09:15:00"));
    assert_eq!((occ.series_id.as_deref(), occ.recurrence_id.as_deref()), (Some(m.id.as_str()), Some("2027-01-06T09:00:00")));
    // Not an occurrence of the rule (a Tuesday), or past its end.
    assert!(get_event(&conn, &format!("{}_20270105T090000", m.id)).unwrap().is_none());
    assert!(get_event(&conn, &format!("{}_20270118T090000", m.id)).unwrap().is_none());
    assert_eq!(split_occurrence_id(&format!("{}_20270106", m.id)), Some((m.id.as_str(), "2027-01-06".to_string())));
    assert_eq!(split_occurrence_id(&format!("{}_20270106T090000Z", m.id)), Some((m.id.as_str(), "2027-01-06T09:00:00Z".to_string())));
    assert_eq!(split_occurrence_id(&m.id), None);
}

#[test]
fn this_occurrence_changed_and_deleted() {
    let conn = open_test_db();
    let m = series(&conn, "Standup", "2027-01-04T09:00:00", "2027-01-04T09:15:00", "FREQ=WEEKLY;COUNT=4");
    let second = format!("{}_20270111T090000", m.id);
    let third = format!("{}_20270118T090000", m.id);

    // Moved to the afternoon and renamed: shown once, at its new time.
    let mut up = moved("2027-01-11T14:00:00", "2027-01-11T14:30:00");
    up.title = Some("Standup (moved)".into());
    let e = update_scoped(&conn, &second, &up, Scope::This).unwrap().unwrap();
    assert_eq!((e.id.as_str(), e.start_time.as_str(), e.recurrence_rule.as_deref()), (second.as_str(), "2027-01-11T14:00:00", Some("FREQ=WEEKLY;COUNT=4")));
    let shown = list(&conn, "2027-01-01T00:00:00", "2027-02-28T00:00:00");
    assert_eq!(
        shown.iter().map(|(s, t, _)| (s.as_str(), t.as_str())).collect::<Vec<_>>(),
        [
            ("2027-01-04T09:00:00", "Standup"),
            ("2027-01-11T14:00:00", "Standup (moved)"),
            ("2027-01-18T09:00:00", "Standup"),
            ("2027-01-25T09:00:00", "Standup"),
        ]
    );
    // Changed again: the same override.
    update_scoped(&conn, &second, &titled("Standup (again)"), Scope::This).unwrap();
    assert_eq!(get_event(&conn, &second).unwrap().unwrap().title, "Standup (again)");
    assert_eq!(get_event(&conn, &second).unwrap().unwrap().start_time, "2027-01-11T14:00:00");

    // Its reminder follows it (14:00 Stockholm = 13:00Z, 10 min before); the
    // original 09:00 one is gone.
    assert_eq!(due_local_reminders(&conn, at("2027-01-11T12:49:00Z"), at("2027-01-11T12:50:00Z")).unwrap().len(), 1);
    assert!(due_local_reminders(&conn, at("2027-01-11T07:49:00Z"), at("2027-01-11T07:50:00Z")).unwrap().is_empty());

    // Deleting one occurrence: an EXDATE; its reminder goes too.
    assert!(delete_scoped(&conn, &third, Scope::This).unwrap());
    assert!(get_event(&conn, &third).unwrap().is_none());
    assert!(due_local_reminders(&conn, at("2027-01-18T07:49:00Z"), at("2027-01-18T07:50:00Z")).unwrap().is_empty());
    let due = due_local_reminders(&conn, at("2027-01-25T07:49:00Z"), at("2027-01-25T07:50:00Z")).unwrap();
    assert_eq!(due.iter().map(|d| d.id.as_str()).collect::<Vec<_>>(), [format!("{}_20270125T090000", m.id)]);
    // Deleting the changed one removes the override and excludes the date.
    assert!(delete_scoped(&conn, &second, Scope::This).unwrap());
    assert_eq!(starts(&conn, "2027-01-01T00:00:00", "2027-02-28T00:00:00"), ["2027-01-04T09:00:00", "2027-01-25T09:00:00"]);
    assert_eq!(get_row(&conn, &m.id).unwrap().unwrap().exdates.as_deref(), Some(r#"["2027-01-18T09:00:00","2027-01-11T09:00:00"]"#));
}

#[test]
fn this_and_following_splits_the_series() {
    let conn = open_test_db();
    let m = series(&conn, "Training", "2027-01-04T18:00:00", "2027-01-04T19:00:00", "FREQ=WEEKLY;COUNT=6");
    // Exceptions on both sides of the split.
    update_scoped(&conn, &format!("{}_20270111T180000", m.id), &titled("Training (before)"), Scope::This).unwrap();
    update_scoped(&conn, &format!("{}_20270201T180000", m.id), &titled("Training (after)"), Scope::This).unwrap();
    delete_scoped(&conn, &format!("{}_20270208T180000", m.id), Scope::This).unwrap();
    delete_scoped(&conn, &format!("{}_20270104T180000", m.id), Scope::This).unwrap();

    // Renamed from 18 January on, times unchanged.
    let mut up = titled("Training (new)");
    up.recurrence_rule = Some("FREQ=WEEKLY;COUNT=6".into()); // the form sends the rule it shows
    let new = update_scoped(&conn, &format!("{}_20270118T180000", m.id), &up, Scope::Following).unwrap().unwrap();
    assert_ne!(new.id, m.id);
    // The old series ends before the split, keeping its earlier exceptions.
    let old = get_row(&conn, &m.id).unwrap().unwrap();
    assert_eq!(old.recurrence_rule.as_deref(), Some("FREQ=WEEKLY;UNTIL=20270118T175959"));
    assert_eq!(old.exdates.as_deref(), Some(r#"["2027-01-04T18:00:00"]"#));
    // The new one has the rest of COUNT (6 - 2 before the split).
    assert_eq!(new.recurrence_rule.as_deref(), Some("FREQ=WEEKLY;COUNT=4"));
    let shown = list(&conn, "2027-01-01T00:00:00", "2027-03-31T00:00:00");
    assert_eq!(
        shown.iter().map(|(s, t, _)| (s.as_str(), t.as_str())).collect::<Vec<_>>(),
        [
            ("2027-01-11T18:00:00", "Training (before)"),
            ("2027-01-18T18:00:00", "Training (new)"),
            ("2027-01-25T18:00:00", "Training (new)"),
            ("2027-02-01T18:00:00", "Training (after)"),
        ]
    );
    // The later exception now belongs to the new series.
    let after = shown.iter().find(|(_, t, _)| t == "Training (after)").unwrap();
    assert_eq!(after.2, format!("{}_20270201T180000", new.id));

    // Moving the rest to 19:00 drops the exceptions after the split.
    let up = moved("2027-01-25T19:00:00", "2027-01-25T20:00:00");
    update_scoped(&conn, &format!("{}_20270125T180000", new.id), &up, Scope::Following).unwrap().unwrap();
    assert_eq!(
        starts(&conn, "2027-01-01T00:00:00", "2027-03-31T00:00:00"),
        ["2027-01-11T18:00:00", "2027-01-18T18:00:00", "2027-01-25T19:00:00", "2027-02-01T19:00:00", "2027-02-08T19:00:00"]
    );

    // "Following" on the first occurrence is the whole series.
    let first = list(&conn, "2027-01-18T00:00:00", "2027-01-19T00:00:00").remove(0).2;
    update_scoped(&conn, &first, &titled("Renamed"), Scope::Following).unwrap();
    assert_eq!(get_row(&conn, &new.id).unwrap().unwrap().title, "Renamed");
}

#[test]
fn all_occurrences_move_together_and_keep_their_exceptions() {
    let conn = open_test_db();
    let m = series(&conn, "Lunch", "2027-01-04T12:00:00", "2027-01-04T13:00:00", "FREQ=DAILY;COUNT=5");
    // Day 2 renamed (not moved), day 3 moved to 14:00, day 4 removed.
    update_scoped(&conn, &format!("{}_20270105T120000", m.id), &titled("Lunch with guests"), Scope::This).unwrap();
    update_scoped(&conn, &format!("{}_20270106T120000", m.id), &moved("2027-01-06T14:00:00", "2027-01-06T15:00:00"), Scope::This).unwrap();
    delete_scoped(&conn, &format!("{}_20270107T120000", m.id), Scope::This).unwrap();

    // Edited from day 5: half an hour later, 45 minutes long, a new place.
    let mut up = moved("2027-01-08T12:30:00", "2027-01-08T13:15:00");
    up.location = Some("Canteen".into());
    let e = update_scoped(&conn, &format!("{}_20270108T120000", m.id), &up, Scope::All).unwrap().unwrap();
    assert_eq!((e.start_time.as_str(), e.end_time.as_str()), ("2027-01-08T12:30:00", "2027-01-08T13:15:00"));
    let master = get_row(&conn, &m.id).unwrap().unwrap();
    assert_eq!((master.start_time.as_str(), master.location.as_str()), ("2027-01-04T12:30:00", "Canteen"));
    assert_eq!(master.exdates.as_deref(), Some(r#"["2027-01-07T12:30:00"]"#));
    let shown = list_events(&conn, "2027-01-01T00:00:00", "2027-01-31T00:00:00").unwrap();
    let rows: Vec<(&str, &str, &str)> = shown.iter().map(|e| (e.start_time.as_str(), e.title.as_str(), e.location.as_str())).collect();
    assert_eq!(
        rows,
        [
            ("2027-01-04T12:30:00", "Lunch", "Canteen"),
            // Renamed, not moved: moves with the series and gets the new place.
            ("2027-01-05T12:30:00", "Lunch with guests", "Canteen"),
            // Moved by hand: stays at its own time.
            ("2027-01-06T14:00:00", "Lunch", "Canteen"),
            ("2027-01-08T12:30:00", "Lunch", "Canteen"),
        ]
    );

    // No longer repeating: one event, the exceptions go.
    let up = UpdateEvent { recurrence_rule: Some(String::new()), ..Default::default() };
    update_scoped(&conn, &m.id, &up, Scope::All).unwrap();
    assert_eq!(starts(&conn, "2027-01-01T00:00:00", "2027-01-31T00:00:00"), ["2027-01-04T12:30:00"]);
    let n: i64 = conn.query_row("SELECT COUNT(*) FROM calendar_events", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 1);
}

#[test]
fn deleting_following_and_all() {
    let conn = open_test_db();
    let m = series(&conn, "Class", "2027-01-04T08:00:00", "2027-01-04T09:00:00", "FREQ=WEEKLY");
    update_scoped(&conn, &format!("{}_20270125T080000", m.id), &titled("Class (exam)"), Scope::This).unwrap();
    assert!(delete_scoped(&conn, &format!("{}_20270118T080000", m.id), Scope::Following).unwrap());
    assert_eq!(starts(&conn, "2027-01-01T00:00:00", "2027-03-01T00:00:00"), ["2027-01-04T08:00:00", "2027-01-11T08:00:00"]);
    assert_eq!(get_row(&conn, &m.id).unwrap().unwrap().recurrence_rule.as_deref(), Some("FREQ=WEEKLY;UNTIL=20270118T075959"));

    update_scoped(&conn, &format!("{}_20270111T080000", m.id), &titled("Class (moved)"), Scope::This).unwrap();
    assert!(delete_scoped(&conn, &format!("{}_20270111T080000", m.id), Scope::All).unwrap());
    let n: i64 = conn.query_row("SELECT COUNT(*) FROM calendar_events", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 0, "master and exceptions are gone");
    assert!(!delete_scoped(&conn, &format!("{}_20270111T080000", m.id), Scope::All).unwrap());
}

#[test]
fn series_keep_local_time_across_daylight_saving_with_exceptions() {
    let conn = open_test_db();
    // Thursdays 09:00 Stockholm through the change on 28 March 2027.
    let m = series(&conn, "Weekly", "2027-03-18T09:00:00", "2027-03-18T09:30:00", "FREQ=WEEKLY;COUNT=4");
    update_scoped(&conn, &format!("{}_20270325T090000", m.id), &moved("2027-03-25T11:00:00", "2027-03-25T11:30:00"), Scope::This).unwrap();
    // Everything to 10:00 local, edited from an occurrence after the change.
    update_scoped(&conn, &format!("{}_20270401T090000", m.id), &moved("2027-04-01T10:00:00", "2027-04-01T10:30:00"), Scope::All).unwrap();
    assert_eq!(
        starts(&conn, "2027-03-01T00:00:00", "2027-04-30T00:00:00"),
        ["2027-03-18T10:00:00", "2027-03-25T11:00:00", "2027-04-01T10:00:00", "2027-04-08T10:00:00"]
    );
    // Reminders at 09:50 local: 08:50Z in winter, 07:50Z in summer; the
    // exception at 11:00 local (10:00Z, winter) reminds at 09:50Z.
    let due = |from: &str, to: &str| due_local_reminders(&conn, at(from), at(to)).unwrap().into_iter().map(|d| d.start).collect::<Vec<_>>();
    assert_eq!(due("2027-03-18T08:49:00Z", "2027-03-18T08:50:00Z"), ["2027-03-18T09:00:00Z"]);
    assert_eq!(due("2027-03-25T09:49:00Z", "2027-03-25T09:50:00Z"), ["2027-03-25T10:00:00Z"]);
    assert!(due("2027-03-25T08:49:00Z", "2027-03-25T08:50:00Z").is_empty());
    assert_eq!(due("2027-04-08T07:49:00Z", "2027-04-08T07:50:00Z"), ["2027-04-08T08:00:00Z"]);
}

#[test]
fn all_day_series_split_on_dates() {
    let (old, new) = split_rules("FREQ=DAILY;COUNT=10", chrono::NaiveDate::from_ymd_opt(2027, 5, 4).unwrap().and_hms_opt(0, 0, 0).unwrap(), TimeForm::Date, 3);
    assert_eq!((old.as_str(), new.as_str()), ("FREQ=DAILY;UNTIL=20270503", "FREQ=DAILY;COUNT=7"));
    let (old, _) = split_rules("FREQ=DAILY", chrono::NaiveDate::from_ymd_opt(2027, 5, 4).unwrap().and_hms_opt(7, 0, 0).unwrap(), TimeForm::Utc, 0);
    assert_eq!(old, "FREQ=DAILY;UNTIL=20270504T065959Z");
}

#[test]
fn an_occurrence_changed_while_another_connection_writes() {
    // update_scoped looks the event up, then writes: on its own connection
    // while another writes, it waits instead of "database is locked".
    let p = crate::db::write_tx_tests::pair();
    let m = series(&p.a, "Standup", "2027-01-04T09:00:00", "2027-01-04T09:15:00", "FREQ=WEEKLY;COUNT=4");
    let second = format!("{}_20270111T090000", m.id);
    let id = second.clone();
    let (r, b) = crate::db::write_tx_tests::while_writing(&p.a, p.b, move |b| update_scoped(b, &id, &titled("Moved"), Scope::This));
    assert!(r.unwrap().is_some());
    assert_eq!(get_event(&b, &second).unwrap().unwrap().title, "Moved");
}
