//! "Select all N matching" through the router (`routes::bulk_jobs`): counting
//! a folder's list and a search, the rules for deleting for good, and a job
//! started and seen through `/api/tag-jobs`. The runner is tested in
//! `crate::bulk_jobs::tests`.

use super::*;
use serde_json::json;

/// A folder of the fixture: name, flags, and its messages (sender, flags).
type Folder = (&'static str, &'static str, &'static [(&'static str, &'static str)]);

struct Env {
    _static: TempDir,
    _data: TempDir,
    app: axum::Router,
    headers: Vec<(&'static str, String)>,
    cipher: crate::folder_cipher::FolderCipher,
    mock: Arc<MockImapClient>,
    user_hash: String,
}

impl Env {
    /// INBOX: 3 unread and 2 read from bob, 1 from carol; Trash: 2; Archive: empty.
    fn new() -> Self {
        Self::for_login("alice@example.com")
    }

    /// The same fixture for another login (jobs run one at a time per user,
    /// so tests that start jobs in parallel use their own).
    fn for_login(login: &str) -> Self {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let dd = data_dir.path().to_str().unwrap().to_string();
        let config = test_config_with_imap(static_dir.path().to_str().unwrap(), &dd);
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, login);
        let user_hash = crate::auth::user_data::hash_email(login);
        provision_user_db(&dd, &user_hash);
        let rows: [Folder; 4] = [
            ("INBOX", "", &[("bob@example.com", ""), ("bob@example.com", ""), ("bob@example.com", ""), ("bob@example.com", "\\Seen"), ("bob@example.com", "\\Seen"), ("carol@example.com", "\\Seen")]),
            ("Trash", "\\Trash", &[("bob@example.com", "\\Seen"), ("bob@example.com", "\\Seen")]),
            ("Archive", "\\Archive", &[]),
            // A folder named like a trash that is not the trash.
            ("Work/Trash", "", &[("bob@example.com", "\\Seen")]),
        ];
        {
            let conn = test_open_db(&dd, &user_hash);
            for (name, flags, msgs) in rows {
                crate::db::folders::upsert_folder(&conn, UpsertFolderParams { name, delimiter: Some("/"), parent: None, flags_csv: flags, is_subscribed: true, total_count: msgs.len() as u32, unread_count: 0, uid_validity: 7, highest_modseq: 0 }).unwrap();
                for (i, (from, f)) in msgs.iter().enumerate() {
                    let uid = i as u32 + 1;
                    crate::db::messages::upsert_message(&conn, name, uid, UpsertMessageParams { message_id: None, in_reply_to: None, references_header: None, subject: "Hello", from_address: from, from_name: "", to_json: "[]", cc_json: "[]", date: "", date_epoch: i64::from(uid), flags_csv: f, size: 1, has_attachments: false, snippet: "", reaction: None }).unwrap();
                }
            }
        }
        let mock = Arc::new(MockImapClient::new().with_mailbox(&[("INBOX", 6), ("Trash", 2), ("Archive", 0), ("Work/Trash", 1)]));
        for folder in ["INBOX", "Trash", "Archive", "Work/Trash"] {
            mock.set_uid_validity(folder, 7);
        }
        let imap_client: Arc<dyn ImapClient> = mock.clone();
        let app = create_router(AppServices { config, store, imap_client, search_engine: test_search_engine(&dd), db_pool_manager: test_db_pool_manager(&dd), ..test_services("/tmp") });
        let cipher = crate::folder_cipher::FolderCipher::from_session_token(&token);
        Env { _static: static_dir, _data: data_dir, app, headers: auth_headers(&browser_id, &account_id, &token), cipher, mock, user_hash }
    }

    fn id(&self, folder: &str) -> String {
        self.cipher.encrypt(folder).to_string()
    }

    async fn send(&self, method: &str, uri: &str, body: Option<serde_json::Value>) -> (StatusCode, serde_json::Value) {
        let mut req = Request::builder()
            .method(method)
            .uri(uri)
            .header("x-requested-with", "XMLHttpRequest")
            .header("content-type", "application/json");
        for (name, value) in &self.headers {
            req = req.header(*name, value);
        }
        let body = body.map(|b| b.to_string()).unwrap_or_default();
        let response = self.app.clone().oneshot(req.body(Body::from(body)).unwrap()).await.unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null))
    }

    /// The job once it has ended (it runs in the background).
    async fn ended(&self, id: &str) -> serde_json::Value {
        for _ in 0..100 {
            let (_, body) = self.send("GET", "/api/tag-jobs", None).await;
            // The job notes its end before it leaves the running slot, so a
            // job started right after could still find the user busy.
            if let Some(job) = body["jobs"].as_array().and_then(|j| j.iter().find(|j| j["id"] == id))
                && job["state"] != "running"
                && crate::tag_jobs::running(&self.user_hash).is_none()
            {
                return job.clone();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("job {id} did not end");
    }
}

#[tokio::test]
async fn counts_a_folder_list_and_a_search() {
    let env = Env::new();
    let inbox = env.id("INBOX");
    let (status, body) = env.send("POST", "/api/bulk-jobs/count", Some(json!({ "folder": inbox }))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({ "count": 6, "capped": false }));
    let (_, body) = env.send("POST", "/api/bulk-jobs/count", Some(json!({ "folder": inbox, "list": "unread=1" }))).await;
    assert_eq!(body["count"], 3, "the list's quick filter counts");
    let (_, body) = env.send("POST", "/api/bulk-jobs/count", Some(json!({ "query": "from:bob@example.com is:read" }))).await;
    assert_eq!(body["count"], 2, "search operators count; the trash is not searched");
    let (status, _) = env.send("POST", "/api/bulk-jobs/count", Some(json!({ "folder": inbox, "list": "year=99999" }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = env.send("POST", "/api/bulk-jobs/count", Some(json!({}))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn delete_for_good_needs_a_yes_and_the_trash() {
    let env = Env::for_login("erin@example.com");
    let inbox = json!({ "folder": env.id("INBOX") });
    let trash = json!({ "folder": env.id("Trash") });
    let (status, body) = env.send("POST", "/api/bulk-jobs", Some(json!({ "set": inbox, "action": "delete", "confirmed": true }))).await;
    assert_eq!((status, body["error"]["code"].as_str()), (StatusCode::BAD_REQUEST, Some("DELETE_NOT_CONFIRMED")), "never outside the trash");
    let (status, body) = env.send("POST", "/api/bulk-jobs", Some(json!({ "set": trash, "action": "delete" }))).await;
    assert_eq!((status, body["error"]["code"].as_str()), (StatusCode::BAD_REQUEST, Some("DELETE_NOT_CONFIRMED")), "never without a yes");
    let work_trash = json!({ "folder": env.id("Work/Trash") });
    let (status, body) = env.send("POST", "/api/bulk-jobs", Some(json!({ "set": work_trash, "action": "delete", "confirmed": true, "expected": 1 }))).await;
    assert_eq!((status, body["error"]["code"].as_str()), (StatusCode::BAD_REQUEST, Some("DELETE_NOT_CONFIRMED")), "a trash by its leaf name is not the trash");
    let (status, body) = env.send("POST", "/api/bulk-jobs", Some(json!({ "set": trash, "action": "delete", "confirmed": true }))).await;
    assert_eq!((status, body["error"]["code"].as_str(), body["error"]["detail"].as_str()), (StatusCode::CONFLICT, Some("BULK_SET_CHANGED"), Some("2")), "the count the user saw is required");
    let (status, body) = env.send("POST", "/api/bulk-jobs", Some(json!({ "set": trash, "action": "delete", "confirmed": true, "expected": 3 }))).await;
    assert_eq!((status, body["error"]["detail"].as_str()), (StatusCode::CONFLICT, Some("2")), "not the set the user agreed to");
    let (status, body) = env.send("POST", "/api/bulk-jobs", Some(json!({ "set": trash, "action": "delete", "confirmed": true, "expected": 2 }))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["total"], 2);
    let job = env.ended(body["job_id"].as_str().unwrap()).await;
    assert_eq!((job["kind"].as_str(), job["state"].as_str(), job["done"].as_u64()), (Some("bulk:delete"), Some("done"), Some(2)));
    assert_eq!(job["undoable"], false);
}

#[tokio::test]
async fn archive_a_search_then_undo() {
    let env = Env::new();
    let set = json!({ "query": "from:bob@example.com" });
    let (status, body) = env.send("POST", "/api/bulk-jobs", Some(json!({ "set": set, "action": "archive" }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "a move needs its destination: {body}");
    let (status, body) = env.send("POST", "/api/bulk-jobs", Some(json!({ "set": set, "action": "archive", "to": env.id("Archive") }))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["total"], 5);
    let id = body["job_id"].as_str().unwrap().to_string();
    let job = env.ended(&id).await;
    assert_eq!((job["state"].as_str(), job["done"].as_u64(), job["title"].as_str()), (Some("done"), Some(5), Some("Archive")));
    assert_eq!(job["undoable"], true);
    assert_eq!((job["undo_count"].as_u64(), job["moved"].as_u64()), (Some(5), Some(5)));

    let (status, body) = env.send("POST", &format!("/api/tag-jobs/{id}/undo"), Some(json!({}))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["total"], 5);
    let undo = env.ended(body["job_id"].as_str().unwrap()).await;
    assert_eq!((undo["kind"].as_str(), undo["state"].as_str(), undo["done"].as_u64()), (Some("bulk:undo"), Some("done"), Some(5)));
    let (status, _) = env.send("POST", &format!("/api/tag-jobs/{id}/undo"), Some(json!({}))).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "undone once");
}

#[tokio::test]
async fn mbox_export_takes_the_whole_matching_set() {
    let env = Env::new();
    let (status, body) = env.send("POST", "/api/export/mbox", Some(json!({ "kind": "matching", "set": { "query": "from:bob@example.com" } }))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["count"], 5, "the search's matches, not only the loaded rows");
    assert!(body["fileName"].as_str().unwrap().starts_with("search"), "{body}");
    let (_, body) = env.send("POST", "/api/export/mbox", Some(json!({ "kind": "matching", "set": { "folder": env.id("INBOX"), "list": "unread=1" } }))).await;
    assert_eq!(body["count"], 3, "a folder's list with its filters");
    let (status, _) = env.send("POST", "/api/export/mbox", Some(json!({ "kind": "matching", "set": { "query": "from:nobody@example.com" } }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_whole_folder_counts_on_the_server() {
    let env = Env::new();
    let (status, body) = env.send("POST", "/api/bulk-jobs/count", Some(json!({ "folder": env.id("Trash") }))).await;
    assert_eq!((status, body["count"].as_u64()), (StatusCode::OK, Some(2)));
    let (_, body) = env.send("POST", "/api/bulk-jobs/count", Some(json!({ "folder": env.id("Archive") }))).await;
    assert_eq!(body["count"], 0);
}

#[tokio::test]
async fn a_renumbered_folder_stops_the_start_and_the_undo() {
    let env = Env::for_login("dave@example.com");
    let inbox = json!({ "folder": env.id("INBOX"), "list": "unread=1" });
    env.mock.set_uid_validity("INBOX", 8);
    let (status, body) = env.send("POST", "/api/bulk-jobs", Some(json!({ "set": inbox, "action": "archive", "to": env.id("Archive") }))).await;
    assert_eq!((status, body["error"]["code"].as_str(), body["error"]["detail"].as_str()), (StatusCode::CONFLICT, Some("BULK_FOLDER_RENUMBERED"), Some("INBOX")));
    assert!(env.mock.moves.lock().unwrap().is_empty());

    env.mock.set_uid_validity("INBOX", 7);
    let (status, body) = env.send("POST", "/api/bulk-jobs", Some(json!({ "set": inbox, "action": "archive", "to": env.id("Archive"), "expected": 3 }))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let id = body["job_id"].as_str().unwrap().to_string();
    assert_eq!(env.ended(&id).await["state"], "done");
    // The archive was renumbered since: its UIDs name other messages now.
    env.mock.set_uid_validity("Archive", 9);
    let (status, body) = env.send("POST", &format!("/api/tag-jobs/{id}/undo"), Some(json!({}))).await;
    assert_eq!((status, body["error"]["code"].as_str()), (StatusCode::CONFLICT, Some("BULK_FOLDER_RENUMBERED")));
    assert_eq!(env.mock.moves.lock().unwrap().len(), 1, "nothing moved back");
}

#[tokio::test]
async fn a_filter_counts_and_runs_over_the_mail_it_matches() {
    let env = Env::for_login("frank@example.com");
    let bob = json!({ "rule": { "conditions": [{ "field": "from", "op": "contains", "value": "bob@" }], "match_mode": "all" } });
    let (status, body) = env.send("POST", "/api/bulk-jobs/count", Some(bob.clone())).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["count"], 5, "bob's in INBOX; not the trash (nor a folder named like one)");
    let domain = json!({ "query": "is:unread", "rule": { "conditions": [{ "field": "from", "op": "domain_equals", "value": "example.com" }] } });
    let (_, body) = env.send("POST", "/api/bulk-jobs/count", Some(domain)).await;
    assert_eq!(body["count"], 3, "within the search's results");
    let (status, _) = env.send("POST", "/api/bulk-jobs/count", Some(json!({ "rule": { "conditions": [] } }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "no conditions take nothing");
    let empty = json!({ "rule": { "conditions": [{ "field": "from", "op": "contains", "value": " " }] } });
    let (status, _) = env.send("POST", "/api/bulk-jobs/count", Some(empty)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "an empty value would take every message");
    let (status, _) = env.send("POST", "/api/bulk-jobs/count", Some(json!({ "folder": env.id("INBOX"), "rule": bob["rule"] }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let forward = json!([{ "action_type": "forward", "action_value": "carol@example.com" }]);
    let (status, _) = env.send("POST", "/api/bulk-jobs", Some(json!({ "set": bob, "action": "filter", "actions": forward }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "old mail is not forwarded");
    let nowhere = json!([{ "action_type": "move", "action_value": "Nowhere" }]);
    let (status, _) = env.send("POST", "/api/bulk-jobs", Some(json!({ "set": bob, "action": "filter", "actions": nowhere }))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let actions = json!([
        { "action_type": "mark_read", "action_value": null },
        { "action_type": "forward", "action_value": "carol@example.com" },
        { "action_type": "move", "action_value": "Archive" },
    ]);
    let (status, body) = env.send("POST", "/api/bulk-jobs", Some(json!({ "set": bob, "action": "filter", "actions": actions, "filter_name": "Bob", "expected": 5 }))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["total"], 5);
    let job = env.ended(body["job_id"].as_str().unwrap()).await;
    assert_eq!((job["kind"].as_str(), job["state"].as_str(), job["done"].as_u64(), job["title"].as_str()), (Some("bulk:filter"), Some("done"), Some(5), Some("Bob")));
    assert_eq!(job["undoable"], true);
    assert_eq!(env.mock.moves.lock().unwrap().len(), 1, "one batch from INBOX into Archive");
}

/// "Filter messages like this" on a colleague's mail, anyone at the user's
/// own domain → Archive, "Also apply": only the inbox is taken, as the
/// filter only ever sees new mail there; the user's sent mail, drafts and own
/// copies stay. A search's `in:` folder counts, and the count is the job's.
#[tokio::test]
async fn a_filter_applied_now_takes_only_what_it_would_have_seen() {
    let env = Env::for_login("zoe@example.com");
    // The login's own mail: in Sent, Drafts and a copy in the inbox.
    {
        let dd = env._data.path().to_str().unwrap().to_string();
        let conn = test_open_db(&dd, &env.user_hash);
        let own = "Zoe@example.com";
        for (name, flags, n) in [("Sent", "\\Sent", 2u32), ("Drafts", "\\Drafts", 1)] {
            crate::db::folders::upsert_folder(&conn, UpsertFolderParams { name, delimiter: Some("/"), parent: None, flags_csv: flags, is_subscribed: true, total_count: n, unread_count: 0, uid_validity: 7, highest_modseq: 0 }).unwrap();
            for uid in 1..=n {
                crate::db::messages::upsert_message(&conn, name, uid, UpsertMessageParams { message_id: None, in_reply_to: None, references_header: None, subject: "Hello", from_address: own, from_name: "", to_json: "[]", cc_json: "[]", date: "", date_epoch: i64::from(uid), flags_csv: "\\Seen", size: 1, has_attachments: false, snippet: "", reaction: None }).unwrap();
            }
        }
        crate::db::messages::upsert_message(&conn, "INBOX", 7, UpsertMessageParams { message_id: None, in_reply_to: None, references_header: None, subject: "Note to self", from_address: own, from_name: "", to_json: "[]", cc_json: "[]", date: "", date_epoch: 7, flags_csv: "", size: 1, has_attachments: false, snippet: "", reaction: None }).unwrap();
    }
    for folder in ["Sent", "Drafts"] {
        env.mock.set_uid_validity(folder, 7);
    }
    let domain = json!({ "conditions": [{ "field": "from", "op": "domain_equals", "value": "example.com" }], "match_mode": "all" });
    let set = json!({ "rule": domain });
    let (status, body) = env.send("POST", "/api/bulk-jobs/count", Some(set.clone())).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["count"], 6, "bob's and carol's in INBOX; not Sent, Drafts or the note to self");
    let (_, body) = env.send("POST", "/api/bulk-jobs/count", Some(json!({ "query": "in:Sent", "rule": domain }))).await;
    assert_eq!(body["count"], 0, "a folder the search names, still never the user's own mail");
    let (_, body) = env.send("POST", "/api/bulk-jobs/count", Some(json!({ "query": "from:Zoe@example.com", "as_filter": true }))).await;
    assert_eq!(body["count"], 0, "a search's results as a filter's: the own address takes nothing");
    let (_, body) = env.send("POST", "/api/bulk-jobs/count", Some(json!({ "query": "Hello", "as_filter": true }))).await;
    assert_eq!(body["count"], 6, "a search's results as a filter's: the inbox only");

    let actions = json!([{ "action_type": "move", "action_value": "Archive" }]);
    // An older client's plain search: the filter action still takes only the inbox.
    let (status, body) = env.send("POST", "/api/bulk-jobs", Some(json!({ "set": { "query": "Hello" }, "action": "filter", "actions": actions, "expected": 9 }))).await;
    assert_eq!((status, body["error"]["detail"].as_str()), (StatusCode::CONFLICT, Some("6")), "{body}");
    let (status, body) = env.send("POST", "/api/bulk-jobs", Some(json!({ "set": set, "action": "filter", "actions": actions, "filter_name": "Example", "expected": 6 }))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["total"], 6);
    let job = env.ended(body["job_id"].as_str().unwrap()).await;
    assert_eq!((job["state"].as_str(), job["done"].as_u64()), (Some("done"), Some(6)), "{job}");
    let moves = env.mock.moves.lock().unwrap();
    assert_eq!(moves.len(), 1, "one batch: {moves:?}");
    assert_eq!((moves[0].0.as_str(), moves[0].1.len(), moves[0].2.as_str()), ("INBOX", 6, "Archive"));
}
