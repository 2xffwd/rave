//! CalDAV accounts end to end against an in-process fake CalDAV server
//! (listed in the private-host allowlist as `127.0.0.1/32`): discovery through
//! `/.well-known/caldav`, principal and home set; sync-collection with tokens
//! (incremental, truncated, forgotten), the ctag/etag fallback, multiget,
//! Basic and Digest, deletions, recurrence with overrides and EXDATE, and
//! credentials that never reach another origin.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use base64::Engine;

use super::*;
use crate::dav::{auth_params, digest_header, escape, DigestChallenge};
use crate::calendar::http::{CalendarHttp, PrivateHosts};

pub(crate) const USER: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
pub(crate) const LOGIN: &str = "alex@example.com";
pub(crate) const PASSWORD: &str = "app-password-1";

/// Weekly on Mondays at 09:00 Stockholm time across the spring change; 15
/// March excluded, 22 March moved to 10:30.
const STANDUP: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Example//Test//EN\r\n\
BEGIN:VEVENT\r\nUID:standup@example.com\r\nDTSTART;TZID=Europe/Stockholm:20270301T090000\r\nDTEND;TZID=Europe/Stockholm:20270301T091500\r\n\
RRULE:FREQ=WEEKLY;COUNT=6\r\nEXDATE;TZID=Europe/Stockholm:20270315T090000\r\nSUMMARY:Standup\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT5M\r\nEND:VALARM\r\nEND:VEVENT\r\n\
BEGIN:VEVENT\r\nUID:standup@example.com\r\nRECURRENCE-ID;TZID=Europe/Stockholm:20270322T090000\r\nDTSTART;TZID=Europe/Stockholm:20270322T103000\r\n\
DTEND;TZID=Europe/Stockholm:20270322T104500\r\nSUMMARY:Standup (late)\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

fn single(uid: &str, start: &str, summary: &str) -> String {
    format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:{uid}\r\nDTSTART:{start}\r\nDURATION:PT1H\r\nSUMMARY:{summary}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n")
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Mode {
    Basic,
    Digest,
}

pub(crate) struct Obj {
    pub(crate) etag: u64,
    pub(crate) data: String,
    pub(crate) mod_tok: u64,
}

pub(crate) struct FakeCal {
    pub(crate) name: String,
    /// The user may write (`write` privilege); PUT and DELETE refused otherwise.
    pub(crate) writable: bool,
    pub(crate) color: Option<String>,
    pub(crate) comp: &'static str,
    pub(crate) sync: bool,
    pub(crate) objects: BTreeMap<String, Obj>,
    pub(crate) ctag: u64,
    /// (token, object name) of every change, deletions included.
    pub(crate) log: Vec<(u64, String)>,
}

pub(crate) struct Fake {
    pub(crate) pass: String,
    pub(crate) mode: Mode,
    pub(crate) cals: BTreeMap<String, FakeCal>,
    pub(crate) token: u64,
    /// Tokens below this are unknown (403).
    pub(crate) forget_before: u64,
    /// At most this many members per sync-collection answer.
    pub(crate) page: Option<usize>,
    pub(crate) well_known_to: Option<String>,
    pub(crate) home_href: Option<String>,
    pub(crate) foreign_href: Option<String>,
    /// sync-token offered, the report refused (501).
    pub(crate) sync_broken: bool,
    /// (method, path, depth, had credentials)
    pub(crate) requests: Vec<(String, String, String, bool)>,
    /// Hrefs asked for by multiget.
    pub(crate) multiget: Vec<String>,
    /// (method, path, If-Match, If-None-Match) of every PUT and DELETE.
    pub(crate) writes: Vec<(String, String, Option<String>, Option<String>)>,
    /// PUT answers carry no ETag (the server changed what it stored).
    pub(crate) no_etag_on_put: bool,
    /// Writes answered with a redirect to this URL.
    pub(crate) redirect_writes: Option<String>,
    /// Every conditional write refused with 412.
    pub(crate) always_conflict: bool,
    /// `calendar-auto-schedule` in the DAV header.
    pub(crate) auto_schedule: bool,
    /// Every request answered 503 (the server is down for a while).
    pub(crate) down: bool,
}

pub(crate) type Shared = Arc<Mutex<Fake>>;

impl Fake {
    pub(crate) fn new(mode: Mode) -> Self {
        Fake {
            pass: PASSWORD.into(),
            mode,
            cals: BTreeMap::new(),
            token: 1,
            forget_before: 0,
            page: None,
            well_known_to: None,
            home_href: None,
            foreign_href: None,
            sync_broken: false,
            requests: Vec::new(),
            multiget: Vec::new(),
            writes: Vec::new(),
            no_etag_on_put: false,
            redirect_writes: None,
            always_conflict: false,
            auto_schedule: false,
            down: false,
        }
    }

    pub(crate) fn calendar(&mut self, id: &str, name: &str, comp: &'static str, sync: bool) {
        self.cals.insert(
            id.into(),
            FakeCal { name: name.into(), writable: true, color: Some("#FF2968FF".into()), comp, sync, objects: BTreeMap::new(), ctag: 1, log: Vec::new() },
        );
    }

    pub(crate) fn put(&mut self, cal: &str, name: &str, data: &str) {
        self.token += 1;
        let tok = self.token;
        let c = self.cals.get_mut(cal).unwrap();
        c.ctag += 1;
        let etag = c.objects.get(name).map_or(1, |o| o.etag + 1);
        c.objects.insert(name.into(), Obj { etag, data: data.into(), mod_tok: tok });
        c.log.push((tok, name.into()));
    }

    pub(crate) fn delete(&mut self, cal: &str, name: &str) {
        self.token += 1;
        let tok = self.token;
        let c = self.cals.get_mut(cal).unwrap();
        c.ctag += 1;
        c.objects.remove(name);
        c.log.push((tok, name.into()));
    }
}

fn ms(inner: String) -> Response {
    (
        StatusCode::MULTI_STATUS,
        [("content-type", "application/xml; charset=utf-8")],
        format!(
            r#"<?xml version="1.0" encoding="utf-8"?><d:multistatus xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav" xmlns:cs="http://calendarserver.org/ns/" xmlns:a="http://apple.com/ns/ical/">{inner}</d:multistatus>"#
        ),
    )
        .into_response()
}

fn resp(href: &str, props: &str) -> String {
    format!("<d:response><d:href>{href}</d:href><d:propstat><d:prop>{props}</d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>")
}

fn token_url(n: u64) -> String {
    format!("http://fake.example/sync/{n}")
}

fn between<'a>(s: &'a str, a: &str, b: &str) -> Option<&'a str> {
    let i = s.find(a)? + a.len();
    let j = s[i..].find(b)? + i;
    Some(&s[i..j])
}

fn authorized(st: &Fake, method: &str, uri: &Uri, auth: Option<&str>) -> bool {
    match (st.mode, auth) {
        (Mode::Basic, Some(a)) => a == format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{LOGIN}:{}", st.pass))),
        (Mode::Digest, Some(a)) if a.starts_with("Digest ") => {
            let p = auth_params(&a[7..]);
            let ch = DigestChallenge { realm: "Fake".into(), nonce: "n0nce".into(), opaque: None, qop_auth: true, stale: false };
            let (Some(nc), Some(cnonce), Some(uri_p)) = (p.get("nc"), p.get("cnonce"), p.get("uri")) else { return false };
            let nc = u32::from_str_radix(nc, 16).unwrap_or(0);
            let expected = auth_params(&digest_header(LOGIN, &st.pass, method, uri.path(), &ch, nc, cnonce)[7..]);
            p.get("username").map(String::as_str) == Some(LOGIN) && uri_p == uri.path() && p.get("response") == expected.get("response")
        }
        _ => false,
    }
}

async fn handle(State(st): State<Shared>, method: Method, uri: Uri, headers: HeaderMap, body: String) -> Response {
    let mut st = st.lock().unwrap();
    let auth = headers.get("authorization").and_then(|v| v.to_str().ok()).map(str::to_string);
    let depth = headers.get("depth").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    st.requests.push((method.to_string(), uri.path().to_string(), depth.clone(), auth.is_some()));
    if st.down {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let path = uri.path().to_string();
    if path == "/.well-known/caldav" {
        let to = st.well_known_to.clone().unwrap_or_else(|| "/dav/".into());
        return (StatusCode::MOVED_PERMANENTLY, [("location", to)]).into_response();
    }
    if !authorized(&st, method.as_str(), &uri, auth.as_deref()) {
        let challenge = match st.mode {
            Mode::Basic => r#"Basic realm="Fake""#.to_string(),
            Mode::Digest => r#"Digest realm="Fake", qop="auth", nonce="n0nce", algorithm=MD5"#.to_string(),
        };
        return (StatusCode::UNAUTHORIZED, [("www-authenticate", challenge)]).into_response();
    }
    match (method.as_str(), path.as_str()) {
        ("PROPFIND", "/dav/") => ms(resp(
            "/dav/",
            "<d:resourcetype><d:collection/></d:resourcetype><d:current-user-principal><d:href>/principals/alex/</d:href></d:current-user-principal>",
        )),
        ("PROPFIND", "/principals/alex/") => {
            let home = st.home_href.clone().unwrap_or_else(|| "/calendars/alex/".into());
            ms(resp("/principals/alex/", &format!("<c:calendar-home-set><d:href>{home}</d:href></c:calendar-home-set>")))
        }
        ("PROPFIND", "/calendars/alex/") => {
            let mut out = resp("/calendars/alex/", "<d:resourcetype><d:collection/></d:resourcetype>");
            for (id, c) in &st.cals {
                let sync = if c.sync { format!("<d:sync-token>{}</d:sync-token>", token_url(st.token)) } else { String::new() };
                let color = c.color.as_ref().map(|c| format!("<a:calendar-color>{c}</a:calendar-color>")).unwrap_or_default();
                out.push_str(&resp(
                    &format!("/calendars/alex/{id}/"),
                    &format!(
                        r#"<d:resourcetype><d:collection/><c:calendar/></d:resourcetype><d:displayname>{}</d:displayname>{color}
<c:supported-calendar-component-set><c:comp name="{}"/></c:supported-calendar-component-set><cs:getctag>ctag-{}</cs:getctag>{sync}
<d:current-user-privilege-set><d:privilege><d:read/></d:privilege>{}</d:current-user-privilege-set>"#,
                        escape(&c.name),
                        c.comp,
                        c.ctag,
                        if c.writable { "<d:privilege><d:write/></d:privilege>" } else { "" }
                    ),
                ));
            }
            if let Some(f) = &st.foreign_href {
                out.push_str(&resp(f, "<d:resourcetype><d:collection/><c:calendar/></d:resourcetype><d:displayname>Elsewhere</d:displayname>"));
            }
            ms(out)
        }
        (m, p) if p.starts_with("/calendars/alex/") && p.trim_start_matches("/calendars/alex/").trim_end_matches('/').contains('/') => {
            let (id, name) = p.trim_start_matches("/calendars/alex/").split_once('/').unwrap();
            let (id, name) = (id.to_string(), name.to_string());
            let if_match = headers.get("if-match").and_then(|v| v.to_str().ok()).map(str::to_string);
            let if_none = headers.get("if-none-match").and_then(|v| v.to_str().ok()).map(str::to_string);
            if m == "PUT" || m == "DELETE" {
                st.writes.push((m.to_string(), name.clone(), if_match.clone(), if_none.clone()));
                if let Some(to) = st.redirect_writes.clone() {
                    return (StatusCode::TEMPORARY_REDIRECT, [("location", to)]).into_response();
                }
            }
            let (always_conflict, no_etag) = (st.always_conflict, st.no_etag_on_put);
            let Some(cal) = st.cals.get(&id) else { return StatusCode::NOT_FOUND.into_response() };
            let current = cal.objects.get(&name).map(|o| format!("\"{}\"", o.etag));
            if (m == "PUT" || m == "DELETE") && !cal.writable {
                return StatusCode::FORBIDDEN.into_response();
            }
            let precondition_ok = match (&if_match, &if_none) {
                (Some(e), _) => !always_conflict && current.as_deref() == Some(e.as_str()),
                (None, Some(_)) => current.is_none(),
                (None, None) => true,
            };
            match m {
                "GET" => match cal.objects.get(&name) {
                    Some(o) => (StatusCode::OK, [("etag", format!("\"{}\"", o.etag)), ("content-type", "text/calendar".into())], o.data.clone()).into_response(),
                    None => StatusCode::NOT_FOUND.into_response(),
                },
                "PUT" if !precondition_ok => StatusCode::PRECONDITION_FAILED.into_response(),
                "PUT" => {
                    let created = current.is_none();
                    st.put(&id, &name, &body);
                    let etag = format!("\"{}\"", st.cals[&id].objects[&name].etag);
                    let status = if created { StatusCode::CREATED } else { StatusCode::NO_CONTENT };
                    if no_etag { status.into_response() } else { (status, [("etag", etag)]).into_response() }
                }
                "DELETE" if current.is_none() => StatusCode::NOT_FOUND.into_response(),
                "DELETE" if !precondition_ok => StatusCode::PRECONDITION_FAILED.into_response(),
                "DELETE" => {
                    st.delete(&id, &name);
                    StatusCode::NO_CONTENT.into_response()
                }
                _ => StatusCode::METHOD_NOT_ALLOWED.into_response(),
            }
        }
        (m, p) if p.starts_with("/calendars/alex/") => {
            let id = p.trim_start_matches("/calendars/alex/").trim_end_matches('/').to_string();
            let token_now = st.token;
            let page = st.page;
            let forget_before = st.forget_before;
            let sync_broken = st.sync_broken;
            let Some(cal) = st.cals.get(&id) else { return StatusCode::NOT_FOUND.into_response() };
            let base = format!("/calendars/alex/{id}/");
            if m == "OPTIONS" {
                let dav = if st.auto_schedule { "1, 2, 3, calendar-access, calendar-auto-schedule" } else { "1, 2, 3, calendar-access" };
                return (StatusCode::OK, [("dav", dav)]).into_response();
            }
            if m == "PROPFIND" {
                let mut out = resp(&base, &format!("<d:resourcetype><d:collection/><c:calendar/></d:resourcetype><cs:getctag>ctag-{}</cs:getctag>", cal.ctag));
                if depth == "1" {
                    for (name, o) in &cal.objects {
                        out.push_str(&resp(&format!("{base}{name}"), &format!("<d:getetag>\"{}\"</d:getetag><d:resourcetype/>", o.etag)));
                    }
                }
                return ms(out);
            }
            if m == "REPORT" && body.contains("sync-collection") {
                if !cal.sync {
                    return StatusCode::FORBIDDEN.into_response();
                }
                if sync_broken {
                    return StatusCode::NOT_IMPLEMENTED.into_response();
                }
                let given = between(&body, "<d:sync-token>", "</d:sync-token>").unwrap_or("").to_string();
                let since = if given.is_empty() {
                    None
                } else {
                    match given.strip_prefix("http://fake.example/sync/").and_then(|n| n.parse::<u64>().ok()) {
                        Some(n) if n >= forget_before => Some(n),
                        _ => return (StatusCode::FORBIDDEN, "<d:error xmlns:d=\"DAV:\"><d:valid-sync-token/></d:error>").into_response(),
                    }
                };
                // (token, name), latest per name, in token order.
                let mut entries: Vec<(u64, String)> = match since {
                    None => cal.objects.iter().map(|(n, o)| (o.mod_tok, n.clone())).collect(),
                    Some(t) => {
                        let mut latest: BTreeMap<String, u64> = BTreeMap::new();
                        for (tok, n) in cal.log.iter().filter(|(tok, _)| *tok > t) {
                            latest.insert(n.clone(), *tok);
                        }
                        latest.into_iter().map(|(n, t)| (t, n)).collect()
                    }
                };
                entries.sort();
                let mut new_token = token_now;
                let mut truncated = false;
                if let Some(k) = page
                    && entries.len() > k
                {
                    entries.truncate(k);
                    new_token = entries.last().unwrap().0;
                    truncated = true;
                }
                let mut out = String::new();
                for (_, name) in &entries {
                    match cal.objects.get(name) {
                        Some(o) => out.push_str(&resp(&format!("{base}{name}"), &format!("<d:getetag>\"{}\"</d:getetag>", o.etag))),
                        None => out.push_str(&format!("<d:response><d:href>{base}{name}</d:href><d:status>HTTP/1.1 404 Not Found</d:status></d:response>")),
                    }
                }
                if truncated {
                    out.push_str(&format!("<d:response><d:href>{base}</d:href><d:status>HTTP/1.1 507 Insufficient Storage</d:status></d:response>"));
                }
                out.push_str(&format!("<d:sync-token>{}</d:sync-token>", token_url(new_token)));
                return ms(out);
            }
            if m == "REPORT" && body.contains("calendar-query") {
                // The members holding a VTODO (the only filter Rave sends).
                let mut out = String::new();
                for (name, o) in cal.objects.iter().filter(|(_, o)| o.data.contains("BEGIN:VTODO")) {
                    out.push_str(&resp(&format!("{base}{name}"), &format!("<d:getetag>\"{}\"</d:getetag>", o.etag)));
                }
                return ms(out);
            }
            if m == "REPORT" && body.contains("calendar-multiget") {
                let mut out = String::new();
                let mut asked = Vec::new();
                let mut rest = body.as_str();
                while let Some(h) = between(rest, "<d:href>", "</d:href>") {
                    let h = h.replace("&amp;", "&");
                    rest = &rest[rest.find("</d:href>").unwrap() + 9..];
                    let name = h.trim_start_matches(base.as_str()).to_string();
                    match cal.objects.get(&name) {
                        Some(o) => out.push_str(&resp(
                            &h,
                            &format!("<d:getetag>\"{}\"</d:getetag><c:calendar-data>{}</c:calendar-data>", o.etag, escape(&o.data)),
                        )),
                        None => out.push_str(&format!("<d:response><d:href>{h}</d:href><d:status>HTTP/1.1 404 Not Found</d:status></d:response>")),
                    }
                    asked.push(name);
                }
                st.multiget.extend(asked);
                return ms(out);
            }
            StatusCode::METHOD_NOT_ALLOWED.into_response()
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

pub(crate) async fn serve(fake: Fake) -> (String, Shared) {
    let shared: Shared = Arc::new(Mutex::new(fake));
    let app = axum::Router::new().fallback(handle).with_state(Arc::clone(&shared));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (format!("http://{addr}"), shared)
}

pub(crate) struct Fixture {
    pub(crate) _tmp: tempfile::TempDir,
    pub(crate) pool: Arc<db::pool::DbPoolManager>,
    pub(crate) svc: Arc<CalDavAccounts>,
}

pub(crate) fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_string_lossy().to_string();
    crate::auth::user_data::provision_user_data(&dir, USER).unwrap();
    let pool = Arc::new(db::pool::DbPoolManager::new(dir, 2, Duration::from_secs(600), 10));
    let http = CalendarHttp::new(PrivateHosts::parse("127.0.0.1/32").unwrap()).unwrap();
    let svc = Arc::new(CalDavAccounts::new(http, SecretBox::derive(&[5u8; 32], "calendar-source-secret", false), Arc::clone(&pool)));
    Fixture { _tmp: tmp, pool, svc }
}

impl Fixture {
    pub(crate) async fn add(&self, url: &str, password: &str) -> Result<i64, AddError> {
        let input = AddInput {
            url: url.into(),
            username: LOGIN.into(),
            password: password.into(),
            name: Some("Work server".into()),
            preset: Some("other".into()),
            refresh_minutes: None,
            calendars: true,
            contacts: false,
        };
        self.svc.add(USER, input).await
    }

    pub(crate) async fn sync(&self, id: i64) -> Result<(), String> {
        assert!(self.svc.claim(USER, id));
        let r = self.svc.sync_claimed(USER, id).await;
        self.svc.release(USER, id);
        r
    }

    pub(crate) async fn view(&self, id: i64) -> AccountView {
        db::pool::with_user_db(&self.pool, USER, move |c| get(c, id)).await.unwrap().unwrap()
    }

    async fn events(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> =
            db::pool::with_user_db(&self.pool, USER, |c| super::super::store::events_in_range(c, "2027-01-01T00:00:00", "2027-12-31T00:00:00"))
                .await
                .unwrap()
                .into_iter()
                .inspect(|e| assert_eq!(e.source, "caldav"))
                .map(|e| (e.start_time, e.title))
                .collect();
        out.sort();
        out
    }

    async fn column(&self, sql: &'static str, id: i64) -> Option<String> {
        db::pool::with_user_db(&self.pool, USER, move |c| c.query_row(sql, [id], |r| r.get(0)).map_err(|e| e.to_string())).await.unwrap()
    }
}

pub(crate) fn standard(mode: Mode, sync: bool) -> Fake {
    let mut f = Fake::new(mode);
    f.calendar("work", "Work", "VEVENT", sync);
    f.calendar("tasks", "Tasks", "VTODO", sync);
    f.put("work", "standup.ics", STANDUP);
    f.put("work", "lunch%40example.com.ics", &single("lunch@example.com", "20270303T120000Z", "Lunch"));
    f
}

const STANDUPS: [(&str, &str); 5] = [
    ("2027-03-01T08:00:00Z", "Standup"),
    ("2027-03-08T08:00:00Z", "Standup"),
    ("2027-03-22T09:30:00Z", "Standup (late)"),
    ("2027-03-29T07:00:00Z", "Standup"),
    ("2027-04-05T07:00:00Z", "Standup"),
];

fn pairs(v: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
    out.sort();
    out
}

#[tokio::test]
async fn discovery_and_sync_collection_follow_changes() {
    let (base, fake) = serve(standard(Mode::Basic, true)).await;
    let f = fixture();
    let id = f.add(&base, PASSWORD).await.unwrap();

    // Found through /.well-known/caldav → principal → home; the task list left out.
    let v = f.view(id).await;
    assert_eq!((v.name.as_str(), v.username.as_str(), v.host.as_str(), v.status.as_str()), ("Work server", LOGIN, "127.0.0.1", "pending"));
    assert_eq!(v.calendars.iter().map(|c| (c.name.as_str(), c.color.as_str(), c.can_write)).collect::<Vec<_>>(), [("Work", "red", true)]);
    // Plain http (a listed private host): nothing sent before the server asked; Basic learnt.
    assert_eq!(f.column("SELECT auth_scheme FROM cal_sources WHERE id = ?1", id).await.as_deref(), Some("basic"));
    assert!(!fake.lock().unwrap().requests[0].3, "no credentials before a challenge over http");

    f.sync(id).await.unwrap();
    let mut want = pairs(&STANDUPS);
    want.push(("2027-03-03T12:00:00Z".into(), "Lunch".into()));
    want.sort();
    assert_eq!(f.events().await, want);
    let v = f.view(id).await;
    assert_eq!((v.status.as_str(), v.calendars[0].events), ("ok", 6));
    assert!(v.next_sync_at > now() + 12 * 60, "next sync about 15 minutes away");
    // The calendar's own alarms remind nobody.
    let due = db::pool::with_user_db(&f.pool, USER, |c| {
        let t = chrono::DateTime::parse_from_rfc3339("2027-03-01T07:00:00Z").unwrap().timestamp();
        super::super::store::due_reminders(c, t, t + 2 * 3600)
    })
    .await
    .unwrap();
    assert!(due.is_empty());

    // Changes on the server: one edited, one deleted, one added.
    {
        let mut s = fake.lock().unwrap();
        s.put("work", "lunch%40example.com.ics", &single("lunch@example.com", "20270303T120000Z", "Team lunch"));
        s.delete("work", "standup.ics");
        s.put("work", "review.ics", &single("review@example.com", "20270310T140000Z", "Review"));
        s.multiget.clear();
    }
    f.sync(id).await.unwrap();
    assert_eq!(f.events().await, pairs(&[("2027-03-03T12:00:00Z", "Team lunch"), ("2027-03-10T14:00:00Z", "Review")]));
    let mut asked = fake.lock().unwrap().multiget.clone();
    asked.sort();
    assert_eq!(asked, ["lunch%40example.com.ics", "review.ics"], "only what changed is fetched");

    // Nothing changed: no bodies fetched.
    fake.lock().unwrap().multiget.clear();
    f.sync(id).await.unwrap();
    assert!(fake.lock().unwrap().multiget.is_empty());

    // The server forgot the token (and an object went meanwhile): from the start.
    {
        let mut s = fake.lock().unwrap();
        s.delete("work", "review.ics");
        s.forget_before = s.token + 1;
        for c in s.cals.values_mut() {
            c.log.clear();
        }
    }
    f.sync(id).await.unwrap();
    assert_eq!(f.events().await, pairs(&[("2027-03-03T12:00:00Z", "Team lunch")]));

    // Hidden: not synced any more; removed: everything gone, nothing asked of the server.
    let cal = f.view(id).await.calendars[0].id;
    db::pool::with_user_db(&f.pool, USER, move |c| update_calendar(c, id, cal, &CalendarChanges { visible: Some(false), ..Default::default() }))
        .await
        .unwrap();
    let before = fake.lock().unwrap().requests.len();
    f.sync(id).await.unwrap();
    assert!(
        fake.lock().unwrap().requests[before..].iter().all(|(m, p, _, _)| m == "PROPFIND" && p == "/calendars/alex/"),
        "only the listing"
    );
    assert!(db::pool::with_user_db(&f.pool, USER, move |c| delete(c, id)).await.unwrap());
    assert!(f.events().await.is_empty());
    let objects: i64 = db::pool::with_user_db(&f.pool, USER, |c| c.query_row("SELECT COUNT(*) FROM cal_objects", [], |r| r.get(0)).map_err(|e| e.to_string()))
        .await
        .unwrap();
    assert_eq!(objects, 0);
}

#[tokio::test]
async fn a_truncated_sync_collection_is_continued() {
    let mut fake = standard(Mode::Basic, true);
    fake.page = Some(1);
    let (base, fake) = serve(fake).await;
    let f = fixture();
    let id = f.add(&format!("{base}/dav/"), PASSWORD).await.unwrap();
    f.sync(id).await.unwrap();
    assert_eq!(f.events().await.len(), 6);
    let reports = fake.lock().unwrap().requests.iter().filter(|(m, _, _, a)| m == "REPORT" && *a).count();
    assert!(reports >= 3, "two sync rounds and a multiget: {reports}");
}

#[tokio::test]
async fn without_sync_collection_ctag_and_etags_are_compared() {
    let (base, fake) = serve(standard(Mode::Basic, false)).await;
    let f = fixture();
    let id = f.add(&base, PASSWORD).await.unwrap();
    f.sync(id).await.unwrap();
    assert_eq!(f.events().await.len(), 6);
    let listings = |s: &Fake| s.requests.iter().filter(|(m, p, d, a)| m == "PROPFIND" && p == "/calendars/alex/work/" && d == "1" && *a).count();
    assert_eq!(listings(&fake.lock().unwrap()), 1);

    // Same ctag: the calendar is not listed again.
    f.sync(id).await.unwrap();
    assert_eq!(listings(&fake.lock().unwrap()), 1);

    // Changed: listed, and only the changed body fetched; the deleted one gone.
    {
        let mut s = fake.lock().unwrap();
        s.put("work", "lunch%40example.com.ics", &single("lunch@example.com", "20270304T120000Z", "Lunch moved"));
        s.delete("work", "standup.ics");
        s.multiget.clear();
    }
    f.sync(id).await.unwrap();
    assert_eq!(listings(&fake.lock().unwrap()), 2);
    assert_eq!(fake.lock().unwrap().multiget, ["lunch%40example.com.ics"]);
    assert_eq!(f.events().await, pairs(&[("2027-03-04T12:00:00Z", "Lunch moved")]));
}

#[tokio::test]
async fn a_refused_first_sync_report_falls_back_to_etags() {
    let mut fake = standard(Mode::Basic, true);
    fake.sync_broken = true;
    let (base, _fake) = serve(fake).await;
    let f = fixture();
    let id = f.add(&base, PASSWORD).await.unwrap();
    f.sync(id).await.unwrap();
    assert_eq!(f.events().await.len(), 6);
}

#[tokio::test]
async fn digest_is_used_when_asked_and_a_refused_password_stops_the_account() {
    let (base, fake) = serve(standard(Mode::Digest, true)).await;
    let f = fixture();
    assert_eq!(f.add(&base, "wrong").await.unwrap_err(), AddError::Discovery(FetchFail::new(codes::AUTH)));
    let id = f.add(&base, PASSWORD).await.unwrap();
    assert_eq!(f.column("SELECT auth_scheme FROM cal_sources WHERE id = ?1", id).await.as_deref(), Some("digest"));
    f.sync(id).await.unwrap();
    assert_eq!(f.events().await.len(), 6);

    // The password is changed on the server: stopped until a new one is entered.
    fake.lock().unwrap().pass = "rotated".into();
    assert!(f.sync(id).await.is_err());
    let v = f.view(id).await;
    assert_eq!((v.status.as_str(), v.error.as_deref()), ("needs_auth", Some(codes::AUTH)));
    assert!(v.next_sync_at > now() + 365 * 24 * 3600);
    assert_eq!(f.events().await.len(), 6, "the last copy stays");
    // Changing other settings does not start it again.
    db::pool::with_user_db(&f.pool, USER, move |c| update(c, id, &AccountChanges { refresh_minutes: Some(30), ..Default::default() })).await.unwrap();
    assert!(f.view(id).await.next_sync_at > now() + 365 * 24 * 3600);

    let sealed = f.svc.seal_password(USER, id, "rotated");
    db::pool::with_user_db(&f.pool, USER, move |c| set_credentials(c, id, LOGIN, &sealed)).await.unwrap();
    assert_eq!(f.view(id).await.next_sync_at, 0);
    f.sync(id).await.unwrap();
    assert_eq!(f.view(id).await.status, "ok");
}

#[tokio::test]
async fn credentials_never_reach_another_origin() {
    let (other, other_fake) = serve(standard(Mode::Basic, true)).await;
    let f = fixture();

    // /.well-known/caldav points at another server: refused, nothing sent there.
    let mut fake = standard(Mode::Basic, true);
    fake.well_known_to = Some(format!("{other}/dav/"));
    let (base, _a) = serve(fake).await;
    assert_eq!(f.add(&base, PASSWORD).await.unwrap_err(), AddError::Discovery(FetchFail::new(codes::CROSS_ORIGIN)));

    // A home set on another server: refused.
    let mut fake = standard(Mode::Basic, true);
    fake.home_href = Some(format!("{other}/calendars/alex/"));
    let (base, _b) = serve(fake).await;
    assert_eq!(f.add(&format!("{base}/dav/"), PASSWORD).await.unwrap_err(), AddError::Discovery(FetchFail::new(codes::CROSS_ORIGIN)));

    // A calendar listed on another server: left out.
    let mut fake = standard(Mode::Basic, true);
    fake.foreign_href = Some(format!("{other}/calendars/alex/work/"));
    let (base, _c) = serve(fake).await;
    let id = f.add(&format!("{base}/dav/"), PASSWORD).await.unwrap();
    assert_eq!(f.view(id).await.calendars.len(), 1);
    f.sync(id).await.unwrap();

    assert!(other_fake.lock().unwrap().requests.is_empty(), "the other server was never contacted");
}

#[tokio::test]
async fn hosts_outside_the_allowlist_are_refused_before_any_request() {
    let (base, fake) = serve(standard(Mode::Basic, true)).await;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_string_lossy().to_string();
    crate::auth::user_data::provision_user_data(&dir, USER).unwrap();
    let pool = Arc::new(db::pool::DbPoolManager::new(dir, 2, Duration::from_secs(600), 10));
    let svc = Arc::new(CalDavAccounts::new(CalendarHttp::new(PrivateHosts::default()).unwrap(), SecretBox::derive(&[5u8; 32], "x", false), pool));
    let input = AddInput { url: base, username: LOGIN.into(), password: PASSWORD.into(), name: None, preset: None, refresh_minutes: None, calendars: true, contacts: false };
    assert_eq!(svc.add(USER, input).await.unwrap_err(), AddError::Discovery(FetchFail::new(codes::REFUSED)));
    assert!(fake.lock().unwrap().requests.is_empty());
}

#[test]
fn credentials_are_checked() {
    assert!(check_credentials("alex@example.com", "pw").is_ok());
    assert_eq!(check_credentials(" ", "pw"), Err("username"));
    assert_eq!(check_credentials("alex", ""), Err("password"));
    assert_eq!(check_credentials("alex", "a\r\nb"), Err("password"));
    assert_eq!(check_refresh(Some(5)), Err("refresh_minutes"));
    assert!(check_refresh(Some(15)).is_ok());
}

// ---------------------------------------------------------------------------
// Writing (calendar::caldav_accounts::edit)
// ---------------------------------------------------------------------------

use super::edit::{EditError, EventInput};
use crate::db::calendar::CalendarEvent;
use crate::db::calendar_series::Scope;

/// A meeting the user organizes, with what Rave does not model: X-
/// properties, an attendee's answer, an alarm, a folded line, a task.
const MEETING: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Other//EN\r\nX-WR-CALNAME:Ignored\r\n\
BEGIN:VEVENT\r\nUID:meeting@example.com\r\nDTSTAMP:20270101T000000Z\r\nDTSTART:20270305T100000Z\r\nDTEND:20270305T110000Z\r\n\
SUMMARY:Review\r\nSEQUENCE:2\r\nX-APPLE-TRAVEL-ADVISORY-BEHAVIOR:AUTOMATIC\r\nORGANIZER;CN=Alex:mailto:alex@example.com\r\n\
ATTENDEE;CN=Sam;PARTSTAT=ACCEPTED:mailto:sam@example.com\r\n\
X-LONG:a long custom value that the server folded somewhere along its way so t\r\n hat it spans two lines\r\n\
BEGIN:VALARM\r\nACTION:AUDIO\r\nTRIGGER:-PT10M\r\nX-WR-ALARMUID:alarm-1\r\nEND:VALARM\r\nEND:VEVENT\r\n\
BEGIN:VTODO\r\nUID:todo@example.com\r\nSUMMARY:Another component\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";

/// Someone else's meeting the user is invited to.
const INVITED: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Other//EN\r\nBEGIN:VEVENT\r\nUID:invited@example.org\r\n\
DTSTAMP:20270101T000000Z\r\nDTSTART:20270306T100000Z\r\nDTEND:20270306T110000Z\r\nSUMMARY:Their meeting\r\n\
ORGANIZER;CN=Olle:mailto:olle@example.org\r\nATTENDEE;PARTSTAT=ACCEPTED:mailto:olle@example.org\r\n\
ATTENDEE;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:alex@example.com\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

const STOCKHOLM: chrono_tz::Tz = chrono_tz::Europe::Stockholm;

fn me() -> Vec<String> {
    vec![LOGIN.to_string()]
}

fn input_from(e: &CalendarEvent) -> EventInput {
    EventInput {
        title: e.title.clone(),
        description: e.description.clone(),
        location: e.location.clone(),
        start: e.start_time.clone(),
        end: e.end_time.clone(),
        all_day: e.all_day,
        zone: STOCKHOLM,
        meeting_url: None,
        attendees: serde_json::from_str(&e.attendees).unwrap_or_default(),
        rule: None,
        reminder_minutes: None,
    }
}

/// Without DTSTAMP and LAST-MODIFIED (the time of the change).
fn stamped_out(s: &str) -> String {
    s.split("\r\n").filter(|l| !l.starts_with("DTSTAMP:") && !l.starts_with("LAST-MODIFIED:")).collect::<Vec<_>>().join("\r\n")
}

fn object(fake: &Shared, cal: &str, name: &str) -> Option<String> {
    fake.lock().unwrap().cals[cal].objects.get(name).map(|o| o.data.clone())
}

fn names(fake: &Shared, cal: &str) -> Vec<String> {
    fake.lock().unwrap().cals[cal].objects.keys().cloned().collect()
}

impl Fixture {
    async fn list(&self) -> Vec<CalendarEvent> {
        db::pool::with_user_db(&self.pool, USER, |c| super::super::store::events_in_range(c, "2027-01-01T00:00:00", "2027-12-31T00:00:00"))
            .await
            .unwrap()
    }

    async fn at(&self, start: &str) -> CalendarEvent {
        self.list().await.into_iter().find(|e| e.start_time == start).unwrap_or_else(|| panic!("no event at {start}"))
    }

    async fn update(&self, e: &CalendarEvent, input: &EventInput, scope: Scope) -> Result<Option<String>, EditError> {
        self.svc.update_event(USER, &e.id, input, scope, &me()).await
    }
}

/// A server with the standard calendar and the meeting, synced.
async fn writable_setup(fake: Fake) -> (Shared, Fixture, i64) {
    let mut fake = fake;
    fake.put("work", "meeting.ics", MEETING);
    let (base, fake) = serve(fake).await;
    let f = fixture();
    let id = f.add(&base, PASSWORD).await.unwrap();
    f.sync(id).await.unwrap();
    (fake, f, id)
}

#[tokio::test]
async fn events_are_created_changed_and_deleted_with_etags() {
    let (fake, f, id) = writable_setup(standard(Mode::Basic, true)).await;
    let cal = f.view(id).await.calendars[0].id;

    // New: a uuid href, If-None-Match, our PRODID, the zone with a VTIMEZONE.
    let input = EventInput {
        title: "Dentist, again".into(),
        description: "Bring the card".into(),
        location: "Clinic".into(),
        start: "2027-03-10T14:00:00".into(),
        end: "2027-03-10T15:00:00".into(),
        all_day: false,
        zone: STOCKHOLM,
        meeting_url: Some("https://meet.example.com/x".into()),
        attendees: vec![],
        rule: None,
        reminder_minutes: Some(15),
    };
    let new_id = f.svc.create_event(USER, cal, &input, &me()).await.unwrap().unwrap();
    let (method, name, if_match, if_none) = fake.lock().unwrap().writes.last().cloned().unwrap();
    assert_eq!((method.as_str(), if_match, if_none.as_deref()), ("PUT", None, Some("*")));
    assert!(name.ends_with(".ics") && name.len() == 36 + 4, "{name}");
    let body = object(&fake, "work", &name).unwrap();
    for want in [
        "PRODID:-//Rave//EN\r\n",
        "BEGIN:VTIMEZONE\r\nTZID:Europe/Stockholm\r\n",
        "DTSTART;TZID=Europe/Stockholm:20270310T140000\r\n",
        "DTEND;TZID=Europe/Stockholm:20270310T150000\r\n",
        "SUMMARY:Dentist\\, again\r\n",
        "URL:https://meet.example.com/x\r\n",
        "TRIGGER:-PT15M\r\n",
        "SEQUENCE:0\r\n",
    ] {
        assert!(body.contains(want), "{want} missing in {body}");
    }
    assert!(body.contains(&format!("UID:{}@example.com", name.trim_end_matches(".ics"))));
    let created = f.at("2027-03-10T13:00:00Z").await;
    assert_eq!((created.id.as_str(), created.title.as_str(), created.source.as_str()), (new_id.as_str(), "Dentist, again", "caldav"));

    // Changed: If-Match the stored etag; only the title, SEQUENCE, DTSTAMP
    // and LAST-MODIFIED differ, the rest byte for byte.
    let review = f.at("2027-03-05T10:00:00Z").await;
    let mut input = input_from(&review);
    input.title = "Review v2".into();
    f.update(&review, &input, Scope::This).await.unwrap();
    let (method, name, if_match, _) = fake.lock().unwrap().writes.last().cloned().unwrap();
    assert_eq!((method.as_str(), name.as_str(), if_match.as_deref()), ("PUT", "meeting.ics", Some("\"1\"")));
    let body = object(&fake, "work", "meeting.ics").unwrap();
    assert_eq!(stamped_out(&body), stamped_out(&MEETING.replace("SUMMARY:Review\r\n", "SUMMARY:Review v2\r\n").replace("SEQUENCE:2", "SEQUENCE:3")));
    assert!(body.contains("LAST-MODIFIED:") && !body.contains("DTSTAMP:20270101T000000Z"));
    assert_eq!(f.at("2027-03-05T10:00:00Z").await.title, "Review v2");
    // Stored with the server's new etag: the next sync fetches nothing.
    fake.lock().unwrap().multiget.clear();
    f.sync(id).await.unwrap();
    assert!(fake.lock().unwrap().multiget.is_empty());

    // Nothing changed: nothing written.
    let before = fake.lock().unwrap().writes.len();
    let review = f.at("2027-03-05T10:00:00Z").await;
    f.update(&review, &input_from(&review), Scope::This).await.unwrap();
    assert_eq!(fake.lock().unwrap().writes.len(), before);

    // Deleted: If-Match, gone on the server and here.
    let created = f.at("2027-03-10T13:00:00Z").await;
    f.svc.delete_event(USER, &created.id, Scope::This, &me()).await.unwrap();
    let (method, _, if_match, _) = fake.lock().unwrap().writes.last().cloned().unwrap();
    assert_eq!((method.as_str(), if_match.as_deref()), ("DELETE", Some("\"1\"")));
    assert!(!names(&fake, "work").iter().any(|n| n.len() == 40));
    assert!(!f.list().await.iter().any(|e| e.title == "Dentist, again"));
}

#[tokio::test]
async fn guests_are_written_and_the_server_says_whether_it_invites_them() {
    let (fake, f, id) = writable_setup(standard(Mode::Basic, true)).await;
    let cal = f.view(id).await.calendars[0].id;
    // Without calendar-auto-schedule the server sends nothing (nor does Rave).
    assert!(!f.svc.schedules(USER, cal).await.unwrap());
    let input = EventInput {
        title: "Planning".into(),
        description: String::new(),
        location: String::new(),
        start: "2027-03-11T09:00:00".into(),
        end: "2027-03-11T10:00:00".into(),
        all_day: false,
        zone: STOCKHOLM,
        meeting_url: None,
        attendees: vec!["bob@example.com".into()],
        rule: None,
        reminder_minutes: None,
    };
    f.svc.create_event(USER, cal, &input, &me()).await.unwrap();
    let (_, name, _, _) = fake.lock().unwrap().writes.last().cloned().unwrap();
    let body = object(&fake, "work", &name).unwrap();
    assert!(body.contains("ORGANIZER:mailto:alex@example.com\r\nATTENDEE;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:bob@example.com\r\n"), "{body}");
    fake.lock().unwrap().auto_schedule = true;
    assert!(f.svc.schedules(USER, cal).await.unwrap(), "the server invites the guests");
    // A calendar of no CalDAV account: not found.
    assert!(matches!(f.svc.schedules(USER, cal + 100).await, Err(EditError::NotFound)));
}

#[tokio::test]
async fn a_conflict_refetches_and_applies_the_change_again_once() {
    let (fake, f, _) = writable_setup(standard(Mode::Basic, true)).await;
    let review = f.at("2027-03-05T10:00:00Z").await;
    // Changed elsewhere meanwhile.
    fake.lock().unwrap().put("work", "meeting.ics", &MEETING.replace("SUMMARY:Review\r\n", "SUMMARY:Review\r\nDESCRIPTION:Agenda from elsewhere\r\n"));
    let mut input = input_from(&review);
    input.location = "Room 2".into();
    f.update(&review, &input, Scope::This).await.unwrap();
    let puts: Vec<_> = fake.lock().unwrap().writes.iter().map(|w| w.2.clone()).collect();
    assert_eq!(puts, [Some("\"1\"".to_string()), Some("\"2\"".to_string())], "412 with the old etag, then the fetched one");
    let body = object(&fake, "work", "meeting.ics").unwrap();
    assert!(body.contains("DESCRIPTION:Agenda from elsewhere\r\n") && body.contains("LOCATION:Room 2\r\n"), "{body}");

    // Refused again and again: a conflict, and the server's copy shown.
    {
        let mut s = fake.lock().unwrap();
        s.put("work", "meeting.ics", &MEETING.replace("SUMMARY:Review", "SUMMARY:Renamed elsewhere"));
        s.always_conflict = true;
    }
    let review = f.at("2027-03-05T10:00:00Z").await;
    let mut input = input_from(&review);
    input.title = "Mine".into();
    assert_eq!(f.update(&review, &input, Scope::This).await.unwrap_err(), EditError::Conflict);
    assert_eq!(f.at("2027-03-05T10:00:00Z").await.title, "Renamed elsewhere");
}

#[tokio::test]
async fn writes_are_never_redirected_and_a_missing_etag_is_fetched() {
    let (other, other_fake) = serve(standard(Mode::Basic, true)).await;
    let mut fake = standard(Mode::Basic, true);
    fake.redirect_writes = Some(format!("{other}/calendars/alex/work/meeting.ics"));
    let (fake, f, _) = writable_setup(fake).await;
    let review = f.at("2027-03-05T10:00:00Z").await;
    let mut input = input_from(&review);
    input.title = "Elsewhere?".into();
    match f.update(&review, &input, Scope::This).await.unwrap_err() {
        EditError::Server(fail) => assert_eq!(fail.code, codes::REDIRECTS),
        other => panic!("{other:?}"),
    }
    assert_eq!(fake.lock().unwrap().writes.len(), 1);
    assert!(other_fake.lock().unwrap().requests.is_empty(), "the redirect target was never contacted");

    // A PUT answered without an ETag: the object is fetched for it.
    {
        let mut s = fake.lock().unwrap();
        s.redirect_writes = None;
        s.no_etag_on_put = true;
    }
    f.update(&review, &input, Scope::This).await.unwrap();
    {
        let s = fake.lock().unwrap();
        let last_put = s.requests.iter().rposition(|r| r.0 == "PUT").unwrap();
        assert!(s.requests[last_put..].iter().any(|r| r.0 == "GET" && r.1.ends_with("/meeting.ics")));
    }
    let etag = f.column("SELECT etag FROM cal_objects WHERE href LIKE '%meeting.ics' AND ?1 = ?1", 0).await;
    assert_eq!(etag.as_deref(), Some("\"2\""));
}

#[tokio::test]
async fn one_occurrence_is_an_override_and_its_deletion_an_exdate() {
    let (fake, f, _) = writable_setup(standard(Mode::Basic, true)).await;
    // 8 March: an override in the same object; the master as it was.
    let second = f.at("2027-03-08T08:00:00Z").await;
    assert!(second.series_id.is_some() && second.recurrence_rule.as_deref() == Some("FREQ=WEEKLY;COUNT=6"));
    let mut input = input_from(&second);
    input.title = "Standup (demo)".into();
    f.update(&second, &input, Scope::This).await.unwrap();
    let body = object(&fake, "work", "standup.ics").unwrap();
    let master_end = STANDUP.find("END:VEVENT\r\n").unwrap() + 12;
    assert_eq!(&body[..master_end], &STANDUP[..master_end], "the master is untouched");
    assert!(body.contains("RECURRENCE-ID;TZID=Europe/Stockholm:20270308T090000\r\n"), "{body}");
    assert!(body.contains("SUMMARY:Standup (demo)\r\n"));
    assert_eq!(f.at("2027-03-08T08:00:00Z").await.title, "Standup (demo)");
    assert_eq!(f.at("2027-03-01T08:00:00Z").await.title, "Standup");

    // 29 March deleted: an EXDATE, never the object.
    let fourth = f.at("2027-03-29T07:00:00Z").await;
    f.svc.delete_event(USER, &fourth.id, Scope::This, &me()).await.unwrap();
    assert_eq!(fake.lock().unwrap().writes.last().unwrap().0, "PUT");
    let body = object(&fake, "work", "standup.ics").unwrap();
    assert!(body.contains("EXDATE;TZID=Europe/Stockholm:20270329T090000\r\n"), "{body}");
    assert!(!f.list().await.iter().any(|e| e.start_time == "2027-03-29T07:00:00Z"));

    // The moved 22 March deleted: its override goes too.
    let late = f.at("2027-03-22T09:30:00Z").await;
    f.svc.delete_event(USER, &late.id, Scope::This, &me()).await.unwrap();
    let body = object(&fake, "work", "standup.ics").unwrap();
    assert!(!body.contains("Standup (late)") && body.contains("EXDATE;TZID=Europe/Stockholm:20270322T090000\r\n"), "{body}");
    let mut left: Vec<(String, String)> = f.list().await.into_iter().filter(|e| e.title.starts_with("Standup")).map(|e| (e.start_time, e.title)).collect();
    left.sort();
    assert_eq!(left, pairs(&[("2027-03-01T08:00:00Z", "Standup"), ("2027-03-08T08:00:00Z", "Standup (demo)"), ("2027-04-05T07:00:00Z", "Standup")]));
}

#[tokio::test]
async fn this_and_following_splits_the_series() {
    let (fake, f, _) = writable_setup(standard(Mode::Basic, true)).await;
    let fourth = f.at("2027-03-29T07:00:00Z").await;
    let mut input = input_from(&fourth);
    input.title = "Standup v2".into();
    f.update(&fourth, &input, Scope::Following).await.unwrap();
    let writes = fake.lock().unwrap().writes.clone();
    assert_eq!(writes.iter().map(|w| (w.0.as_str(), w.3.is_some())).collect::<Vec<_>>(), [("PUT", true), ("PUT", false)], "new object first");
    let old = object(&fake, "work", "standup.ics").unwrap();
    // COUNT becomes UNTIL a second before 29 March 09:00 CEST.
    assert!(old.contains("RRULE:FREQ=WEEKLY;UNTIL=20270329T065959Z\r\n"), "{old}");
    let new_name = names(&fake, "work").into_iter().find(|n| n.len() == 40).unwrap();
    let new = object(&fake, "work", &new_name).unwrap();
    assert!(!new.contains("UID:standup@example.com") && new.contains("RRULE:FREQ=WEEKLY;COUNT=2\r\n"), "{new}");
    assert!(new.contains("DTSTART;TZID=Europe/Stockholm:20270329T090000\r\n") && new.contains("SUMMARY:Standup v2\r\n"));
    let mut got: Vec<(String, String)> = f.list().await.into_iter().filter(|e| e.title.starts_with("Standup")).map(|e| (e.start_time, e.title)).collect();
    got.sort();
    assert_eq!(
        got,
        pairs(&[
            ("2027-03-01T08:00:00Z", "Standup"),
            ("2027-03-08T08:00:00Z", "Standup"),
            ("2027-03-22T09:30:00Z", "Standup (late)"),
            ("2027-03-29T07:00:00Z", "Standup v2"),
            ("2027-04-05T07:00:00Z", "Standup v2"),
        ])
    );

    // Deleting this and the following of the new series' second: it ends before.
    let last = f.at("2027-04-05T07:00:00Z").await;
    f.svc.delete_event(USER, &last.id, Scope::Following, &me()).await.unwrap();
    let new = object(&fake, "work", &new_name).unwrap();
    assert!(new.contains("RRULE:FREQ=WEEKLY;UNTIL=20270405T065959Z\r\n"), "{new}");
    assert!(!f.list().await.iter().any(|e| e.start_time == "2027-04-05T07:00:00Z"));
}

#[tokio::test]
async fn all_occurrences_move_on_the_series_wall_clock_across_daylight_saving() {
    let (fake, f, _) = writable_setup(standard(Mode::Basic, true)).await;
    // 29 March (summer time) moved from 09:00 to 10:00: the whole series is at 10:00.
    let fourth = f.at("2027-03-29T07:00:00Z").await;
    let mut input = input_from(&fourth);
    input.start = "2027-03-29T10:00:00".into();
    input.end = "2027-03-29T10:15:00".into();
    f.update(&fourth, &input, Scope::All).await.unwrap();
    let body = object(&fake, "work", "standup.ics").unwrap();
    assert!(body.contains("DTSTART;TZID=Europe/Stockholm:20270301T100000\r\n"), "{body}");
    assert!(body.contains("EXDATE;TZID=Europe/Stockholm:20270315T100000\r\n"), "the excluded day moves too: {body}");
    assert!(body.contains("RECURRENCE-ID;TZID=Europe/Stockholm:20270322T100000\r\n"), "the override follows: {body}");
    assert!(body.contains("DTSTART;TZID=Europe/Stockholm:20270322T103000\r\n"), "a moved occurrence stays where it was moved");
    let mut got: Vec<(String, String)> = f.list().await.into_iter().filter(|e| e.title.starts_with("Standup")).map(|e| (e.start_time, e.title)).collect();
    got.sort();
    assert_eq!(
        got,
        pairs(&[
            ("2027-03-01T09:00:00Z", "Standup"),
            ("2027-03-08T09:00:00Z", "Standup"),
            ("2027-03-22T09:30:00Z", "Standup (late)"),
            ("2027-03-29T08:00:00Z", "Standup"),
            ("2027-04-05T08:00:00Z", "Standup"),
        ])
    );

    // A new rule for all: the old exceptions go, UNTIL fitted to the zone.
    let first = f.at("2027-03-01T09:00:00Z").await;
    let mut input = input_from(&first);
    input.rule = Some(crate::db::calendar_series::validate_rule("FREQ=WEEKLY;UNTIL=20270315").unwrap());
    f.update(&first, &input, Scope::All).await.unwrap();
    let body = object(&fake, "work", "standup.ics").unwrap();
    assert!(body.contains("RRULE:FREQ=WEEKLY;UNTIL=20270315T225959Z\r\n"), "{body}");
    assert!(!body.contains("EXDATE") && !body.contains("RECURRENCE-ID"), "{body}");
    assert_eq!(f.list().await.iter().filter(|e| e.title == "Standup").count(), 3);
}

#[tokio::test]
async fn read_only_calendars_subscriptions_and_others_meetings_are_refused() {
    let mut fake = standard(Mode::Basic, true);
    fake.calendar("shared", "Shared", "VEVENT", true);
    fake.cals.get_mut("shared").unwrap().writable = false;
    fake.put("shared", "x.ics", &single("x@example.com", "20270307T100000Z", "Not mine"));
    fake.put("work", "invited.ics", INVITED);
    let (fake, f, id) = writable_setup(fake).await;

    let ro = f.at("2027-03-07T10:00:00Z").await;
    assert_eq!(ro.source, "caldav-readonly");
    let mut input = input_from(&ro);
    input.title = "Mine now".into();
    assert_eq!(f.update(&ro, &input, Scope::This).await.unwrap_err(), EditError::ReadOnly);
    assert_eq!(f.svc.delete_event(USER, &ro.id, Scope::This, &me()).await.unwrap_err(), EditError::ReadOnly);
    let shared = f.view(id).await.calendars.iter().find(|c| c.name == "Shared").unwrap().id;
    assert_eq!(f.svc.create_event(USER, shared, &input, &me()).await.unwrap_err(), EditError::ReadOnly);

    // A subscribed feed's event: read-only, nothing sent anywhere.
    db::pool::with_user_db(&f.pool, USER, |c| {
        c.execute_batch(
            "INSERT INTO cal_sources (id, kind, name, url_enc) VALUES (90, 'ics', 'Feed', x'00');
             INSERT INTO cal_calendars (id, source_id, name) VALUES (90, 90, 'Feed');
             INSERT INTO cal_events (calendar_id, event_id, summary, start_time, end_time) VALUES (90, 'k1', 'Match', '2027-03-09T18:00:00Z', '2027-03-09T20:00:00Z');",
        )
        .map_err(|e| e.to_string())
    })
    .await
    .unwrap();
    let feed = f.at("2027-03-09T18:00:00Z").await;
    assert_eq!(feed.source, "subscription");
    assert_eq!(f.update(&feed, &input, Scope::This).await.unwrap_err(), EditError::ReadOnly);
    assert_eq!(f.svc.create_event(USER, 90, &input, &me()).await.unwrap_err(), EditError::NotFound);

    // Someone else's meeting: not changed by a guest.
    let theirs = f.at("2027-03-06T10:00:00Z").await;
    let mut input = input_from(&theirs);
    input.title = "Renamed by a guest".into();
    assert_eq!(f.update(&theirs, &input, Scope::This).await.unwrap_err(), EditError::NotOrganizer);
    assert!(fake.lock().unwrap().writes.is_empty(), "nothing was written");
}

#[tokio::test]
async fn answering_an_invitation_sets_the_users_partstat() {
    let mut fake = standard(Mode::Basic, true);
    fake.put("work", "invited.ics", INVITED);
    let (fake, f, _) = writable_setup(fake).await;
    let theirs = f.at("2027-03-06T10:00:00Z").await;
    // Someone else's meeting: shown without editing, with the user's answer.
    let state = |id: String| {
        let me = me();
        db::pool::with_user_db(&f.pool, USER, move |c| edit::viewer_state(c, &id, &me))
    };
    assert_eq!(state(theirs.id.clone()).await.unwrap(), Some((true, Some("needsAction".to_string()))));
    let done = f.svc.respond(USER, &theirs.id, "ACCEPTED", &me()).await.unwrap();
    let theirs = f.at("2027-03-06T10:00:00Z").await;
    assert_eq!(state(theirs.id.clone()).await.unwrap(), Some((true, Some("accepted".to_string()))));
    assert!(!done.scheduled, "no calendar-auto-schedule: the caller mails the reply");
    assert_eq!(done.attendee, LOGIN);
    let body = object(&fake, "work", "invited.ics").unwrap();
    assert!(body.contains("ATTENDEE;PARTSTAT=ACCEPTED;RSVP=TRUE:mailto:alex@example.com\r\n"), "{body}");
    assert!(body.contains("ATTENDEE;PARTSTAT=ACCEPTED:mailto:olle@example.org\r\n") && !body.contains("SEQUENCE"), "{body}");
    assert_eq!(done.ics, body);

    fake.lock().unwrap().auto_schedule = true;
    let theirs = f.at("2027-03-06T10:00:00Z").await;
    let done = f.svc.respond(USER, &theirs.id, "DECLINED", &me()).await.unwrap();
    assert!(done.scheduled, "the server tells the organizer");
    assert!(object(&fake, "work", "invited.ics").unwrap().contains("PARTSTAT=DECLINED;RSVP=TRUE:mailto:alex@example.com"));
}

#[tokio::test]
async fn a_calendar_server_sending_too_much_is_stopped_while_reading() {
    // 120 events of 600 kB each: the fetch stops past the budget (the
    // source limit and a tenth) instead of holding all 72 MB.
    let mut fake = standard(Mode::Basic, true);
    let pad = "x".repeat(600_000);
    for i in 0..120 {
        let ev = format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:e{i}@example.com\r\nDTSTART:20270303T120000Z\r\nSUMMARY:E{i}\r\nX-PAD:{pad}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
        );
        fake.put("work", &format!("e{i:03}.ics"), &ev);
    }
    let (base, fake) = serve(fake).await;
    let f = fixture();
    let id = f.add(&base, PASSWORD).await.unwrap();
    let _ = f.sync(id).await;
    let v = f.view(id).await;
    assert_eq!(v.error.as_deref(), Some(codes::TOO_LARGE), "{:?}", v.status);
    let asked = fake.lock().unwrap().multiget.clone();
    assert!(!asked.iter().any(|h| h.ends_with("e119.ics")), "the last ones were never fetched: {} asked", asked.len());
}
