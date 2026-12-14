//! Filter suggestions (#89) through the router: the user's moves and tags
//! are counted and the answer carries the suggestion; standard folders, a
//! tag the message had, and AI agents' sessions are not counted; Settings →
//! Filters' switch and dismissed senders. The rules are tested in
//! `crate::filter_suggest::tests`.

use super::*;
use serde_json::json;

struct Env {
    _static: TempDir,
    _data: TempDir,
    dd: String,
    app: axum::Router,
    headers: Vec<(&'static str, String)>,
    cipher: crate::folder_cipher::FolderCipher,
    user_hash: String,
    next_uid: std::cell::Cell<u32>,
}

impl Env {
    fn new(login: &str) -> Self {
        let static_dir = setup_static_dir();
        let data_dir = TempDir::new().unwrap();
        let dd = data_dir.path().to_str().unwrap().to_string();
        let config = test_config_with_imap(static_dir.path().to_str().unwrap(), &dd);
        let store = test_store();
        let (browser_id, account_id, token) = setup_test_account(&store, login);
        let user_hash = crate::auth::user_data::hash_email(login);
        provision_user_db(&dd, &user_hash);
        {
            let conn = test_open_db(&dd, &user_hash);
            for (name, flags) in [("INBOX", ""), ("Archive", "\\Archive"), ("Receipts", ""), ("Sent", "\\Sent"), ("Project", "")] {
                crate::db::folders::upsert_folder(&conn, UpsertFolderParams { name, delimiter: Some("/"), parent: None, flags_csv: flags, is_subscribed: true, total_count: 0, unread_count: 0, uid_validity: 7, highest_modseq: 0 }).unwrap();
            }
        }
        let imap_client: Arc<dyn ImapClient> = Arc::new(MockImapClient::new());
        let app = create_router(AppServices { config, store, imap_client, search_engine: test_search_engine(&dd), db_pool_manager: test_db_pool_manager(&dd), ..test_services("/tmp") });
        let cipher = crate::folder_cipher::FolderCipher::from_session_token(&token);
        Env { _static: static_dir, _data: data_dir, dd, app, headers: auth_headers(&browser_id, &account_id, &token), cipher, user_hash, next_uid: 1.into() }
    }

    fn id(&self, folder: &str) -> String {
        self.cipher.encrypt(folder).to_string()
    }

    /// A new message from `from` in the inbox; its UID.
    fn arrive(&self, from: &str) -> u32 {
        let uid = self.next_uid.get();
        self.next_uid.set(uid + 1);
        let conn = test_open_db(&self.dd, &self.user_hash);
        crate::db::messages::upsert_message(&conn, "INBOX", uid, UpsertMessageParams { message_id: None, in_reply_to: None, references_header: None, subject: "Hello", from_address: from, from_name: "", to_json: "[]", cc_json: "[]", date: "", date_epoch: i64::from(uid), flags_csv: "\\Seen", size: 1, has_attachments: false, snippet: "", reaction: None }).unwrap();
        uid
    }

    fn learned(&self) -> i64 {
        let conn = test_open_db(&self.dd, &self.user_hash);
        conn.query_row("SELECT COUNT(*) FROM filter_learning", [], |r| r.get(0)).unwrap()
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

    async fn move_one(&self, from: &str, to: &str) -> serde_json::Value {
        let uid = self.arrive(from);
        let (status, body) = self
            .send("POST", "/api/messages/move", Some(json!({ "from_folder": self.id("INBOX"), "to_folder": self.id(to), "uid": uid })))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }
}

#[tokio::test]
async fn the_third_move_to_the_same_folder_suggests_a_filter() {
    let env = Env::new("alice@example.com");
    assert!(env.move_one("news@shop.example", "Receipts").await.get("filter_suggestion").is_none());
    assert!(env.move_one("News@Shop.example", "Receipts").await.get("filter_suggestion").is_none());
    // Several at once count once.
    let uids = [env.arrive("news@shop.example"), env.arrive("news@shop.example")];
    let (status, body) = env
        .send("POST", "/api/messages/move/bulk", Some(json!({ "from_folder": env.id("INBOX"), "to_folder": env.id("Receipts"), "uids": uids })))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["filter_suggestion"],
        json!({ "key": "news@shop.example", "by_domain": false, "sender": "news@shop.example", "kind": "folder", "target": "Receipts", "count": 3 })
    );
    // Shown once: not on every move after it.
    assert!(env.move_one("news@shop.example", "Receipts").await.get("filter_suggestion").is_none());
}

#[tokio::test]
async fn standard_folders_and_agents_are_not_counted() {
    let env = Env::new("bob@example.com");
    for _ in 0..3 {
        assert!(env.move_one("news@shop.example", "Archive").await.get("filter_suggestion").is_none());
    }
    assert_eq!(env.learned(), 0, "archiving is not filing");

    // An AI agent's session (MCP): neither read nor counted.
    let config = test_config_with_imap("/tmp", &env.dd);
    let pool = test_db_pool_manager(&env.dd);
    let agent = crate::auth::session::AccountSession {
        account_id: format!("{}tok", crate::auth::session::AGENT_ACCOUNT_PREFIX),
        email: "bob@example.com".into(),
        password: String::new(),
        user_hash: env.user_hash.clone(),
        imap_host: String::new(),
        imap_port: 993,
        imap_tls: true,
        smtp_host: String::new(),
        smtp_port: 587,
        smtp_tls: true,
        last_accessed: std::time::Instant::now(),
        timeout_override: None,
        folder_key: [0; 32],
        auth_method: crate::auth::session::AuthMethod::Password,
    };
    assert!(agent.is_agent());
    let uid = env.arrive("news@shop.example");
    assert!(crate::routes::filter_suggestions::senders_of(&agent, &pool, vec![(uid, "INBOX".into())], None).await.is_empty());
    for _ in 0..3 {
        let s = crate::routes::filter_suggestions::after_user_action(
            &agent,
            &config,
            &pool,
            vec!["news@shop.example".into()],
            crate::filter_suggest::Kind::Folder,
            "Receipts".into(),
        )
        .await;
        assert!(s.is_none());
    }
    assert_eq!(env.learned(), 0, "agents' moves are not the user's habits");
}

#[tokio::test]
async fn tags_count_when_the_message_did_not_have_it() {
    let env = Env::new("carol@example.com");
    let (_, tag) = env.send("POST", "/api/tags", Some(json!({ "name": "Shopping" }))).await;
    let tag = tag["id"].as_str().unwrap().to_string();
    let tag_one = |uid: u32| {
        let env = &env;
        let tag = tag.clone();
        async move {
            let (status, body) = env
                .send("POST", &format!("/api/tags/{tag}/messages"), Some(json!({ "message_uid": uid, "message_folder": env.id("INBOX") })))
                .await;
            assert_eq!(status, StatusCode::OK, "{body}");
            body
        }
    };
    let first = env.arrive("news@shop.example");
    assert!(tag_one(first).await.get("filter_suggestion").is_none());
    // Tagged again: not counted.
    assert!(tag_one(first).await.get("filter_suggestion").is_none());
    assert!(tag_one(first).await.get("filter_suggestion").is_none());
    assert!(tag_one(env.arrive("news@shop.example")).await.get("filter_suggestion").is_none());
    let messages = json!([{ "uid": env.arrive("news@shop.example"), "folder": env.id("INBOX") }]);
    let (status, body) = env.send("POST", &format!("/api/tags/{tag}/messages/bulk"), Some(json!({ "messages": messages }))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["filter_suggestion"]["kind"], "tag");
    assert_eq!(body["filter_suggestion"]["target"], tag.as_str());
    assert_eq!(body["filter_suggestion"]["count"], 3);
}

#[tokio::test]
async fn an_existing_filter_means_no_suggestion() {
    let env = Env::new("dave@example.com");
    let rule = json!({
        "name": "Shop",
        "conditions": [{ "field": "from", "op": "domain_equals", "value": "shop.example" }],
        "actions": [{ "action_type": "move", "action_value": "Receipts" }],
    });
    let (status, body) = env.send("POST", "/api/filters", Some(rule)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    for _ in 0..4 {
        assert!(env.move_one("news@shop.example", "Receipts").await.get("filter_suggestion").is_none());
    }
}

#[tokio::test]
async fn settings_switch_and_dismissed_senders() {
    let env = Env::new("erin@example.com");
    let (status, body) = env.send("GET", "/api/filters/suggestions", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({ "enabled": true, "dismissed": [] }));

    let (status, body) = env.send("POST", "/api/filters/suggestions/dismissed", Some(json!({ "key": "News@Shop.example" }))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["dismissed"][0]["key"], "news@shop.example");
    for _ in 0..3 {
        assert!(env.move_one("news@shop.example", "Receipts").await.get("filter_suggestion").is_none());
    }
    let (_, body) = env.send("POST", "/api/filters/suggestions/dismissed/remove", Some(json!({ "key": "news@shop.example" }))).await;
    assert_eq!(body["dismissed"], json!([]));
    assert!(env.move_one("news@shop.example", "Receipts").await.get("filter_suggestion").is_some());

    let (status, _) = env.send("POST", "/api/filters/suggestions/dismissed", Some(json!({ "key": " " }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Never ask: off, and what was counted is forgotten.
    let (status, body) = env.send("PUT", "/api/filters/suggestions", Some(json!({ "enabled": false }))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["enabled"], false);
    assert_eq!(env.learned(), 0);
    env.move_one("news@shop.example", "Receipts").await;
    assert_eq!(env.learned(), 0, "nothing is counted while off");
}

/// The user files their own sent mail into a project folder: no filter on
/// their own address is suggested, nor on their own domain (which would take
/// their own mail too), and moves out of Sent are not counted at all.
#[tokio::test]
async fn the_users_own_mail_is_no_habit() {
    let env = Env::new("carol@example.com");
    // Their own copies in the inbox (a note to self, a Bcc).
    for _ in 0..3 {
        assert!(env.move_one("Carol@example.com", "Project").await.get("filter_suggestion").is_none());
    }
    assert_eq!(env.learned(), 0, "the user's own address is not counted");
    // Out of Sent.
    for uid in 100..103u32 {
        let conn = test_open_db(&env.dd, &env.user_hash);
        crate::db::messages::upsert_message(&conn, "Sent", uid, UpsertMessageParams { message_id: None, in_reply_to: None, references_header: None, subject: "Plan", from_address: "someone@example.org", from_name: "", to_json: "[]", cc_json: "[]", date: "", date_epoch: i64::from(uid), flags_csv: "\\Seen", size: 1, has_attachments: false, snippet: "", reaction: None }).unwrap();
        drop(conn);
        let (status, body) = env
            .send("POST", "/api/messages/move", Some(json!({ "from_folder": env.id("Sent"), "to_folder": env.id("Project"), "uid": uid })))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(body.get("filter_suggestion").is_none(), "{body}");
    }
    assert_eq!(env.learned(), 0, "moves out of Sent are not counted");

    // Two colleagues at the user's own domain: each sender, never the domain.
    let mut suggested = Vec::new();
    for from in ["dave@example.com", "erin@example.com", "dave@example.com", "erin@example.com", "dave@example.com", "erin@example.com"] {
        if let Some(s) = env.move_one(from, "Project").await.get("filter_suggestion") {
            suggested.push(s.clone());
        }
    }
    assert!(!suggested.is_empty());
    assert!(suggested.iter().all(|s| s["by_domain"] == false), "{suggested:?}");
}
