//! Settings → Webhooks (`routes::webhooks`) through the router: re-authentication,
//! the secret shown once, what the list never shows, URL policy, limits,
//! rotation and deletion. Delivery is tested in `crate::webhooks::tests`.

use super::second_factor::{Env, USER, code};
use super::*;
use serde_json::json;

fn create_body(url: &str) -> serde_json::Value {
    json!({ "name": "Home", "url": url, "events": ["message.received"] })
}

#[tokio::test]
async fn creating_needs_reauth_and_shows_the_secret_once() {
    crate::webhooks::install_for_tests();
    let env = Env::new().await;
    let plain = env.plain_session(USER);
    let (status, body) = env.send("POST", "/api/webhooks", Some(&plain), Some(create_body("https://hooks.example.com/in/SECRETPATH"))).await;
    assert_eq!((status, code(&body)), (StatusCode::UNAUTHORIZED, "REAUTH_REQUIRED"), "{body}");

    let auth = env.session(USER);
    let (status, body) = env.send("POST", "/api/webhooks", Some(&auth), Some(create_body("https://hooks.example.com/in/SECRETPATH"))).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let secret = body["secret"].as_str().unwrap();
    assert!(secret.starts_with("whsec_"));
    assert_eq!(body["webhook"]["target"], "https://hooks.example.com");
    assert_eq!(body["webhook"]["scopes"], json!(["mail.read"]));

    let (status, list) = env.send("GET", "/api/webhooks", Some(&plain), None).await;
    assert_eq!(status, StatusCode::OK);
    let text = list.to_string();
    assert!(!text.contains("SECRETPATH"), "the URL's path is never shown again");
    assert!(!text.contains(secret), "nor the secret");
    assert_eq!(list["webhooks"].as_array().unwrap().len(), 1);
    assert_eq!(list["max"], crate::webhooks::MAX_PER_USER);

    // Stored sealed.
    let conn = env.db(USER);
    let sealed: Vec<u8> = conn.query_row("SELECT url_sealed FROM webhooks", [], |r| r.get(0)).unwrap();
    assert!(!String::from_utf8_lossy(&sealed).contains("SECRETPATH"));
}

#[tokio::test]
async fn refused_addresses_and_bad_input() {
    crate::webhooks::install_for_tests();
    let env = Env::new().await;
    let auth = env.session(USER);
    for (url, detail) in [
        ("http://hooks.example.com/x", "http_not_allowed"),
        ("https://10.1.2.3/x", "refused"),
        ("https://169.254.169.254/latest", "refused"),
        ("ftp://hooks.example.com/", "bad_url"),
        ("https://user:pw@hooks.example.com/", "bad_url"),
    ] {
        let (status, body) = env.send("POST", "/api/webhooks", Some(&auth), Some(create_body(url))).await;
        assert_eq!((status, code(&body)), (StatusCode::BAD_REQUEST, "WEBHOOK_URL_REFUSED"), "{url}: {body}");
        assert_eq!(body["error"]["detail"], detail, "{url}");
    }
    // Listed for the tests: 127.0.0.1 over plain http.
    let (status, body) = env.send("POST", "/api/webhooks", Some(&auth), Some(create_body("http://127.0.0.1:9/hook"))).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let (status, _) = env
        .send("POST", "/api/webhooks", Some(&auth), Some(json!({ "name": "x", "url": "https://hooks.example.com/", "events": ["webhook.test"] })))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "the test event is not picked");
    let (status, body) = env
        .send("POST", "/api/webhooks", Some(&auth), Some(json!({ "name": " ", "url": "https://hooks.example.com/", "events": ["message.received"] })))
        .await;
    assert_eq!(code(&body), "NAME_REQUIRED", "{status}");
    // Chat events need chat on this server (not set up in these tests).
    let (status, _) = env
        .send("POST", "/api/webhooks", Some(&auth), Some(json!({ "name": "x", "url": "https://hooks.example.com/", "events": ["chat.message.received"] })))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn at_most_five_per_user() {
    crate::webhooks::install_for_tests();
    let env = Env::new().await;
    let auth = env.session(USER);
    for _ in 0..crate::webhooks::MAX_PER_USER {
        let (status, _) = env.send("POST", "/api/webhooks", Some(&auth), Some(create_body("https://hooks.example.com/"))).await;
        assert_eq!(status, StatusCode::CREATED);
    }
    let (status, body) = env.send("POST", "/api/webhooks", Some(&auth), Some(create_body("https://hooks.example.com/"))).await;
    assert_eq!((status, code(&body)), (StatusCode::BAD_REQUEST, "WEBHOOK_LIMIT"));
}

#[tokio::test]
async fn narrowing_is_free_widening_needs_reauth() {
    crate::webhooks::install_for_tests();
    let env = Env::new().await;
    let auth = env.session(USER);
    let (_, body) = env.send("POST", "/api/webhooks", Some(&auth), Some(create_body("https://hooks.example.com/a"))).await;
    let id = body["webhook"]["id"].as_str().unwrap().to_string();
    let path = format!("/api/webhooks/{id}");
    let plain = env.plain_session(USER);

    let (status, body) = env.send("PATCH", &path, Some(&plain), Some(json!({ "name": "Renamed", "enabled": false }))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!((body["webhook"]["name"].as_str(), body["webhook"]["enabled"].as_bool()), (Some("Renamed"), Some(false)));
    assert_eq!(body["webhook"]["disabled_reason"], "user");

    for change in [json!({ "enabled": true }), json!({ "url": "https://other.example.com/" })] {
        let (status, body) = env.send("PATCH", &path, Some(&plain), Some(change.clone())).await;
        assert_eq!((status, code(&body)), (StatusCode::UNAUTHORIZED, "REAUTH_REQUIRED"), "{change}");
    }
    let (status, body) = env.send("PATCH", &path, Some(&auth), Some(json!({ "enabled": true, "url": "https://other.example.com/x" }))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["webhook"]["target"], "https://other.example.com");
    assert!(body["webhook"]["disabled_reason"].is_null());

    // Another user's hook is not found.
    let other = env.session(super::second_factor::OTHER);
    let (status, _) = env.send("PATCH", &path, Some(&other), Some(json!({ "name": "x" }))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = env.send("DELETE", &path, Some(&other), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// Which folders new-mail events cover (#77): more folders need the
/// password again and restart the folders' baseline; fewer do not.
#[tokio::test]
async fn more_mail_folders_need_reauth_and_a_new_baseline() {
    crate::webhooks::install_for_tests();
    let env = Env::new().await;
    let auth = env.session(USER);
    let (_, body) = env.send("POST", "/api/webhooks", Some(&auth), Some(create_body("https://hooks.example.com/a"))).await;
    assert_eq!(body["webhook"]["options"]["mail_folders"], "inbox");
    let id = body["webhook"]["id"].as_str().unwrap().to_string();
    let path = format!("/api/webhooks/{id}");
    let since = |env: &Env| env.db(USER).query_row("SELECT mail_since FROM webhooks", [], |r| r.get::<_, i64>(0)).unwrap();
    assert!(since(&env) > 0, "set when made");
    env.db(USER).execute("UPDATE webhooks SET mail_since = 5", []).unwrap();
    {
        let conn = env.db(USER);
        crate::db::folders::insert_folder_if_new(&conn, "Sent", Some("/"), "\\Sent").unwrap();
    }
    let plain = env.plain_session(USER);

    let all = json!({ "options": { "mail_folders": "all" } });
    let (status, body) = env.send("PATCH", &path, Some(&plain), Some(all.clone())).await;
    assert_eq!((status, code(&body)), (StatusCode::UNAUTHORIZED, "REAUTH_REQUIRED"), "{body}");
    let (status, body) = env.send("PATCH", &path, Some(&auth), Some(all)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["webhook"]["options"]["mail_folders"], "all");
    assert!(since(&env) > 5, "mail filed before does not count");

    // Fewer folders: free, and the baseline stays.
    env.db(USER).execute("UPDATE webhooks SET mail_since = 5", []).unwrap();
    let (status, body) = env.send("PATCH", &path, Some(&plain), Some(json!({ "options": { "mail_folders": "picked", "mail_folder_list": ["Receipts", "Receipts"] } }))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["webhook"]["options"]["mail_folder_list"], json!(["Receipts"]));
    assert_eq!(since(&env), 5);
    // Sent is not in "all folders", nor picked before.
    let (status, body) = env.send("PATCH", &path, Some(&plain), Some(json!({ "options": { "mail_folders": "picked", "mail_folder_list": ["Receipts", "Sent"] } }))).await;
    assert_eq!((status, code(&body)), (StatusCode::UNAUTHORIZED, "REAUTH_REQUIRED"), "{body}");
    let (status, _) = env.send("PATCH", &path, Some(&auth), Some(json!({ "options": { "mail_folders": "picked", "mail_folder_list": [] } }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "pick at least one");
}

#[tokio::test]
async fn rotation_and_deletion() {
    crate::webhooks::install_for_tests();
    let env = Env::new().await;
    let auth = env.session(USER);
    let (_, body) = env.send("POST", "/api/webhooks", Some(&auth), Some(create_body("https://hooks.example.com/a"))).await;
    let (id, first) = (body["webhook"]["id"].as_str().unwrap().to_string(), body["secret"].as_str().unwrap().to_string());

    let plain = env.plain_session(USER);
    let (status, _) = env.send("POST", &format!("/api/webhooks/{id}/secret"), Some(&plain), Some(json!({}))).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, body) = env.send("POST", &format!("/api/webhooks/{id}/secret"), Some(&auth), Some(json!({}))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_ne!(body["secret"].as_str().unwrap(), first);
    assert!(body["webhook"]["previous_secret_until"].as_i64().is_some(), "grace by default");
    let (_, body) = env.send("POST", &format!("/api/webhooks/{id}/secret"), Some(&auth), Some(json!({ "grace": false }))).await;
    assert!(body["webhook"]["previous_secret_until"].is_null());

    let (status, body) = env.send("GET", &format!("/api/webhooks/{id}/deliveries"), Some(&auth), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["attempts"].as_array().unwrap().is_empty());

    let (status, _) = env.send("DELETE", &format!("/api/webhooks/{id}"), Some(&plain), None).await;
    assert_eq!(status, StatusCode::OK);
    let (_, list) = env.send("GET", "/api/webhooks", Some(&auth), None).await;
    assert!(list["webhooks"].as_array().unwrap().is_empty());
    // The activity log has the changes.
    let n: i64 = env.db(USER).query_row("SELECT COUNT(*) FROM mcp_audit WHERE tool = 'webhook_changed'", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 4, "created, two rotations, deleted");
}

#[test]
fn demo_mode_turns_webhooks_off() {
    let static_dir = setup_static_dir();
    let data = TempDir::new().unwrap();
    let mut config = (*test_config_with_imap(static_dir.path().to_str().unwrap(), data.path().to_str().unwrap())).clone();
    config.demo.mode = true;
    config.apply_demo_mode();
    assert!(!config.webhooks_enabled);
}

fn seed_inbox(conn: &rusqlite::Connection, uids: &[u32]) {
    use crate::db::folders::{UpsertFolderParams, upsert_folder};
    upsert_folder(conn, UpsertFolderParams { name: "INBOX", delimiter: None, parent: None, flags_csv: "", is_subscribed: true, total_count: uids.len() as u32, unread_count: 0, uid_validity: 7, highest_modseq: 0 }).unwrap();
    for &uid in uids {
        let mid = format!("<m{uid}@example.com>");
        crate::db::messages::upsert_message(conn, "INBOX", uid, crate::db::messages::UpsertMessageParams { message_id: Some(&mid), in_reply_to: None, references_header: None, subject: "s", from_address: "a@example.com", from_name: "", to_json: "[]", cc_json: "[]", date: "", date_epoch: 1, flags_csv: "", size: 1, has_attachments: false, snippet: "", reaction: None }).unwrap();
    }
}

#[tokio::test]
async fn mail_from_before_a_hook_is_made_or_turned_on_never_counts() {
    crate::webhooks::install_for_tests();
    let env = Env::new().await;
    let auth = env.session(USER);
    seed_inbox(&env.db(USER), &[40, 41]);
    let (status, body) = env.send("POST", "/api/webhooks", Some(&auth), Some(create_body("https://hooks.example.com/in"))).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["webhook"]["id"].as_str().unwrap().to_string();
    let baseline = |env: &Env| crate::db::webhooks::mail_baseline(&env.db(USER), &id).unwrap();
    assert_eq!(baseline(&env), (7, 41), "the inbox's newest message when the hook was made");

    // Off while more mail comes; on again: that mail does not count either.
    let path = format!("/api/webhooks/{id}");
    let (status, _) = env.send("PATCH", &path, Some(&auth), Some(json!({ "enabled": false }))).await;
    assert_eq!(status, StatusCode::OK);
    seed_inbox(&env.db(USER), &[40, 41, 42, 43]);
    assert_eq!(baseline(&env), (7, 41));
    let (status, _) = env.send("PATCH", &path, Some(&auth), Some(json!({ "enabled": true }))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(baseline(&env), (7, 43));
    // A rename leaves it alone.
    seed_inbox(&env.db(USER), &[40, 41, 42, 43, 44]);
    let (status, _) = env.send("PATCH", &path, Some(&auth), Some(json!({ "name": "Renamed" }))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(baseline(&env), (7, 43));
}
