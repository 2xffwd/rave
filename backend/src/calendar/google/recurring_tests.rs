//! Google changes to recurring events against a local server standing in for
//! the Calendar API: what is sent for create, patch-all, this-and-following
//! and the deletions, and what is refused before anything is sent.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use aes_gcm::{Aes256Gcm, Key, KeyInit};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use serde_json::{json, Value};

use super::super::{EventInput, GoogleCalendar};
use crate::db;
use crate::db::calendar_series::Scope;

const USER: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const TZ: &str = "Europe/Stockholm";

/// One request the fake API saw.
#[derive(Debug, Clone)]
struct Seen {
    method: String,
    path: String,
    query: String,
    body: Value,
}

#[derive(Default)]
struct Fake {
    seen: Mutex<Vec<Seen>>,
    /// What an events listing (sync) returns.
    listing: Mutex<Value>,
    /// Refuse patches to the master (a split whose trim fails).
    fail_master_patch: AtomicBool,
}

impl Fake {
    fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }
    /// Requests other than GETs (the changes sent).
    fn writes(&self) -> Vec<Seen> {
        self.seen().into_iter().filter(|s| s.method != "GET").collect()
    }
}

fn master() -> Value {
    json!({
        "id": "ser1",
        "status": "confirmed",
        "summary": "Standup",
        "description": "Daily sync",
        "location": "Room 1",
        "start": { "dateTime": "2027-01-04T09:00:00+01:00", "timeZone": TZ },
        "end": { "dateTime": "2027-01-04T09:15:00+01:00", "timeZone": TZ },
        "recurrence": ["RRULE:FREQ=WEEKLY;COUNT=6", "EXDATE;TZID=Europe/Stockholm:20270125T090000"],
        "attendees": [
            { "email": "me@example.com", "organizer": true, "self": true, "responseStatus": "accepted" },
            { "email": "guest@example.com", "displayName": "A Guest", "responseStatus": "accepted" }
        ],
        "conferenceData": { "conferenceId": "abc-defg-hij", "conferenceSolution": { "name": "Google Meet" } },
        "organizer": { "email": "me@example.com", "self": true },
        "reminders": { "useDefault": true }
    })
}

async fn serve(fake: Arc<Fake>) -> String {
    let app = axum::Router::new().fallback(move |req: axum::extract::Request| {
        let fake = Arc::clone(&fake);
        async move {
            let method = req.method().to_string();
            let path = req.uri().path().to_string();
            let query = req.uri().query().unwrap_or("").to_string();
            let bytes = axum::body::to_bytes(req.into_body(), 1 << 20).await.unwrap_or_default();
            let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
            fake.seen.lock().unwrap().push(Seen { method: method.clone(), path: path.clone(), query, body: body.clone() });
            let event = path.strip_prefix("/calendars/primary/events/").map(str::to_string);
            match (method.as_str(), event.as_deref()) {
                ("GET", None) => axum::Json(fake.listing.lock().unwrap().clone()).into_response(),
                ("GET", Some("ser1")) => axum::Json(master()).into_response(),
                ("GET", Some("solo")) => axum::Json(json!({ "id": "solo", "summary": "Solo" })).into_response(),
                ("GET", Some(_)) => StatusCode::NOT_FOUND.into_response(),
                ("PATCH", Some("theirs")) => (
                    StatusCode::FORBIDDEN,
                    axum::Json(json!({ "error": { "code": 403, "message": "Forbidden", "errors": [{ "reason": "forbiddenForNonOrganizer" }] } })),
                )
                    .into_response(),
                ("PATCH", Some("ser1")) if fake.fail_master_patch.load(Ordering::SeqCst) => {
                    (StatusCode::INTERNAL_SERVER_ERROR, axum::Json(json!({ "error": { "message": "Backend Error" } }))).into_response()
                }
                ("PATCH", Some(id)) => {
                    // The instance as Google would return it after the change.
                    let mut ev = json!({
                        "id": id, "status": "confirmed", "summary": "Standup",
                        "start": { "dateTime": "2027-01-11T08:00:00Z" }, "end": { "dateTime": "2027-01-11T08:15:00Z" },
                        "recurringEventId": "ser1", "originalStartTime": { "dateTime": "2027-01-11T08:00:00Z" },
                        "organizer": { "email": "me@example.com", "self": true }
                    });
                    if let Some(obj) = body.as_object() {
                        for (k, v) in obj {
                            ev[k] = v.clone();
                        }
                    }
                    axum::Json(ev).into_response()
                }
                ("POST", None) => {
                    let mut ev = body.clone();
                    ev["id"] = json!("new1");
                    axum::Json(ev).into_response()
                }
                ("DELETE", Some(_)) => StatusCode::NO_CONTENT.into_response(),
                _ => StatusCode::NOT_FOUND.into_response(),
            }
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

struct Fixture {
    _tmp: tempfile::TempDir,
    pool: Arc<db::pool::DbPoolManager>,
    g: GoogleCalendar,
    fake: Arc<Fake>,
}

/// An instance of `ser1` (weekly Mondays 09:00 Stockholm) as synced.
fn instance(day: &str) -> String {
    format!(
        "(1, 'primary', 'ser1_202701{day}T080000Z', 'ser1@google.com', 'Standup', 'Daily sync', 'Room 1',
          '2027-01-{day}T08:00:00Z', '2027-01-{day}T08:15:00Z', 0,
          '[{{\"email\":\"me@example.com\",\"organizer\":true,\"self\":true,\"responseStatus\":\"accepted\"}},{{\"email\":\"guest@example.com\",\"displayName\":\"A Guest\",\"responseStatus\":\"accepted\"}}]',
          '[\"me@example.com\",\"guest@example.com\"]', 'ser1', '2027-01-{day}T08:00:00Z', 0)"
    )
}

async fn fixture() -> Fixture {
    let fake = Arc::new(Fake::default());
    *fake.listing.lock().unwrap() = json!({ "items": [], "nextSyncToken": "t2" });
    let api = serve(Arc::clone(&fake)).await;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_string_lossy().to_string();
    crate::auth::user_data::provision_user_data(&dir, USER).unwrap();
    let pool = Arc::new(db::pool::DbPoolManager::new(dir, 2, Duration::from_secs(600), 10));
    let rows = ["04", "11", "18"].map(instance).join(",");
    db::pool::with_user_db(&pool, USER, move |c| {
        c.execute_batch(&format!(
            "INSERT INTO google_accounts (id, email, refresh_token_enc, access_token, access_expires)
               VALUES (1, 'me@example.com', x'00', 'token', 9999999999);
             INSERT INTO google_calendars (account_id, calendar_id, summary, selected, access_role, sync_token)
               VALUES (1, 'primary', 'Me', 1, 'owner', 't1');
             INSERT INTO google_events (account_id, calendar_id, event_id, ical_uid, summary, description, location,
                 start_time, end_time, all_day, guests, attendees, recurring_event_id, original_start, guest_copy)
               VALUES {rows};
             INSERT INTO google_events (account_id, calendar_id, event_id, summary, start_time, end_time, organizer, guest_copy)
               VALUES (1, 'primary', 'theirs', 'Their meeting', '2027-01-05T08:00:00Z', '2027-01-05T09:00:00Z', 'boss@example.com', 0),
                      (1, 'primary', 'solo', 'Solo', '2027-01-07T08:00:00Z', '2027-01-07T09:00:00Z', 'me@example.com', 0),
                      (1, 'primary', 'guestonly', 'Guest copy', '2027-01-06T08:00:00Z', '2027-01-06T09:00:00Z', 'boss@example.com', 1);"
        ))
        .map_err(|e| e.to_string())
    })
    .await
    .unwrap();
    let g = GoogleCalendar {
        client_id: "id".into(),
        client_secret: "secret".into(),
        redirect_uri: "https://rave.example/cb".into(),
        cipher: Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&[7u8; 32])),
        http: reqwest::Client::new(),
        api,
        last_sync: Mutex::new(Default::default()),
        contact_syncs: Mutex::new(Default::default()),
    };
    Fixture { _tmp: tmp, pool, g, fake }
}

/// The form's view of an instance of `ser1` (as the route fills it).
fn form(day: &str) -> EventInput {
    EventInput {
        title: "Standup".into(),
        description: "Daily sync".into(),
        location: "Room 1".into(),
        start_time: format!("2027-01-{day}T09:00:00"),
        end_time: format!("2027-01-{day}T09:15:00"),
        all_day: false,
        attendees: vec!["me@example.com".into(), "guest@example.com".into()],
        time_zone: Some(TZ.into()),
        recurrence: Some("FREQ=WEEKLY;COUNT=6".into()),
        quiet: false,
    }
}

#[tokio::test]
async fn a_new_series_is_created_with_its_rule_and_zone() {
    let f = fixture().await;
    let input = EventInput {
        title: "Yoga".into(),
        description: String::new(),
        location: String::new(),
        start_time: "2027-01-04T18:00:00".into(),
        end_time: "2027-01-04T19:00:00".into(),
        all_day: false,
        attendees: vec![],
        time_zone: Some(TZ.into()),
        recurrence: Some("FREQ=WEEKLY;BYDAY=MO;UNTIL=20270331".into()),
        quiet: false,
    };
    f.g.create_event(&f.pool, USER, 1, "primary", &input).await.unwrap();
    let w = f.fake.writes();
    assert_eq!(w.len(), 1);
    assert_eq!((w[0].method.as_str(), w[0].path.as_str(), w[0].query.as_str()), ("POST", "/calendars/primary/events", "sendUpdates=none"));
    let b = &w[0].body;
    // UNTIL: the end of 31 March in Stockholm, in UTC; times with their zone.
    assert_eq!(b["recurrence"], json!(["RRULE:FREQ=WEEKLY;BYDAY=MO;UNTIL=20270331T215959Z"]));
    assert_eq!(b["start"], json!({ "dateTime": "2027-01-04T18:00:00", "timeZone": TZ }));
    assert_eq!(b["end"], json!({ "dateTime": "2027-01-04T19:00:00", "timeZone": TZ }));
    // Then the calendar is synced for the instances.
    assert!(f.fake.seen().iter().any(|s| s.method == "GET" && s.path == "/calendars/primary/events" && s.query.contains("syncToken=t1")));

    // An all-day series keeps a date UNTIL; a UTC time still gets the zone.
    let all_day = EventInput { all_day: true, start_time: "2027-01-04T00:00:00".into(), end_time: "2027-01-04T23:59:59".into(), ..input };
    f.g.create_event(&f.pool, USER, 1, "primary", &all_day).await.unwrap();
    let b = &f.fake.writes()[1].body;
    assert_eq!(b["recurrence"], json!(["RRULE:FREQ=WEEKLY;BYDAY=MO;UNTIL=20270331"]));
    assert_eq!((b["start"].clone(), b["end"].clone()), (json!({ "date": "2027-01-04" }), json!({ "date": "2027-01-05" })));
    assert_eq!(super::super::google_time_in("2027-01-04T17:00:00Z", false, false, Some(TZ), true), json!({ "dateTime": "2027-01-04T17:00:00Z", "timeZone": TZ }));
}

#[tokio::test]
async fn this_instance_gets_only_the_changed_fields() {
    let f = fixture().await;
    let mut input = form("11");
    input.title = "Standup (short)".into();
    input.end_time = "2027-01-11T09:10:00".into();
    f.g.update_event(&f.pool, USER, 1, "ser1_20270111T080000Z", &input, Scope::This).await.unwrap();
    let w = f.fake.writes();
    assert_eq!(w.len(), 1);
    assert_eq!((w[0].method.as_str(), w[0].path.as_str()), ("PATCH", "/calendars/primary/events/ser1_20270111T080000Z"));
    assert_eq!(
        w[0].body,
        json!({
            "summary": "Standup (short)",
            "start": { "dateTime": "2027-01-11T09:00:00", "timeZone": TZ },
            "end": { "dateTime": "2027-01-11T09:10:00", "timeZone": TZ }
        })
    );
    assert_eq!(w[0].query, "sendUpdates=all", "guests hear about it");

    // Nothing changed: nothing sent.
    f.g.update_event(&f.pool, USER, 1, "ser1_20270118T080000Z", &form("18"), Scope::This).await.unwrap();
    assert_eq!(f.fake.writes().len(), 1);

    // A new guest keeps the others' answers.
    let mut input = form("18");
    input.attendees.push("new@example.com".into());
    f.g.update_event(&f.pool, USER, 1, "ser1_20270118T080000Z", &input, Scope::This).await.unwrap();
    let body = &f.fake.writes()[1].body;
    assert_eq!(body.as_object().unwrap().keys().collect::<Vec<_>>(), ["attendees"]);
    assert_eq!(body["attendees"][1], json!({ "email": "guest@example.com", "displayName": "A Guest", "responseStatus": "accepted" }));
    assert_eq!(body["attendees"][2], json!({ "email": "new@example.com" }));
}

#[tokio::test]
async fn all_patches_the_master_with_changed_fields_only() {
    let f = fixture().await;
    // A new title from the third instance: the master gets only that (no
    // attendees or conference data that could be wiped).
    let mut input = form("18");
    input.title = "Team standup".into();
    f.g.update_event(&f.pool, USER, 1, "ser1_20270118T080000Z", &input, Scope::All).await.unwrap();
    let w = f.fake.writes();
    assert_eq!(w.len(), 1);
    assert_eq!((w[0].method.as_str(), w[0].path.as_str()), ("PATCH", "/calendars/primary/events/ser1"));
    assert_eq!(w[0].body, json!({ "summary": "Team standup" }));
    // The master was read first and the calendar synced after.
    let seen = f.fake.seen();
    assert!(seen.iter().any(|s| s.method == "GET" && s.path == "/calendars/primary/events/ser1"));
    assert!(seen.last().is_some_and(|s| s.method == "GET" && s.path == "/calendars/primary/events/ser1"), "the series rule is fetched again");

    // Half an hour later from the second instance: the master's start moves
    // by as much, on its own clock and zone; a new rule replaces the RRULE
    // and keeps the EXDATE.
    let mut input = form("11");
    input.start_time = "2027-01-11T09:30:00".into();
    input.end_time = "2027-01-11T10:00:00".into();
    input.recurrence = Some("FREQ=WEEKLY;COUNT=8".into());
    f.g.update_event(&f.pool, USER, 1, "ser1_20270111T080000Z", &input, Scope::All).await.unwrap();
    let w = f.fake.writes();
    assert_eq!(
        w[1].body,
        json!({
            "start": { "dateTime": "2027-01-04T09:30:00", "timeZone": TZ },
            "end": { "dateTime": "2027-01-04T10:00:00", "timeZone": TZ },
            "recurrence": ["RRULE:FREQ=WEEKLY;COUNT=8", "EXDATE;TZID=Europe/Stockholm:20270125T090000"]
        })
    );
}

#[tokio::test]
async fn this_and_following_creates_a_new_series_and_trims_the_old() {
    let f = fixture().await;
    let mut input = form("18");
    input.title = "Standup v2".into();
    f.g.update_event(&f.pool, USER, 1, "ser1_20270118T080000Z", &input, Scope::Following).await.unwrap();
    let w = f.fake.writes();
    assert_eq!(w.iter().map(|s| (s.method.as_str(), s.path.as_str())).collect::<Vec<_>>(), [
        ("POST", "/calendars/primary/events"),
        ("PATCH", "/calendars/primary/events/ser1"),
    ]);
    let new = &w[0].body;
    assert!(w[0].query.contains("conferenceDataVersion=1") && w[0].query.contains("sendUpdates=all"), "{}", w[0].query);
    assert_eq!(new["summary"], json!("Standup v2"));
    assert_eq!(new["description"], json!("Daily sync"));
    assert_eq!(new["conferenceData"]["conferenceId"], json!("abc-defg-hij"));
    assert_eq!(new["start"], json!({ "dateTime": "2027-01-18T09:00:00", "timeZone": TZ }));
    // The rest of COUNT=6 after two instances; guests invited again without old answers.
    assert_eq!(new["recurrence"], json!(["RRULE:FREQ=WEEKLY;COUNT=4"]));
    assert_eq!(new["attendees"][1], json!({ "email": "guest@example.com", "displayName": "A Guest" }));
    assert!(new.get("id").is_none() && new.get("iCalUID").is_none());
    // The old series ends one second before the split instance (UTC).
    assert_eq!(w[1].body, json!({ "recurrence": ["RRULE:FREQ=WEEKLY;UNTIL=20270118T075959Z", "EXDATE;TZID=Europe/Stockholm:20270125T090000"] }));
}

#[tokio::test]
async fn a_failed_trim_removes_the_new_series() {
    let f = fixture().await;
    f.fake.fail_master_patch.store(true, Ordering::SeqCst);
    let err = f.g.update_event(&f.pool, USER, 1, "ser1_20270118T080000Z", &form("18"), Scope::Following).await.unwrap_err();
    assert!(err.contains("Backend Error"), "{err}");
    let w = f.fake.writes();
    assert_eq!(w.iter().map(|s| (s.method.as_str(), s.path.as_str())).collect::<Vec<_>>(), [
        ("POST", "/calendars/primary/events"),
        ("PATCH", "/calendars/primary/events/ser1"),
        ("DELETE", "/calendars/primary/events/new1"),
    ]);
}

#[tokio::test]
async fn deleting_one_following_or_all() {
    let f = fixture().await;
    f.g.delete_event(&f.pool, USER, 1, "ser1_20270104T080000Z", Scope::This, false).await.unwrap();
    f.g.delete_event(&f.pool, USER, 1, "ser1_20270118T080000Z", Scope::Following, false).await.unwrap();
    f.g.delete_event(&f.pool, USER, 1, "ser1_20270111T080000Z", Scope::All, false).await.unwrap();
    let w = f.fake.writes();
    assert_eq!(w.iter().map(|s| (s.method.as_str(), s.path.as_str())).collect::<Vec<_>>(), [
        ("DELETE", "/calendars/primary/events/ser1_20270104T080000Z"),
        ("PATCH", "/calendars/primary/events/ser1"),
        ("DELETE", "/calendars/primary/events/ser1"),
    ]);
    assert_eq!(w[1].body, json!({ "recurrence": ["RRULE:FREQ=WEEKLY;UNTIL=20270118T075959Z", "EXDATE;TZID=Europe/Stockholm:20270125T090000"] }));
}

#[tokio::test]
async fn quiet_changes_tell_no_guests() {
    // An agent without the right to send mail: Google is asked not to mail
    // the guests, for a new meeting, a change and the deletions.
    let f = fixture().await;
    let input = EventInput {
        title: "Review".into(),
        description: String::new(),
        location: String::new(),
        start_time: "2027-01-08T10:00:00".into(),
        end_time: "2027-01-08T11:00:00".into(),
        all_day: false,
        attendees: vec!["guest@example.com".into()],
        time_zone: Some(TZ.into()),
        recurrence: None,
        quiet: true,
    };
    f.g.create_event(&f.pool, USER, 1, "primary", &input).await.unwrap();
    let mut changed = form("11");
    changed.title = "Standup (moved)".into();
    changed.quiet = true;
    f.g.update_event(&f.pool, USER, 1, "ser1_20270111T080000Z", &changed, Scope::This).await.unwrap();
    f.g.delete_event(&f.pool, USER, 1, "ser1_20270118T080000Z", Scope::Following, true).await.unwrap();
    f.g.delete_event(&f.pool, USER, 1, "ser1_20270104T080000Z", Scope::This, true).await.unwrap();
    let w = f.fake.writes();
    assert_eq!(w.len(), 4, "{w:?}");
    assert_eq!(w[0].body["attendees"], json!([{ "email": "guest@example.com" }]), "the guest is still on the event");
    assert!(w.iter().all(|s| s.query.contains("sendUpdates=none")), "{w:?}");
    // Not quiet, the guests are told.
    f.g.delete_event(&f.pool, USER, 1, "ser1_20270111T080000Z", Scope::This, false).await.unwrap();
    assert_eq!(f.fake.writes()[4].query, "sendUpdates=all");
}

#[tokio::test]
async fn guests_cannot_change_someone_elses_event() {
    let f = fixture().await;
    let input = EventInput { title: "Mine now".into(), ..form("06") };
    // Known as a guest's copy: refused before anything is sent.
    let err = f.g.update_event(&f.pool, USER, 1, "guestonly", &input, Scope::This).await.unwrap_err();
    assert_eq!(err, super::super::NOT_ORGANIZER);
    assert!(f.fake.writes().is_empty());
    // Google says so (403 forbiddenForNonOrganizer): the same answer.
    let err = f.g.update_event(&f.pool, USER, 1, "theirs", &input, Scope::This).await.unwrap_err();
    assert_eq!(err, super::super::NOT_ORGANIZER);
}

#[tokio::test]
async fn sync_keeps_series_rules_and_guest_copies() {
    let f = fixture().await;
    *f.fake.listing.lock().unwrap() = json!({
        "items": [
            { "id": "ser1_20270125T080000Z", "status": "confirmed", "summary": "Standup", "recurringEventId": "ser1",
              "originalStartTime": { "dateTime": "2027-01-25T09:00:00+01:00", "timeZone": TZ },
              "start": { "dateTime": "2027-01-25T09:00:00+01:00" }, "end": { "dateTime": "2027-01-25T09:15:00+01:00" },
              "organizer": { "email": "me@example.com", "self": true } },
            { "id": "inv1", "status": "confirmed", "summary": "Their review",
              "start": { "dateTime": "2027-01-26T13:00:00Z" }, "end": { "dateTime": "2027-01-26T14:00:00Z" },
              "organizer": { "email": "boss@example.com" } },
            { "id": "inv2", "status": "confirmed", "summary": "Open planning", "guestsCanModify": true,
              "start": { "dateTime": "2027-01-27T13:00:00Z" }, "end": { "dateTime": "2027-01-27T14:00:00Z" },
              "organizer": { "email": "boss@example.com" } }
        ],
        "nextSyncToken": "t2"
    });
    f.g.sync_calendar(&f.pool, USER, 1, "token", "primary", Some("t1".into())).await.unwrap();
    let events = db::pool::with_user_db(&f.pool, USER, |c| crate::calendar::store::events_in_range(c, "2027-01-01T00:00:00Z", "2027-02-01T00:00:00Z"))
        .await
        .unwrap();
    let get = |id: &str| events.iter().find(|e| e.id == id).unwrap().clone();
    let inst = get("google:1:ser1_20270125T080000Z");
    assert_eq!((inst.series_id.as_deref(), inst.recurrence_rule.as_deref()), (Some("ser1"), Some("FREQ=WEEKLY;COUNT=6")));
    assert!(!inst.guest_copy);
    assert!(get("google:1:inv1").guest_copy);
    assert!(!get("google:1:inv2").guest_copy, "guests may change it");
    let original: String = db::pool::with_user_db(&f.pool, USER, |c| {
        c.query_row("SELECT original_start FROM google_events WHERE event_id = 'ser1_20270125T080000Z'", [], |r| r.get(0)).map_err(|e| e.to_string())
    })
    .await
    .unwrap();
    assert_eq!(original, "2027-01-25T08:00:00Z");
}

#[tokio::test]
async fn a_single_event_can_start_repeating() {
    let f = fixture().await;
    let input = EventInput {
        title: "Solo".into(),
        description: String::new(),
        location: String::new(),
        start_time: "2027-01-07T09:00:00".into(),
        end_time: "2027-01-07T10:00:00".into(),
        all_day: false,
        attendees: vec![],
        time_zone: Some(TZ.into()),
        recurrence: Some("FREQ=DAILY;COUNT=3".into()),
        quiet: false,
    };
    f.g.update_event(&f.pool, USER, 1, "solo", &input, Scope::This).await.unwrap();
    let w = f.fake.writes();
    assert_eq!((w[0].method.as_str(), w[0].path.as_str()), ("PATCH", "/calendars/primary/events/solo"));
    assert_eq!(
        w[0].body,
        json!({
            "recurrence": ["RRULE:FREQ=DAILY;COUNT=3"],
            "start": { "dateTime": "2027-01-07T09:00:00", "timeZone": TZ },
            "end": { "dateTime": "2027-01-07T10:00:00", "timeZone": TZ }
        })
    );
    // The single copy is gone here; the instances come with the sync.
    let left: i64 = db::pool::with_user_db(&f.pool, USER, |c| {
        c.query_row("SELECT COUNT(*) FROM google_events WHERE event_id = 'solo'", [], |r| r.get(0)).map_err(|e| e.to_string())
    })
    .await
    .unwrap();
    assert_eq!(left, 0);
}
