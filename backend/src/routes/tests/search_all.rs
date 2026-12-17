//! `/api/search/all` (global search, issue #116) through the router: the
//! groups in their order, each product's own rules (Files off, mail-only
//! operators), a session needed, and a slow product left out while the
//! others answer.

use super::*;
use serde_json::json;

struct Env {
    _data: TempDir,
    _static: TempDir,
    hash: String,
    app: Router,
    auth: (String, String, String),
}

/// Each test its own user: a slow product is set per user.
fn env(user: &str, files: bool) -> Env {
    let data = TempDir::new().unwrap();
    let static_dir = setup_static_dir();
    let data_path = data.path().to_str().unwrap().to_string();
    let mut config = (*test_config_with_imap(static_dir.path().to_str().unwrap(), &data_path)).clone();
    config.files_enabled = files;
    let store = test_store();
    let auth = setup_test_account(&store, user);
    let hash = crate::auth::user_data::hash_email(user);
    provision_user_db(&data_path, &hash);
    {
        let conn = test_open_db(&data_path, &hash);
        crate::db::folders::upsert_folder(&conn, UpsertFolderParams { name: "INBOX", delimiter: None, parent: None, flags_csv: "", is_subscribed: true, total_count: 0, unread_count: 0, uid_validity: 0, highest_modseq: 0 })
            .unwrap();
        for (uid, subject) in [(1, "Budget for the picnic"), (2, "Lunch on Friday"), (3, "Picnic photos")] {
            crate::db::messages::upsert_message(&conn, "INBOX", uid, UpsertMessageParams { message_id: None, in_reply_to: None, references_header: None, subject, from_address: "bob@example.com", from_name: "Bob", to_json: "[]", cc_json: "[]", date: "2026-01-01", date_epoch: 1_767_225_600 + i64::from(uid), flags_csv: "", size: 0, has_attachments: false, snippet: "", reaction: None })
                .unwrap();
        }
    }
    let services = AppServices {
        config: Arc::new(config),
        store,
        imap_client: Arc::new(MockImapClient::new()),
        search_engine: test_search_engine(&data_path),
        db_pool_manager: test_db_pool_manager(&data_path),
        ..test_services("/tmp")
    };
    let app = create_router(services);
    Env { _data: data, _static: static_dir, hash, app, auth }
}

impl Env {
    async fn call(&self, method: &str, uri: &str, body: Option<serde_json::Value>) -> (StatusCode, serde_json::Value) {
        let auth = (self.auth.0.as_str(), self.auth.1.as_str(), self.auth.2.as_str());
        send_json(self.app.clone(), method, uri, body.map(|b| b.to_string()), auth).await
    }

    async fn seed(&self) {
        let (status, v) = self.call("POST", "/api/contacts", Some(json!({ "email": "carol@example.com", "name": "Carol Picnic" }))).await;
        assert!(status.is_success(), "{v}");
        let (status, v) = self.call("POST", "/api/calendar/events", Some(json!({ "title": "Picnic in the park", "start_time": "2030-06-01T12:00:00", "end_time": "2030-06-01T15:00:00" }))).await;
        assert!(status.is_success(), "{v}");
        let (_, v) = self.call("GET", "/api/tasks/lists", None).await;
        let list = v["lists"][0]["id"].as_i64().unwrap();
        let (status, t) = self.call("POST", "/api/tasks", Some(json!({ "list_id": list, "title": "Book the train", "notes": "for the picnic" }))).await;
        assert_eq!(status, StatusCode::CREATED, "{t}");
        let (status, t) = self.call("POST", "/api/tasks", Some(json!({ "list_id": list, "title": "Call the venue" }))).await;
        assert_eq!(status, StatusCode::CREATED, "{t}");
        let id = t["id"].as_str().unwrap();
        let (status, c) = self.call("POST", &format!("/api/tasks/{id}/comments"), Some(json!({ "body": "Ask whether a picnic is allowed" }))).await;
        assert!(status.is_success(), "{c}");
        for (title, done) in [("Buy picnic blanket", true), ("Pack the picnic basket", false)] {
            let (status, t) = self.call("POST", "/api/tasks", Some(json!({ "list_id": list, "title": title }))).await;
            assert_eq!(status, StatusCode::CREATED, "{t}");
            if done {
                let id = t["id"].as_str().unwrap();
                self.call("PATCH", &format!("/api/tasks/{id}"), Some(json!({ "completed": true }))).await;
            }
        }
    }
}

fn group<'a>(v: &'a serde_json::Value, kind: &str) -> &'a serde_json::Value {
    v["groups"].as_array().unwrap().iter().find(|g| g["kind"] == kind).unwrap_or_else(|| panic!("no {kind} group in {v}"))
}

fn titles(g: &serde_json::Value, key: &str) -> Vec<String> {
    g["items"].as_array().unwrap().iter().map(|i| i[key].as_str().unwrap_or_default().to_string()).collect()
}

#[tokio::test]
async fn every_product_is_searched_and_grouped_in_order() {
    let e = env("alice@example.com", true);
    e.seed().await;
    let (status, folder) = e.call("POST", "/api/files/folders", Some(json!({ "name": "Picnic plans" }))).await;
    assert!(status.is_success(), "{folder}");
    for (title, body) in [("Picnic menu", "sandwiches"), ("Weekend", "a picnic by the lake"), ("Unrelated", "nothing here")] {
        let (status, n) = e.call("POST", "/api/notebook/notes", Some(json!({ "title": title, "body": body }))).await;
        assert_eq!(status, StatusCode::CREATED, "{n}");
    }

    let (status, v) = e.call("GET", "/api/search/all?q=picnic", None).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["query"], "picnic");
    let kinds: Vec<&str> = v["groups"].as_array().unwrap().iter().map(|g| g["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["mail", "chat", "files", "contacts", "calendar", "tasks", "notes"]);

    let mail = group(&v, "mail");
    assert_eq!(mail["status"], "ok");
    assert_eq!(titles(mail, "subject"), ["Picnic photos", "Budget for the picnic"], "newest first, mail only");
    assert!(mail["items"][0]["folder_id"].as_str().is_some_and(|f| !f.is_empty()), "the folder id for this session");
    // No chat index for this user: chat is off, not empty.
    assert_eq!(group(&v, "chat")["status"], "off");
    let files = group(&v, "files");
    assert_eq!((files["status"].as_str(), files["total"].as_u64()), (Some("ok"), Some(1)));
    assert_eq!(titles(files, "name"), ["Picnic plans"]);
    assert_eq!(titles(group(&v, "contacts"), "name"), ["Carol Picnic"]);
    assert_eq!(titles(group(&v, "calendar"), "title"), ["Picnic in the park"]);
    let tasks = group(&v, "tasks");
    assert_eq!(
        titles(tasks, "title"),
        ["Pack the picnic basket", "Book the train", "Call the venue", "Buy picnic blanket"],
        "open cards first, a title match first; notes and comments found too; done cards last"
    );
    assert_eq!(tasks["total"], 4);
    assert!(titles(tasks, "list_name").iter().all(|n| !n.is_empty()), "each with its list's name");
    let notes = group(&v, "notes");
    assert_eq!((notes["status"].as_str(), notes["total"].as_u64()), (Some("ok"), Some(2)));
    assert_eq!(titles(notes, "title"), ["Picnic menu", "Weekend"], "a title match first");

    // The limit is per group.
    let (_, v) = e.call("GET", "/api/search/all?q=picnic&limit=1", None).await;
    assert_eq!(titles(group(&v, "mail"), "subject"), ["Picnic photos"]);
    assert_eq!(titles(group(&v, "tasks"), "title").len(), 1);

    // Each product's own syntax: a mail operator narrows the mail.
    let (_, v) = e.call("GET", "/api/search/all?q=subject%3Abudget", None).await;
    assert_eq!(titles(group(&v, "mail"), "subject"), ["Budget for the picnic"]);
}

#[tokio::test]
async fn files_are_off_unless_enabled_and_a_session_is_needed() {
    let e = env("bob@example.com", false);
    let (status, v) = e.call("GET", "/api/search/all?q=picnic", None).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    let files = group(&v, "files");
    assert_eq!((files["status"].as_str(), files["items"].as_array().unwrap().len()), (Some("off"), 0));

    let req = Request::builder().uri("/api/search/all?q=picnic").header("x-requested-with", "XMLHttpRequest").body(Body::empty()).unwrap();
    assert_eq!(e.app.clone().oneshot(req).await.unwrap().status(), StatusCode::UNAUTHORIZED);

    let (status, _) = e.call("GET", "/api/search/all?q=%20%20", None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let long = "a".repeat(1001);
    let (status, _) = e.call("GET", &format!("/api/search/all?q={long}"), None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_slow_product_times_out_and_the_others_still_answer() {
    let e = env("carol@example.com", true);
    e.seed().await;
    crate::routes::search_all::SLOW.lock().unwrap().push((e.hash.clone(), crate::routes::search_all::Kind::Mail));
    let started = std::time::Instant::now();
    let (status, v) = e.call("GET", "/api/search/all?q=picnic", None).await;
    crate::routes::search_all::SLOW.lock().unwrap().retain(|(u, _)| *u != e.hash);
    assert_eq!(status, StatusCode::OK, "{v}");
    assert!(started.elapsed() < crate::routes::search_all::SOURCE_BUDGET * 2, "not held up by the slow one");
    let mail = group(&v, "mail");
    assert_eq!((mail["status"].as_str(), mail["items"].as_array().unwrap().len()), (Some("timeout"), 0));
    assert_eq!(group(&v, "contacts")["status"], "ok");
    assert_eq!(titles(group(&v, "tasks"), "title").len(), 4, "partial results");
}
