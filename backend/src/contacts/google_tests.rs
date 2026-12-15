//! Google Contacts against an in-process mock of the People API v1: the
//! scope, full and incremental listings, writes with etags, photos, the
//! takeover of contacts of Rave's own, detaching and the limits.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{Path as AxPath, Query as AxQuery, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Json;

use super::*;
use crate::db::contacts::Entry;

const USER: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const ALL_SCOPES: &str = "openid email https://www.googleapis.com/auth/calendar https://www.googleapis.com/auth/contacts";
const PHOTO_URL: &str = "https://lh3.googleusercontent.com/cm/anna=s100";
/// The first bytes of a PNG: an image Rave shows.
const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R'];

#[derive(Default)]
struct Mock {
    /// id → (person, the change it was last changed in)
    people: BTreeMap<String, (Value, u64)>,
    /// id → the change it was deleted in
    deleted: BTreeMap<String, u64>,
    seq: u64,
    /// Persons per page (Google's is the asked `pageSize`).
    page: usize,
    calls: Vec<(String, String, HashMap<String, String>, Value)>,
    no_scope: bool,
    refuse_with: Option<String>,
    /// Sync tokens answered 410.
    expire_tokens: bool,
    /// The next this many calls answered 429.
    rate_limited: u32,
    /// Updates answered 400 FAILED_PRECONDITION with this message.
    refuse_update: Option<String>,
}

type Shared = Arc<Mutex<Mock>>;

impl Mock {
    fn put(&mut self, id: &str, fields: Value) {
        self.seq += 1;
        let mut p = json!({ "resourceName": format!("people/{id}"), "etag": format!("e{}", self.seq) });
        if let (Some(o), Some(f)) = (p.as_object_mut(), fields.as_object()) {
            // A new etag each change.
            o.extend(f.clone().into_iter().filter(|(k, _)| k != "etag" && k != "resourceName"));
        }
        self.people.insert(id.to_string(), (p, self.seq));
    }

    fn remove(&mut self, id: &str) {
        self.seq += 1;
        self.people.remove(id);
        self.deleted.insert(id.to_string(), self.seq);
    }

    /// Star or unstar a person at Google; `bump`: as a change (a new etag,
    /// in the next incremental listing), else the person as it was.
    fn star(&mut self, id: &str, on: bool, bump: bool) {
        let mut p = self.person(id);
        let mut list: Vec<Value> = p.get("memberships").and_then(Value::as_array).cloned().unwrap_or_default();
        list.retain(|m| m["contactGroupMembership"]["contactGroupResourceName"] != STARRED_GROUP);
        if on {
            list.push(json!({ "contactGroupMembership": { "contactGroupId": "starred", "contactGroupResourceName": STARRED_GROUP } }));
        }
        p["memberships"] = Value::Array(list);
        if bump {
            self.put(id, p);
        } else {
            self.people.get_mut(id).unwrap().0 = p;
        }
    }

    fn person(&self, id: &str) -> Value {
        self.people[id].0.clone()
    }

    fn calls_of(&self, method: &str) -> Vec<(String, HashMap<String, String>, Value)> {
        self.calls.iter().filter(|c| c.0 == method).map(|c| (c.1.clone(), c.2.clone(), c.3.clone())).collect()
    }
}

fn refuse(st: &mut Mock, headers: &HeaderMap) -> Option<Response> {
    if headers.get("authorization").and_then(|v| v.to_str().ok()) != Some("Bearer token") {
        return Some(StatusCode::UNAUTHORIZED.into_response());
    }
    if st.rate_limited > 0 {
        st.rate_limited -= 1;
        return Some((StatusCode::TOO_MANY_REQUESTS, r#"{"error":{"code":429,"status":"RESOURCE_EXHAUSTED","message":"Quota exceeded"}}"#).into_response());
    }
    if let Some(body) = &st.refuse_with {
        return Some((StatusCode::FORBIDDEN, [("content-type", "application/json")], body.clone()).into_response());
    }
    st.no_scope.then(|| (StatusCode::FORBIDDEN, r#"{"error":{"status":"PERMISSION_DENIED","message":"Request had insufficient authentication scopes."}}"#).into_response())
}

async fn connections(State(st): State<Shared>, headers: HeaderMap, AxQuery(q): AxQuery<HashMap<String, String>>) -> Response {
    let mut st = st.lock().unwrap();
    if let Some(r) = refuse(&mut st, &headers) {
        return r;
    }
    st.calls.push(("GET".into(), "/people/me/connections".into(), q.clone(), Value::Null));
    let since: Option<u64> = match q.get("syncToken") {
        Some(_) if st.expire_tokens => return (StatusCode::GONE, r#"{"error":{"code":410,"status":"FAILED_PRECONDITION","message":"Sync token is expired."}}"#).into_response(),
        Some(t) => Some(t.trim_start_matches('s').parse().unwrap()),
        None => None,
    };
    let mut all: Vec<Value> = st.people.values().filter(|(_, at)| since.is_none_or(|s| *at > s)).map(|(p, _)| p.clone()).collect();
    if let Some(s) = since {
        all.extend(st.deleted.iter().filter(|(_, at)| **at > s).map(|(id, _)| json!({ "resourceName": format!("people/{id}"), "metadata": { "deleted": true } })));
    }
    let start: usize = q.get("pageToken").map(|p| p.parse().unwrap()).unwrap_or(0);
    let page = if st.page == 0 { 1000 } else { st.page };
    let end = (start + page).min(all.len());
    let mut answer = json!({ "connections": all[start..end].to_vec() });
    if end < all.len() {
        answer["nextPageToken"] = json!(end.to_string());
    } else {
        answer["nextSyncToken"] = json!(format!("s{}", st.seq));
    }
    Json(answer).into_response()
}

async fn create(State(st): State<Shared>, headers: HeaderMap, AxQuery(q): AxQuery<HashMap<String, String>>, Json(body): Json<Value>) -> Response {
    let mut st = st.lock().unwrap();
    if let Some(r) = refuse(&mut st, &headers) {
        return r;
    }
    st.calls.push(("POST".into(), "/people:createContact".into(), q, body.clone()));
    let id = format!("c{}", st.seq + 100);
    st.put(&id, body);
    Json(st.person(&id)).into_response()
}

/// `/people/{id}`, `{id}:updateContact`, `{id}:deleteContact`.
async fn one(State(st): State<Shared>, headers: HeaderMap, method: Method, AxPath(rest): AxPath<String>, AxQuery(q): AxQuery<HashMap<String, String>>, body: Option<Json<Value>>) -> Response {
    let mut st = st.lock().unwrap();
    if let Some(r) = refuse(&mut st, &headers) {
        return r;
    }
    let body = body.map(|b| b.0).unwrap_or(Value::Null);
    st.calls.push((method.to_string(), format!("/people/{rest}"), q.clone(), body.clone()));
    let (id, action) = rest.split_once(':').unwrap_or((rest.as_str(), ""));
    let id = id.to_string();
    if !st.people.contains_key(&id) {
        return (StatusCode::NOT_FOUND, r#"{"error":{"code":404,"status":"NOT_FOUND"}}"#).into_response();
    }
    match (method.as_str(), action) {
        ("GET", "") => Json(st.person(&id)).into_response(),
        ("PATCH", "updateContact") => {
            if let Some(m) = &st.refuse_update {
                return (StatusCode::BAD_REQUEST, json!({ "error": { "code": 400, "status": "FAILED_PRECONDITION", "message": m } }).to_string()).into_response();
            }
            let mut p = st.person(&id);
            if body["etag"] != p["etag"] {
                return (
                    StatusCode::BAD_REQUEST,
                    r#"{"error":{"code":400,"status":"FAILED_PRECONDITION","message":"Request person.etag is different than the current person.etag. Clear local cache and get the latest person."}}"#,
                )
                    .into_response();
            }
            for f in q["updatePersonFields"].split(',') {
                match &body[f] {
                    Value::Array(a) if a.is_empty() => {
                        p.as_object_mut().unwrap().remove(f);
                    }
                    v => p[f] = v.clone(),
                }
            }
            st.put(&id, p);
            Json(st.person(&id)).into_response()
        }
        ("DELETE", "deleteContact") => {
            st.remove(&id);
            Json(json!({})).into_response()
        }
        _ => StatusCode::METHOD_NOT_ALLOWED.into_response(),
    }
}

/// `contactGroups/starred/members:modify`: a change of the persons named (as Google's is).
async fn group_members(State(st): State<Shared>, headers: HeaderMap, AxPath(rest): AxPath<String>, Json(body): Json<Value>) -> Response {
    let mut st = st.lock().unwrap();
    if let Some(r) = refuse(&mut st, &headers) {
        return r;
    }
    st.calls.push(("POST".into(), format!("/contactGroups/{rest}"), HashMap::new(), body.clone()));
    if rest != "starred:members:modify" && rest != "starred/members:modify" {
        return StatusCode::NOT_FOUND.into_response();
    }
    let mut missing = Vec::new();
    for (key, on) in [("resourceNamesToAdd", true), ("resourceNamesToRemove", false)] {
        for name in body[key].as_array().cloned().unwrap_or_default() {
            let id = name.as_str().unwrap().trim_start_matches("people/").to_string();
            if st.people.contains_key(&id) {
                st.star(&id, on, true);
            } else {
                missing.push(name);
            }
        }
    }
    if missing.is_empty() { Json(json!({})).into_response() } else { Json(json!({ "notFoundResourceNames": missing })).into_response() }
}

async fn serve(mock: Mock) -> (String, Shared) {
    let shared: Shared = Arc::new(Mutex::new(mock));
    let app = axum::Router::new()
        .route("/people/me/connections", get(connections))
        .route("/people:createContact", post(create))
        .route("/people/{rest}", get(one).patch(one).delete(one))
        .route("/contactGroups/{*rest}", post(group_members))
        .with_state(Arc::clone(&shared));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (format!("http://{addr}"), shared)
}

struct Fixture {
    _tmp: tempfile::TempDir,
    pool: Arc<db::pool::DbPoolManager>,
    g: GoogleCalendar,
    api: String,
    photos: Arc<Mutex<HashMap<String, Vec<u8>>>>,
}

impl Fixture {
    fn people(&self) -> GoogleContacts<'_> {
        GoogleContacts::with_api(&self.g, &self.api, Photos::Map(Arc::clone(&self.photos)))
    }

    async fn sync(&self) -> Result<(), String> {
        self.people().sync_account(&self.pool, USER, 1).await
    }

    async fn on(&self) {
        assert!(!self.people().set_enabled(&self.pool, USER, 1, true, true).await.unwrap());
        self.sync().await.unwrap();
    }

    async fn db<T: Send + 'static>(&self, f: impl FnOnce(&Connection) -> Result<T, String> + Send + 'static) -> T {
        db::pool::with_user_db(&self.pool, USER, f).await.unwrap()
    }

    async fn contacts(&self) -> Vec<Contact> {
        self.db(|c| db::contacts::list_contacts(c, None, 5000, 0)).await
    }

    async fn contact(&self, email: &str) -> Option<Contact> {
        let email = email.to_string();
        self.db(move |c| db::contacts::get_contact_by_email(c, &email)).await
    }

    async fn view(&self) -> GoogleContactsView {
        self.db(|c| view(c, 1)).await
    }

    async fn book(&self) -> i64 {
        self.view().await.book.unwrap().id
    }

    async fn own(&self, id: &str, email: &str, name: &str, phones: &[&str]) {
        let c = Contact {
            id: id.into(),
            email: email.into(),
            name: name.into(),
            notes: format!("{name}'s own note"),
            source: "imported".into(),
            is_favorite: true,
            contact_count: 7,
            phones: phones.iter().map(|p| Entry::from(*p)).collect(),
            ..Contact::default()
        };
        self.db(move |conn| db::contacts::upsert_contact(conn, &c)).await;
    }
}

fn anna() -> Value {
    json!({
        "names": [{ "displayName": "Anna Andersson", "givenName": "Anna", "familyName": "Andersson", "metadata": { "primary": true } }],
        "emailAddresses": [
            { "value": "anna@home.example", "type": "home", "formattedType": "Home" },
            { "value": "anna@work.example", "type": "work", "metadata": { "primary": true } },
            { "value": "anna@club.example", "type": "Club", "formattedType": "Club" }
        ],
        "phoneNumbers": [
            { "value": "+46 70 123 45 67", "type": "mobile", "canonicalForm": "+46701234567" },
            { "value": "+46 8 123 45", "type": "workFax" }
        ],
        "addresses": [{ "streetAddress": "Storgatan 1", "extendedAddress": "lgh 1201", "city": "Stockholm", "postalCode": "111 22", "country": "Sweden", "type": "home", "formattedValue": "x" }],
        "organizations": [{ "name": "Example AB", "title": "CEO" }],
        "biographies": [{ "value": "Met at the fair", "contentType": "TEXT_PLAIN" }],
        "birthdays": [{ "date": { "month": 3, "day": 14 } }],
        "photos": [{ "url": PHOTO_URL }]
    })
}

fn standard() -> Mock {
    let mut m = Mock { page: 2, ..Mock::default() };
    m.put("c1", anna());
    m.put("c2", json!({ "names": [{ "displayName": "Bo Berg" }], "emailAddresses": [{ "value": "bo@example.com" }], "photos": [{ "url": "https://lh3.googleusercontent.com/default", "default": true }] }));
    m.put("c3", json!({ "names": [{ "displayName": "No Address" }], "phoneNumbers": [{ "value": "123" }] }));
    m
}

async fn fixture(mock: Mock, scopes: Option<&str>) -> (Fixture, Shared) {
    let (api, shared) = serve(mock).await;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_string_lossy().to_string();
    crate::auth::user_data::provision_user_data(&dir, USER).unwrap();
    let pool = Arc::new(db::pool::DbPoolManager::new(dir, 2, Duration::from_secs(600), 10));
    let scopes = scopes.map(str::to_string);
    db::pool::with_user_db(&pool, USER, move |c| {
        c.execute(
            "INSERT INTO google_accounts (id, email, refresh_token_enc, access_token, access_expires, scopes) VALUES (1, 'me@example.com', x'00', 'token', 9999999999, ?1)",
            [scopes],
        )
        .map_err(sql)?;
        Ok(())
    })
    .await
    .unwrap();
    let photos = Arc::new(Mutex::new(HashMap::from([(PHOTO_URL.to_string(), PNG.to_vec())])));
    let g = GoogleCalendar::for_tests("http://127.0.0.1:9");
    (Fixture { _tmp: tmp, pool, g, api, photos }, shared)
}

#[test]
fn the_grant_is_read_from_its_scopes_and_asked_for_with_the_calendar() {
    assert!(has_contacts_scope(Some(ALL_SCOPES)));
    assert!(!has_contacts_scope(Some("https://www.googleapis.com/auth/contacts.readonly")));
    assert!(!has_contacts_scope(None));
    let g = GoogleCalendar::for_tests("http://127.0.0.1:9");
    let url = g.auth_url_with("u", "n", "c", None, Default::default(), crate::calendar::google::Extra { tasks: false, contacts: true, drive: false });
    assert!(url.contains("calendar%20https%3A%2F%2Fwww.googleapis.com%2Fauth%2Fcontacts&"), "{url}");
    assert!(url.contains("include_granted_scopes=true"));
    assert!(!url.contains("auth%2Ftasks"));
}

#[tokio::test]
async fn without_the_contacts_scope_the_switch_waits_for_approval() {
    let (f, mock) = fixture(standard(), Some("openid email https://www.googleapis.com/auth/calendar")).await;
    assert!(f.people().set_enabled(&f.pool, USER, 1, true, true).await.unwrap(), "needs the scope");
    let v = f.view().await;
    assert_eq!((v.enabled, v.status.as_deref()), (true, Some("needs_scope")));
    f.sync().await.unwrap();
    assert!(f.contacts().await.is_empty() && mock.lock().unwrap().calls.is_empty(), "nothing asked of Google");
    assert!(f.db(address_books::contact_books).await.is_empty(), "not offered for new contacts yet");
    // Approved at Google: the next sync reads them.
    f.db(|c| c.execute("UPDATE google_accounts SET scopes = ?1", [ALL_SCOPES]).map(|_| ()).map_err(sql)).await;
    f.sync().await.unwrap();
    assert_eq!(f.contacts().await.len(), 3);
    let books = f.db(address_books::contact_books).await;
    assert_eq!((books[0].name.as_str(), books[0].account.as_str(), books[0].kind, books[0].can_write), ("My Contacts", "me@example.com", "google", true));
    // Google says the grant lacks it after all: needs_scope again, nothing removed.
    mock.lock().unwrap().no_scope = true;
    assert!(f.sync().await.is_err());
    assert_eq!(f.view().await.status.as_deref(), Some("needs_scope"));
    assert_eq!(f.contacts().await.len(), 3);
}

#[tokio::test]
async fn a_people_api_not_enabled_in_the_cloud_project_says_so_with_its_console_link() {
    let (f, mock) = fixture(standard(), Some(ALL_SCOPES)).await;
    let answer = api_error::DISABLED_ANSWER.replace("tasks.googleapis.com", "people.googleapis.com").replace("Google Tasks API", "People API");
    mock.lock().unwrap().refuse_with = Some(answer);
    f.people().set_enabled(&f.pool, USER, 1, true, true).await.unwrap();
    assert!(f.sync().await.is_err());
    let v = f.view().await;
    let url = "https://console.developers.google.com/apis/api/people.googleapis.com/overview?project=123456789012";
    assert_eq!((v.status.as_deref(), v.error_code.as_deref(), v.error_detail.as_deref()), (Some("error"), Some("api_disabled"), Some(url)));
    mock.lock().unwrap().refuse_with = None;
    f.sync().await.unwrap();
    let v = f.view().await;
    assert_eq!((v.status.as_deref(), v.error.as_deref(), v.error_code.as_deref()), (Some("ok"), None, None));
}

#[tokio::test]
async fn a_full_sync_reads_what_google_carries_page_by_page() {
    let (f, mock) = fixture(standard(), Some(ALL_SCOPES)).await;
    f.on().await;
    {
        let m = mock.lock().unwrap();
        let lists = m.calls_of("GET");
        assert_eq!(lists.len(), 2, "two pages of two");
        let q = &lists[0].1;
        assert_eq!((q["pageSize"].as_str(), q["requestSyncToken"].as_str()), ("1000", "true"));
        assert!(q["personFields"].contains("emailAddresses") && q["personFields"].contains("photos") && !q.contains_key("syncToken"));
    }
    let a = f.contact("anna@work.example").await.expect("the primary address first");
    assert_eq!(a.name, "Anna Andersson");
    assert_eq!(a.email_kind, Kind { types: vec!["work".into()], label: String::new() });
    assert_eq!(a.emails, [Entry { value: "anna@home.example".into(), kind: Kind { types: vec!["home".into()], label: String::new() } }, Entry {
        value: "anna@club.example".into(),
        kind: Kind { types: vec![], label: "Club".into() }
    }]);
    assert_eq!(a.phones.iter().map(|p| (p.value.as_str(), p.kind.types.join(","))).collect::<Vec<_>>(), [("+46 70 123 45 67", "cell".into()), ("+46 8 123 45", "work,fax".into())]);
    assert_eq!((a.company.as_str(), a.notes.as_str(), a.birthday.as_str()), ("Example AB", "Met at the fair", "--03-14"));
    assert_eq!((a.addresses[0].street.as_str(), a.addresses[0].city.as_str()), ("lgh 1201\nStorgatan 1", "Stockholm"));
    assert_eq!(a.source, "carddav", "made from the book's card");
    // The photo: fetched from Google's URL, kept in the vCard, served as any.
    assert!(!a.photo.is_empty());
    let id = a.id.clone();
    let photo = f.db(move |c| address_books::contact_photo(c, &id)).await.unwrap();
    assert_eq!((photo.mime, photo.data.as_slice()), ("image/png", PNG));
    // Google's placeholder is not a photo; a person without an address is no contact.
    assert!(f.contact("bo@example.com").await.unwrap().photo.is_empty());
    assert_eq!(f.contacts().await.len(), 3);
    let v = f.view().await;
    assert_eq!((v.status.as_deref(), v.book.as_ref().map(|b| b.contacts)), (Some("ok"), Some(3)));
    assert_eq!(v.summary, Some(Summary { linked: 0, added: 3 }));
}

#[tokio::test]
async fn later_syncs_ask_for_changes_and_start_over_when_the_token_expires() {
    let (f, mock) = fixture(standard(), Some(ALL_SCOPES)).await;
    f.on().await;
    mock.lock().unwrap().calls.clear();
    {
        let mut m = mock.lock().unwrap();
        m.put("c2", json!({ "names": [{ "displayName": "Bo Berg-Ek" }], "emailAddresses": [{ "value": "bo@example.com" }] }));
        m.remove("c1");
        m.put("c4", json!({ "emailAddresses": [{ "value": "cy@example.com" }] }));
    }
    f.sync().await.unwrap();
    {
        let m = mock.lock().unwrap();
        let q = &m.calls_of("GET")[0].1;
        assert!(q.contains_key("syncToken"), "incremental");
    }
    assert_eq!(f.contact("bo@example.com").await.unwrap().name, "Bo Berg-Ek");
    assert!(f.contact("anna@work.example").await.is_none(), "deleted at Google");
    assert!(f.contact("cy@example.com").await.is_some());
    // The summary is the first sync's only.
    assert_eq!(f.view().await.summary, Some(Summary { linked: 0, added: 3 }));
    assert!(f.db(|c| dismiss_summary(c, 1)).await);
    assert_eq!(f.view().await.summary, None);

    // 410: listed in full again, what is gone goes.
    {
        let mut m = mock.lock().unwrap();
        m.expire_tokens = true;
        m.calls.clear();
        // Gone while no token was taken: only a full listing notices.
        m.people.remove("c4");
    }
    f.sync().await.unwrap();
    {
        let m = mock.lock().unwrap();
        let gets = m.calls_of("GET");
        assert!(gets[0].1.contains_key("syncToken") && !gets[1].1.contains_key("syncToken"), "tried, then in full");
    }
    assert!(f.contact("cy@example.com").await.is_none());
    assert_eq!(f.view().await.status.as_deref(), Some("ok"));
    // A token too old is not used at all.
    mock.lock().unwrap().expire_tokens = false;
    mock.lock().unwrap().calls.clear();
    f.db(|c| c.execute("UPDATE card_books SET synced_at = 1", []).map(|_| ()).map_err(sql)).await;
    f.sync().await.unwrap();
    assert!(!mock.lock().unwrap().calls_of("GET")[0].1.contains_key("syncToken"));
}

#[tokio::test]
async fn contacts_are_created_changed_and_deleted_at_google() {
    let (f, mock) = fixture(standard(), Some(ALL_SCOPES)).await;
    f.on().await;
    let book = f.book().await;
    let new = Fields {
        name: "Cy Dahl".into(),
        emails: vec![Entry { value: "cy@example.com".into(), kind: Kind { types: vec!["work".into()], label: String::new() } }],
        phones: vec![Entry::from("+1 555 0100")],
        birthday: "1990-05-02".into(),
        ..Fields::default()
    };
    let made = f.people().create_contact(&f.pool, USER, book, &new).await.unwrap();
    assert_eq!((made.name.as_str(), made.book_id), ("Cy Dahl", Some(book)));
    {
        let m = mock.lock().unwrap();
        let (_, _, body) = &m.calls_of("POST")[0];
        assert_eq!(body["names"], json!([{ "givenName": "Cy", "familyName": "Dahl" }]));
        assert_eq!(body["emailAddresses"], json!([{ "value": "cy@example.com", "type": "work" }]));
        assert_eq!(body["birthdays"], json!([{ "date": { "year": 1990, "month": 5, "day": 2 } }]));
    }

    // A change: only what changed, with the stored etag; the rest kept as Google wrote it.
    let a = f.contact("anna@work.example").await.unwrap();
    let mut want = fields(&a);
    want.phones.push(Entry::from("+46 31 1"));
    want.notes = "Met at the fair, twice".into();
    let after = f.people().update_contact(&f.pool, USER, &a.id, &want).await.unwrap();
    assert_eq!((after.phones.len(), after.notes.as_str()), (3, "Met at the fair, twice"));
    {
        let m = mock.lock().unwrap();
        let (path, q, body) = m.calls_of("PATCH").pop().unwrap();
        assert_eq!(path, "/people/c1:updateContact");
        assert_eq!(q["updatePersonFields"], "phoneNumbers,biographies");
        assert!(body["etag"].as_str().is_some_and(|e| e.starts_with('e')));
        assert!(body.get("names").is_none() && body.get("emailAddresses").is_none());
        assert_eq!(body["phoneNumbers"][0], json!({ "value": "+46 70 123 45 67", "type": "mobile" }), "kept as written, without what Google makes");
        assert_eq!(body["phoneNumbers"][2], json!({ "value": "+46 31 1", "type": "other" }));
        assert_eq!(m.person("c1")["organizations"][0]["title"], "CEO", "untouched");
    }
    // Delete: at Google too.
    f.people().delete_contact(&f.pool, USER, &after.id).await.unwrap();
    assert!(f.contact("anna@work.example").await.is_none());
    assert!(!mock.lock().unwrap().people.contains_key("c1"));
}

fn fields(c: &Contact) -> Fields {
    Fields {
        name: c.name.clone(),
        emails: std::iter::once(Entry { value: c.email.clone(), kind: c.email_kind.clone() }).chain(c.emails.iter().cloned()).collect(),
        phones: c.phones.clone(),
        company: c.company.clone(),
        notes: c.notes.clone(),
        birthday: c.birthday.clone(),
        addresses: c.addresses.clone(),
    }
    .cleaned()
}

#[tokio::test]
async fn a_stale_etag_merges_the_users_fields_onto_googles_copy() {
    let (f, mock) = fixture(standard(), Some(ALL_SCOPES)).await;
    f.on().await;
    let a = f.contact("anna@work.example").await.unwrap();
    // Changed at Google meanwhile (another field): both changes stay.
    {
        let mut m = mock.lock().unwrap();
        let mut p = m.person("c1");
        p["organizations"] = json!([{ "name": "Example Group" }]);
        m.put("c1", p);
    }
    let mut want = fields(&a);
    want.notes = "Rave's note".into();
    let after = f.people().update_contact(&f.pool, USER, &a.id, &want).await.unwrap();
    assert_eq!((after.company.as_str(), after.notes.as_str()), ("Example Group", "Rave's note"));
    assert_eq!(mock.lock().unwrap().person("c1")["biographies"][0]["value"], "Rave's note");
    assert_eq!(mock.lock().unwrap().calls_of("PATCH").len(), 2, "refused once, then sent on Google's etag");

    // The same field changed on both sides: Google's stays, a conflict; the user's other field goes through.
    {
        let mut m = mock.lock().unwrap();
        let mut p = m.person("c1");
        p["biographies"] = json!([{ "value": "Google's note" }]);
        m.put("c1", p);
    }
    let mut want = fields(&after);
    want.notes = "Rave's second note".into();
    want.company = "Example Holding".into();
    let r = f.people().update_contact(&f.pool, USER, &a.id, &want).await;
    assert_eq!(r.unwrap_err(), EditError::Conflict);
    let now = f.contact("anna@work.example").await.unwrap();
    assert_eq!((now.notes.as_str(), now.company.as_str()), ("Google's note", "Example Holding"));
    assert_eq!(mock.lock().unwrap().person("c1")["biographies"][0]["value"], "Google's note");
}

#[test]
fn merging_keeps_googles_field_when_both_changed_it() {
    let had = Fields { name: "A".into(), notes: "n".into(), company: "c".into(), ..Fields::default() };
    let wanted = Fields { name: "A2".into(), notes: "n2".into(), ..had.clone() };
    let server = Fields { notes: "n3".into(), company: "c3".into(), ..had.clone() };
    let (m, conflict) = merge(&had, &wanted, &server);
    assert!(conflict);
    assert_eq!((m.name.as_str(), m.notes.as_str(), m.company.as_str()), ("A2", "n3", "c3"));
    let same = Fields { notes: "n2".into(), ..had.clone() };
    assert!(!merge(&had, &wanted, &same).1, "the same change on both sides is none");
}

#[tokio::test]
async fn contacts_of_raves_own_are_taken_over_by_any_of_the_persons_addresses() {
    let (f, mock) = fixture(standard(), Some(ALL_SCOPES)).await;
    // One person imported as two contacts (two of Anna's addresses), and a third.
    f.own("own-home", "Anna@Home.example", "Anna (home)", &["+46 1"]).await;
    f.own("own-club", "anna@club.example", "Anna (club)", &[]).await;
    f.own("own-bo", "BO@example.com", "Bo", &[]).await;
    f.on().await;
    // Anna's earliest address in Google's order (her primary is work, which
    // Rave has not; then home) takes that contact over; the club one stays Rave's own.
    let home = f.db(|c| db::contacts::get_contact(c, "own-home")).await.unwrap();
    assert_eq!((home.book_id.is_some(), home.name.as_str()), (true, "Anna Andersson"));
    assert_eq!(home.email, "Anna@Home.example", "it keeps its own address first");
    assert!(home.emails.iter().any(|e| e.value == "anna@work.example") && home.is_favorite && home.contact_count == 7);
    let club = f.db(|c| db::contacts::get_contact(c, "own-club")).await.unwrap();
    assert_eq!((club.book_id, club.name.as_str(), club.notes.as_str()), (None, "Anna (club)", "Anna (club)'s own note"), "untouched");
    assert!(f.contact("anna@work.example").await.is_none(), "no second contact for Anna");
    let bo = f.db(|c| db::contacts::get_contact(c, "own-bo")).await.unwrap();
    assert_eq!((bo.book_id.is_some(), bo.email.as_str()), (true, "BO@example.com"), "in any case");
    assert_eq!(f.view().await.summary, Some(Summary { linked: 2, added: 1 }));
    // Synced again: the same.
    f.sync().await.unwrap();
    f.db(|c| c.execute("UPDATE card_books SET synced_at = 1", []).map(|_| ()).map_err(sql)).await;
    f.sync().await.unwrap();
    assert!(f.db(|c| db::contacts::get_contact(c, "own-home")).await.unwrap().book_id.is_some());
    assert_eq!(f.db(|c| db::contacts::get_contact(c, "own-club")).await.unwrap().book_id, None);

    // A change made in Rave while linked is kept when it lets go.
    let mut want = fields(&home);
    want.company = "Anna's firm".into();
    f.people().update_contact(&f.pool, USER, "own-home", &want).await.unwrap();
    // The person no longer has that address: let go at once, its own fields back.
    {
        let mut m = mock.lock().unwrap();
        let mut p = m.person("c1");
        p["emailAddresses"] = json!([{ "value": "anna@work.example", "type": "work" }]);
        m.put("c1", p);
    }
    f.sync().await.unwrap();
    let home = f.db(|c| db::contacts::get_contact(c, "own-home")).await.unwrap();
    assert_eq!((home.book_id, home.email.as_str(), home.name.as_str()), (None, "Anna@Home.example", "Anna (home)"));
    assert_eq!((home.notes.as_str(), home.company.as_str(), home.photo.as_str()), ("Anna (home)'s own note", "Anna's firm", ""));
    assert!(home.emails.is_empty() && home.phones == [Entry::from("+46 1")]);
    let work = f.contact("anna@work.example").await.expect("the person has a contact of its own");
    assert_eq!(work.source, "carddav");
}

#[tokio::test]
async fn switching_off_keeps_the_contacts_as_raves_own_or_removes_them_from_rave() {
    let (f, mock) = fixture(standard(), Some(ALL_SCOPES)).await;
    f.own("own-bo", "bo@example.com", "Bo", &[]).await;
    f.on().await;
    let anna_id = f.contact("anna@work.example").await.unwrap().id;
    // Keep (the default): Rave's own, as they are now, photo included.
    f.people().set_enabled(&f.pool, USER, 1, false, true).await.unwrap();
    let a = f.contact("anna@work.example").await.unwrap();
    assert_eq!((a.book_id, a.source.as_str(), a.name.as_str()), (None, "google", "Anna Andersson"));
    let id = anna_id.clone();
    assert_eq!(f.db(move |c| address_books::contact_photo(c, &id)).await.unwrap().data, PNG, "the photo stays");
    let bo = f.contact("bo@example.com").await.unwrap();
    assert_eq!((bo.book_id, bo.source.as_str(), bo.name.as_str()), (None, "imported", "Bo Berg"), "a taken-over contact stays as it is now");
    let v = f.view().await;
    assert!(!v.enabled && v.book.is_none());
    // Saving the kept contact keeps its photo.
    let photo = a.photo.clone();
    let mut kept = a.clone();
    kept.notes = "edited".into();
    f.db(move |c| db::contacts::upsert_contact(c, &kept)).await;
    assert_eq!(f.contact("anna@work.example").await.unwrap().photo, photo);

    // On again: the kept ones are taken over (same address), not doubled.
    // The person without an address kept as Rave's own is not matched (nothing to
    // match it by): it comes again as a contact of its own.
    f.on().await;
    assert_eq!(f.contacts().await.len(), 4);
    assert_eq!(f.view().await.summary, Some(Summary { linked: 2, added: 1 }));
    // Removed from Rave: Google's own go; taken-over ones are Rave's own again.
    f.people().set_enabled(&f.pool, USER, 1, false, false).await.unwrap();
    let left = f.contacts().await;
    assert_eq!(left.len(), 3, "all three were Rave's own before");
    assert!(left.iter().all(|c| c.book_id.is_none()));
    assert!(mock.lock().unwrap().calls.iter().all(|c| c.0 != "DELETE"), "nothing deleted at Google");
}

#[tokio::test]
async fn disconnecting_the_account_keeps_or_removes_its_contacts() {
    let (f, mock) = fixture(standard(), Some(ALL_SCOPES)).await;
    f.on().await;
    f.g.disconnect_keeping(&f.pool, USER, 1, 0, crate::calendar::google::Keep { tasks: true, contacts: false }).await.unwrap();
    assert!(f.contacts().await.is_empty());
    let (f, _) = fixture(standard(), Some(ALL_SCOPES)).await;
    f.on().await;
    f.g.disconnect_keeping(&f.pool, USER, 1, 0, crate::calendar::google::Keep::default()).await.unwrap();
    assert_eq!(f.contacts().await.len(), 3);
    assert!(f.contacts().await.iter().all(|c| c.book_id.is_none() && c.source == "google"));
    assert!(mock.lock().unwrap().calls.iter().all(|c| c.0 != "DELETE"));
}

#[tokio::test]
async fn a_first_sync_of_thousands_is_stored_in_batches() {
    let mut m = Mock { page: 1000, ..Mock::default() };
    for i in 0..1200 {
        m.put(&format!("p{i:04}"), json!({ "names": [{ "displayName": format!("Person {i}") }], "emailAddresses": [{ "value": format!("p{i}@example.com") }] }));
    }
    let (f, _) = fixture(m, Some(ALL_SCOPES)).await;
    for i in (0..1200).step_by(2) {
        f.own(&format!("own{i}"), &format!("P{i}@example.com"), "Imported", &[]).await;
    }
    f.on().await;
    assert_eq!(f.contacts().await.len(), 1200);
    assert_eq!(f.view().await.summary, Some(Summary { linked: 600, added: 600 }));
}

#[tokio::test]
async fn too_many_contacts_or_too_large_ones_are_refused_or_skipped() {
    let mut m = standard();
    m.put("big", json!({ "emailAddresses": [{ "value": "big@example.com" }], "biographies": [{ "value": "x".repeat(300 * 1024) }] }));
    let (f, _) = fixture(m, Some(ALL_SCOPES)).await;
    f.on().await;
    assert!(f.contact("big@example.com").await.is_none(), "too large to keep: skipped");
    assert_eq!(f.contacts().await.len(), 3);
    // A book at its row limit takes no more.
    let book = f.book().await;
    f.db(move |c| {
        c.execute(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?2)
             INSERT INTO card_objects (book_id, href, url_path, raw) SELECT ?1, 'people/f' || i, 'people/f' || i, 'x' FROM n",
            params![book, MAX_CARDS_PER_BOOK],
        )
        .map(|_| ())
        .map_err(sql)
    })
    .await;
    let p = json!({ "resourceName": "people/new", "etag": "x", "emailAddresses": [{ "value": "new@example.com" }] });
    let r = f.db(move |c| Ok(store_people(c, 1, &[p]))).await;
    assert_eq!(r, Err(codes::TOO_MANY_EVENTS.to_string()));
    assert!(f.contact("new@example.com").await.is_none(), "rolled back");
}

#[tokio::test]
async fn googles_quota_is_waited_for_then_reported() {
    let (f, mock) = fixture(standard(), Some(ALL_SCOPES)).await;
    f.people().set_enabled(&f.pool, USER, 1, true, true).await.unwrap();
    mock.lock().unwrap().rate_limited = 2;
    f.sync().await.unwrap();
    assert_eq!(f.contacts().await.len(), 3, "backed off and tried again");
    mock.lock().unwrap().rate_limited = 100;
    assert!(f.sync().await.is_err());
    let v = f.view().await;
    assert_eq!(v.status.as_deref(), Some("error"));
    assert!(v.error.unwrap().contains("quota"));
    assert_eq!(f.contacts().await.len(), 3, "nothing removed");
}

#[test]
fn hostile_persons_are_cut_or_ignored() {
    assert_eq!(resource_name(&json!({ "resourceName": "people/c1/../x" })), None);
    assert_eq!(resource_name(&json!({ "resourceName": "people/c1:deleteContact" })), None);
    assert_eq!(resource_name(&json!({ "resourceName": "otherContacts/c1" })), None);
    let p = json!({
        "resourceName": "people/c1",
        "names": [{ "displayName": "Ä".repeat(5000) }],
        "emailAddresses": (0..200).map(|i| json!({ "value": format!("a{i}@example.com") })).collect::<Vec<_>>(),
        "photos": [{ "url": "https://lh3.googleusercontent.com/x\r\nEvil: 1" }]
    });
    let f = read(&p);
    assert_eq!(f.name.chars().count(), vcard::MAX_TEXT_CHARS);
    assert_eq!(f.emails.len(), vcard::MAX_ENTRIES);
    assert_eq!(photo_src(&p), None);
}

#[test]
fn kinds_go_both_ways() {
    for t in ["home", "work", "mobile", "homeFax", "workFax", "otherFax", "pager", "workMobile", "workPager", "main", "other"] {
        let k = kind_of(&json!({ "type": t }), true);
        assert_eq!(type_of(&k, true), t, "{k:?}");
    }
    let custom = kind_of(&json!({ "type": "Boat", "formattedType": "Boat" }), false);
    assert_eq!((custom.label.as_str(), type_of(&custom, false).as_str()), ("Boat", "Boat"));
}

#[tokio::test]
async fn a_name_only_edit_of_a_taken_over_contact_sends_only_the_name() {
    let (f, mock) = fixture(standard(), Some(ALL_SCOPES)).await;
    // Taken over by Anna's second address, in another spelling: Rave shows
    // the contact's own address first.
    f.own("own-home", "Anna@Home.example", "Anna (home)", &[]).await;
    f.on().await;
    let home = f.db(|c| db::contacts::get_contact(c, "own-home")).await.unwrap();
    assert_eq!(home.email, "Anna@Home.example");
    let mut want = fields(&home);
    want.name = "Anna A.".into();
    f.people().update_contact(&f.pool, USER, "own-home", &want).await.unwrap();
    let m = mock.lock().unwrap();
    let (_, q, body) = m.calls_of("PATCH").pop().unwrap();
    assert_eq!(q["updatePersonFields"], "names");
    assert!(body.get("emailAddresses").is_none());
    assert_eq!(m.person("c1")["emailAddresses"][1]["metadata"]["primary"], true, "Google's primary untouched");
}

#[tokio::test]
async fn a_conflict_keeps_the_users_own_fields_not_googles() {
    let (f, mock) = fixture(standard(), Some(ALL_SCOPES)).await;
    f.own("own-bo", "bo@example.com", "Bo", &[]).await;
    f.on().await;
    let bo = f.db(|c| db::contacts::get_contact(c, "own-bo")).await.unwrap();
    {
        let mut m = mock.lock().unwrap();
        let mut p = m.person("c2");
        p["biographies"] = json!([{ "value": "Google's note" }]);
        m.put("c2", p);
    }
    let mut want = fields(&bo);
    want.notes = "Rave's note".into();
    want.company = "Berg AB".into();
    assert_eq!(f.people().update_contact(&f.pool, USER, "own-bo", &want).await.unwrap_err(), EditError::Conflict);
    // Removed from Rave: Bo is Rave's own again with its own note (not
    // Google's) and the change that went through.
    f.people().set_enabled(&f.pool, USER, 1, false, false).await.unwrap();
    let back = f.db(|c| db::contacts::get_contact(c, "own-bo")).await.unwrap();
    assert_eq!((back.notes.as_str(), back.company.as_str()), ("Bo's own note", "Berg AB"));
}

#[tokio::test]
async fn entries_rave_did_not_read_stay_at_google() {
    let mut m = standard();
    let phones: Vec<Value> = (0..vcard::MAX_ENTRIES + 5).map(|i| json!({ "value": format!("+46 {i}") })).collect();
    m.put("c5", json!({
        "names": [{ "displayName": "Dup" }],
        "emailAddresses": [{ "value": "dup@example.com" }, { "value": "DUP@example.com" }, { "value": format!("{}@example.com", "x".repeat(400)) }],
        "phoneNumbers": phones
    }));
    let (f, mock) = fixture(m, Some(ALL_SCOPES)).await;
    f.on().await;
    let dup = f.contact("dup@example.com").await.unwrap();
    assert_eq!((dup.emails.len(), dup.phones.len()), (0, vcard::MAX_ENTRIES));
    let mut want = fields(&dup);
    want.emails.push(Entry::from("new@example.com"));
    want.phones.remove(0);
    f.people().update_contact(&f.pool, USER, &dup.id, &want).await.unwrap();
    let m = mock.lock().unwrap();
    let (_, _, body) = m.calls_of("PATCH").pop().unwrap();
    let mails: Vec<&str> = body["emailAddresses"].as_array().unwrap().iter().map(|e| e["value"].as_str().unwrap()).collect();
    assert_eq!(mails.len(), 4, "{mails:?}");
    assert!(mails.contains(&"DUP@example.com") && mails.contains(&"new@example.com"));
    let phones: Vec<&str> = body["phoneNumbers"].as_array().unwrap().iter().map(|e| e["value"].as_str().unwrap()).collect();
    assert_eq!(phones.len(), vcard::MAX_ENTRIES + 4, "the removed one goes, the unread ones stay");
    assert!(!phones.contains(&"+46 0") && phones.contains(&"+46 54"));
}

#[tokio::test]
async fn only_a_stale_etag_is_fetched_and_tried_again() {
    let (f, mock) = fixture(standard(), Some(ALL_SCOPES)).await;
    f.on().await;
    let c = f.contact("bo@example.com").await.unwrap();
    let mut want = fields(&c);
    // Another failed precondition is no stale etag: not fetched and tried again.
    mock.lock().unwrap().refuse_update = Some("Contact is read-only.".into());
    want.notes = "y".into();
    let e = f.people().update_contact(&f.pool, USER, &c.id, &want).await.unwrap_err();
    assert!(matches!(e, EditError::Server(_)), "{e:?}");
    assert_eq!(mock.lock().unwrap().calls_of("GET").iter().filter(|c| c.0 == "/people/c2").count(), 0, "not fetched again");
    assert_eq!(mock.lock().unwrap().calls_of("PATCH").len(), 1);
    mock.lock().unwrap().refuse_update = Some("Request person.etag is different than the current person.etag. Clear local cache and get the latest person.".into());
    assert_eq!(f.people().update_contact(&f.pool, USER, &c.id, &want).await.unwrap_err(), EditError::Conflict);
    assert_eq!(mock.lock().unwrap().calls_of("GET").iter().filter(|c| c.0 == "/people/c2").count(), 1, "a stale one is fetched");
}

#[tokio::test]
async fn a_photo_that_fails_waits_and_does_not_hold_up_the_others() {
    let mut m = standard();
    m.put("c7", json!({ "emailAddresses": [{ "value": "bad@example.com" }], "photos": [{ "url": "https://lh3.googleusercontent.com/bad" }] }));
    let (f, _) = fixture(m, Some(ALL_SCOPES)).await;
    f.on().await;
    assert!(!f.contact("anna@work.example").await.unwrap().photo.is_empty());
    let book = f.book().await;
    let (tries, at): (i64, i64) =
        f.db(|c| c.query_row("SELECT photo_tries, photo_retry_at FROM card_objects WHERE href = 'people/c7'", [], |r| Ok((r.get(0)?, r.get(1)?))).map_err(sql)).await;
    let now = chrono::Utc::now().timestamp();
    assert_eq!(tries, 1);
    assert!(at > now + 3000);
    assert!(f.db(move |c| pending_photos(c, book, 10, now)).await.is_empty(), "not tried again at once");
    assert_eq!(f.db(move |c| pending_photos(c, book, 10, now + 8 * 24 * 3600)).await.len(), 1);
}

#[tokio::test]
async fn a_new_contact_is_refused_before_it_is_written_and_syncs_do_not_overlap() {
    let (f, mock) = fixture(standard(), Some(ALL_SCOPES)).await;
    f.on().await;
    let book = f.book().await;
    let taken = Fields { emails: vec![Entry::from("BO@example.com")], ..Fields::default() };
    assert!(matches!(f.people().create_contact(&f.pool, USER, book, &taken).await, Err(EditError::Invalid(_))));
    assert!(mock.lock().unwrap().calls_of("POST").is_empty(), "nothing left at Google");

    mock.lock().unwrap().calls.clear();
    assert!(f.g.claim_contact_sync(USER, 1));
    f.sync().await.unwrap();
    assert!(mock.lock().unwrap().calls.is_empty(), "one sync of the account at a time");
    f.g.release_contact_sync(USER, 1);
    f.sync().await.unwrap();
    assert!(!mock.lock().unwrap().calls.is_empty());
}

#[tokio::test]
async fn persons_without_an_address_are_synced_created_changed_and_deleted() {
    let (f, mock) = fixture(standard(), Some(ALL_SCOPES)).await;
    // Rave's own without an address, the very name and phone of the person:
    // not taken over (nothing to match it by).
    f.own("own-no-address", "", "No Address", &["123"]).await;
    f.on().await;
    let book = f.book().await;
    let synced = f.contacts().await.into_iter().find(|c| c.book_id == Some(book) && c.name == "No Address").expect("synced");
    assert_eq!((synced.email.as_str(), synced.phones.as_slice()), ("", &[Entry::from("123")][..]));
    let own = f.db(|c| db::contacts::get_contact(c, "own-no-address")).await.unwrap();
    assert_eq!((own.book_id, own.is_favorite), (None, true));
    assert_eq!(f.view().await.summary, Some(Summary { linked: 0, added: 3 }));
    let href = f.db(move |c| c.query_row("SELECT card_href FROM contacts WHERE book_id = ?1 AND email = ''", [book], |r| r.get::<_, String>(0)).map_err(sql)).await;
    assert_eq!(href, "people/c3", "found by its resource name");

    // Changed in Rave: only what changed goes to Google.
    let mut want = fields(&synced);
    assert!(want.emails.is_empty());
    want.company = "Rör AB".into();
    let after = f.people().update_contact(&f.pool, USER, &synced.id, &want).await.unwrap();
    assert_eq!((after.id.as_str(), after.email.as_str(), after.company.as_str()), (synced.id.as_str(), "", "Rör AB"));
    {
        let m = mock.lock().unwrap();
        let (path, q, body) = m.calls_of("PATCH").pop().unwrap();
        assert_eq!((path.as_str(), q["updatePersonFields"].as_str()), ("/people/c3:updateContact", "organizations"));
        assert!(body.get("emailAddresses").is_none());
    }

    // Created without an address; another one is its own contact too.
    let new = Fields { name: "Painter".into(), phones: vec![Entry::from("+46 8 666")], ..Fields::default() };
    let made = f.people().create_contact(&f.pool, USER, book, &new).await.unwrap();
    let made2 = f.people().create_contact(&f.pool, USER, book, &new).await.unwrap();
    assert_ne!(made.id, made2.id);
    assert_eq!((made.email.as_str(), made.name.as_str(), made.book_id), ("", "Painter", Some(book)));
    {
        let m = mock.lock().unwrap();
        let (_, _, body) = &m.calls_of("POST")[0];
        assert_eq!(body["phoneNumbers"], json!([{ "value": "+46 8 666", "type": "other" }]));
        assert!(body.get("emailAddresses").is_none());
    }
    // Nothing to know it by: refused before anything is written.
    let posts = mock.lock().unwrap().calls_of("POST").len();
    let blank = Fields { notes: "only a note".into(), ..Fields::default() };
    assert!(matches!(f.people().create_contact(&f.pool, USER, book, &blank).await, Err(EditError::Invalid(_))));
    assert_eq!(mock.lock().unwrap().calls_of("POST").len(), posts);

    // Deleted: at Google too; the other contacts without an address stay.
    f.people().delete_contact(&f.pool, USER, &made.id).await.unwrap();
    let id = made.id.clone();
    assert!(f.db(move |c| db::contacts::get_contact(c, &id)).await.is_none());
    let id = made2.id.clone();
    assert!(f.db(move |c| db::contacts::get_contact(c, &id)).await.is_some());
    assert!(f.db(|c| db::contacts::get_contact(c, "own-no-address")).await.is_some());
    assert_eq!(mock.lock().unwrap().calls_of("DELETE").len(), 1);

    // Deleted at Google: gone at the next sync.
    mock.lock().unwrap().remove("c3");
    f.sync().await.unwrap();
    let id = synced.id.clone();
    assert!(f.db(move |c| db::contacts::get_contact(c, &id)).await.is_none());
}

/// Google's writes the mock saw (anything but listings and reads).
fn writes(mock: &Shared) -> Vec<(String, String)> {
    mock.lock().unwrap().calls.iter().filter(|c| c.0 != "GET").map(|c| (c.0.clone(), c.1.clone())).collect()
}

async fn favourite(f: &Fixture, email: &str) -> bool {
    f.contact(email).await.unwrap().is_favorite
}

#[tokio::test]
async fn googles_starred_group_is_raves_favourite_both_ways() {
    let mut m = standard();
    m.star("c1", true, true);
    let (f, mock) = fixture(m, Some(ALL_SCOPES)).await;
    f.on().await;
    assert!(mock.lock().unwrap().calls_of("GET")[0].1["personFields"].split(',').any(|x| x == "memberships"));
    assert!(favourite(&f, "anna@work.example").await && !favourite(&f, "bo@example.com").await);
    assert!(writes(&mock).is_empty());

    // Starred in Rave: the person goes into Google's starred group, nothing else is written.
    let bo = f.contact("bo@example.com").await.unwrap();
    f.people().set_starred(&f.pool, USER, &bo.id, true).await.unwrap();
    assert!(favourite(&f, "bo@example.com").await);
    {
        let m = mock.lock().unwrap();
        assert_eq!(m.calls_of("POST").last().map(|c| (c.0.clone(), c.2.clone())), Some(("/contactGroups/starred/members:modify".into(), json!({ "resourceNamesToAdd": ["people/c2"] }))));
        assert!(starred(&m.person("c2")) && m.calls_of("PATCH").is_empty());
    }
    // Unstarred in Rave: removed from it.
    let anna = f.contact("anna@work.example").await.unwrap();
    f.people().set_starred(&f.pool, USER, &anna.id, false).await.unwrap();
    assert!(!favourite(&f, "anna@work.example").await);
    assert_eq!(mock.lock().unwrap().calls_of("POST").last().unwrap().2, json!({ "resourceNamesToRemove": ["people/c1"] }));
    assert!(!starred(&mock.lock().unwrap().person("c1")));

    // The next syncs keep them so and write nothing.
    mock.lock().unwrap().calls.clear();
    f.sync().await.unwrap();
    f.db(|c| c.execute("UPDATE card_books SET synced_at = 1", []).map(|_| ()).map_err(sql)).await;
    f.sync().await.unwrap();
    assert!(favourite(&f, "bo@example.com").await && !favourite(&f, "anna@work.example").await);
    assert!(writes(&mock).is_empty(), "{:?}", writes(&mock));

    // A change at Google wins at the next sync, with a new etag or without one.
    {
        let mut m = mock.lock().unwrap();
        m.star("c2", false, true);
        m.star("c1", true, false);
    }
    f.sync().await.unwrap();
    assert!(!favourite(&f, "bo@example.com").await, "incremental: the change");
    f.db(|c| c.execute("UPDATE card_books SET synced_at = 1", []).map(|_| ()).map_err(sql)).await;
    f.sync().await.unwrap();
    assert!(favourite(&f, "anna@work.example").await, "a full listing notices a star without a new etag");
    // A field edit does not touch the star.
    let anna = f.contact("anna@work.example").await.unwrap();
    let mut want = fields(&anna);
    want.notes = "Starred".into();
    f.people().update_contact(&f.pool, USER, &anna.id, &want).await.unwrap();
    assert!(favourite(&f, "anna@work.example").await);
    assert!(mock.lock().unwrap().calls_of("PATCH").last().unwrap().1["updatePersonFields"] == "biographies");
    // A person gone at Google: a conflict, forgotten in Rave.
    mock.lock().unwrap().people.remove("c2");
    let bo = f.contact("bo@example.com").await.unwrap();
    assert_eq!(f.people().set_starred(&f.pool, USER, &bo.id, true).await.unwrap_err(), EditError::Conflict);
    assert!(f.contact("bo@example.com").await.is_none());
}

#[tokio::test]
async fn reading_memberships_the_first_time_lists_in_full_once_and_writes_nothing() {
    let mut m = standard();
    m.star("c1", true, false);
    let (f, mock) = fixture(m, Some(ALL_SCOPES)).await;
    f.own("own-bo", "bo@example.com", "Bo", &[]).await;
    f.on().await;
    assert!(favourite(&f, "anna@work.example").await);
    assert!(favourite(&f, "bo@example.com").await, "a taken-over contact keeps its star");
    // As stored before memberships were read: no memberships, Anna not
    // starred in Rave, the book's memberships never read in full.
    f.db(|c| {
        c.execute("UPDATE card_objects SET person = json_remove(person, '$.memberships')", []).map_err(sql)?;
        c.execute("UPDATE contacts SET is_favorite = 0 WHERE email = 'anna@work.example'", []).map_err(sql)?;
        c.execute("DELETE FROM user_meta WHERE key LIKE 'google_book_starred_v118:%'", []).map(|_| ()).map_err(sql)
    })
    .await;
    let updated = f.contact("bo@example.com").await.unwrap().updated_at;
    mock.lock().unwrap().calls.clear();
    f.sync().await.unwrap();
    assert!(!mock.lock().unwrap().calls_of("GET")[0].1.contains_key("syncToken"), "in full, once");
    assert!(favourite(&f, "anna@work.example").await, "Google's star read");
    assert!(favourite(&f, "bo@example.com").await, "Rave's star kept");
    assert_eq!(f.contact("bo@example.com").await.unwrap().updated_at, updated, "an unchanged person is not stored again");
    assert!(writes(&mock).is_empty());
    mock.lock().unwrap().calls.clear();
    f.sync().await.unwrap();
    assert!(mock.lock().unwrap().calls_of("GET")[0].1.contains_key("syncToken"), "then incremental again");
    // Bo's Rave-only star stays until Google's changes.
    mock.lock().unwrap().star("c2", false, true);
    f.sync().await.unwrap();
    assert!(favourite(&f, "bo@example.com").await, "unchanged at Google: still Google's none, Rave's star stays");
    mock.lock().unwrap().star("c2", true, true);
    f.sync().await.unwrap();
    mock.lock().unwrap().star("c2", false, true);
    f.sync().await.unwrap();
    assert!(!favourite(&f, "bo@example.com").await, "unstarred at Google");
    assert!(writes(&mock).is_empty());
}

#[tokio::test]
async fn a_star_survives_contacts_switched_off_and_on() {
    let mut m = standard();
    m.star("c1", true, true);
    let (f, mock) = fixture(m, Some(ALL_SCOPES)).await;
    f.on().await;
    // Removed from Rave and back: Google's star again.
    f.people().set_enabled(&f.pool, USER, 1, false, false).await.unwrap();
    f.on().await;
    assert!(favourite(&f, "anna@work.example").await && !favourite(&f, "bo@example.com").await);
    // Unstarred at Google while off: not starred again from what Rave kept
    // in mind (Google's starred group says).
    f.people().set_enabled(&f.pool, USER, 1, false, false).await.unwrap();
    mock.lock().unwrap().star("c1", false, true);
    f.on().await;
    assert!(!favourite(&f, "anna@work.example").await, "unstarred at Google meanwhile");
}
