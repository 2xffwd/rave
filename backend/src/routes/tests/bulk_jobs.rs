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
}

impl Env {
    /// INBOX: 3 unread and 2 read from bob, 1 from carol; Trash: 2; Archive: empty.
    fn new() -> Self {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let dd = data_dir.path().to_str().unwrap().to_string();
        let config = test_config_with_imap(static_dir.path().to_str().unwrap(), &dd);
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, "alice@example.com");
        let user_hash = crate::auth::user_data::hash_email("alice@example.com");
        provision_user_db(&dd, &user_hash);
        let rows: [Folder; 3] = [
            ("INBOX", "", &[("bob@example.com", ""), ("bob@example.com", ""), ("bob@example.com", ""), ("bob@example.com", "\\Seen"), ("bob@example.com", "\\Seen"), ("carol@example.com", "\\Seen")]),
            ("Trash", "\\Trash", &[("bob@example.com", "\\Seen"), ("bob@example.com", "\\Seen")]),
            ("Archive", "\\Archive", &[]),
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
        let mock = Arc::new(MockImapClient::new().with_mailbox(&[("INBOX", 6), ("Trash", 2), ("Archive", 0)]));
        let imap_client: Arc<dyn ImapClient> = mock;
        let app = create_router(AppServices { config, store, imap_client, search_engine: test_search_engine(&dd), db_pool_manager: test_db_pool_manager(&dd), ..test_services("/tmp") });
        let cipher = crate::folder_cipher::FolderCipher::from_session_token(&token);
        Env { _static: static_dir, _data: data_dir, app, headers: auth_headers(&browser_id, &account_id, &token), cipher }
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
            if let Some(job) = body["jobs"].as_array().and_then(|j| j.iter().find(|j| j["id"] == id))
                && job["state"] != "running"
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
    let env = Env::new();
    let inbox = json!({ "folder": env.id("INBOX") });
    let trash = json!({ "folder": env.id("Trash") });
    let (status, body) = env.send("POST", "/api/bulk-jobs", Some(json!({ "set": inbox, "action": "delete", "confirmed": true }))).await;
    assert_eq!((status, body["error"]["code"].as_str()), (StatusCode::BAD_REQUEST, Some("DELETE_NOT_CONFIRMED")), "never outside the trash");
    let (status, body) = env.send("POST", "/api/bulk-jobs", Some(json!({ "set": trash, "action": "delete" }))).await;
    assert_eq!((status, body["error"]["code"].as_str()), (StatusCode::BAD_REQUEST, Some("DELETE_NOT_CONFIRMED")), "never without a yes");
    let (status, body) = env.send("POST", "/api/bulk-jobs", Some(json!({ "set": trash, "action": "delete", "confirmed": true }))).await;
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
