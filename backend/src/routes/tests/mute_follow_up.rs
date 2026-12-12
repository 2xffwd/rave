//! Mute a conversation and follow-up reminders (`routes::mute`,
//! `routes::follow_up`) through the router. What happens to new mail is
//! tested in `db::mute`, `crate::follow_up` and the sync.

use super::*;

/// INBOX with a conversation of two messages (UIDs 1 and 2) and an Archive.
fn conversation(data_dir: &TempDir) -> (axum::Router, crate::folder_cipher::FolderId, (String, String, String), String) {
    let (app, inbox_id, browser_id, account_id, token, user_hash) = setup_bulk_test_messages(data_dir, "INBOX");
    let conn = test_open_db(data_dir.path().to_str().unwrap(), &user_hash);
    crate::db::folders::upsert_folder(&conn, UpsertFolderParams { name: "Archive", delimiter: None, parent: None, flags_csv: "", is_subscribed: true, total_count: 0, unread_count: 0, uid_validity: 0, highest_modseq: 0 })
        .unwrap();
    conn.execute_batch(
        "UPDATE messages SET message_id = '<one@example.com>', thread_id = '<one@example.com>' WHERE uid = 1;
         UPDATE messages SET message_id = '<two@example.com>', in_reply_to = '<one@example.com>', thread_id = '<one@example.com>' WHERE uid = 2;",
    )
    .unwrap();
    (app, inbox_id, (browser_id, account_id, token), user_hash)
}

#[tokio::test]
async fn muting_in_the_inbox_archives_the_conversation_and_unmute_with_undo_ends_it() {
    let data_dir = TempDir::new().unwrap();
    let (app, inbox_id, (b, a, t), user_hash) = conversation(&data_dir);
    let auth = (b.as_str(), a.as_str(), t.as_str());

    let body = format!(r#"{{"folder_id":"{inbox_id}","uids":[2]}}"#);
    let (status, json) = post_json(app.clone(), "/api/mute", body, auth).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!(json["thread_ids"], serde_json::json!(["<one@example.com>"]));
    let mut archived: Vec<String> = serde_json::from_value(json["archived_message_ids"].clone()).unwrap();
    archived.sort();
    assert_eq!(archived, vec!["<one@example.com>", "<two@example.com>"]);

    let conn = test_open_db(data_dir.path().to_str().unwrap(), &user_hash);
    let left: i64 = conn.query_row("SELECT COUNT(*) FROM messages WHERE folder = 'INBOX'", [], |r| r.get(0)).unwrap();
    assert_eq!(left, 0, "the conversation left the inbox");
    assert!(crate::db::mute::is_muted(&conn, Some("<three@example.com>"), None, Some("<one@example.com>"), None));
    drop(conn);

    let (status, json) = send_json(app.clone(), "GET", "/api/mute", None, auth).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["threads"][0]["thread_id"], "<one@example.com>");

    let body = r#"{"thread_ids":["<one@example.com>"]}"#.to_string();
    let (status, json) = post_json(app.clone(), "/api/mute/unmute", body, auth).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!(json["unmuted"], 1);
    let conn = test_open_db(data_dir.path().to_str().unwrap(), &user_hash);
    assert!(!crate::db::mute::has_any(&conn));
}

#[tokio::test]
async fn muting_mail_without_ids_is_refused() {
    let data_dir = TempDir::new().unwrap();
    let (app, inbox_id, b, a, t, _) = setup_bulk_test_messages(&data_dir, "INBOX");
    let body = format!(r#"{{"folder_id":"{inbox_id}","uids":[1]}}"#);
    let (status, _) = post_json(app, "/api/mute", body, (&b, &a, &t)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_follow_up_on_a_sent_message_is_listed_and_can_be_cancelled() {
    let data_dir = TempDir::new().unwrap();
    let (app, sent_id, b, a, t, user_hash) = setup_bulk_test_messages(&data_dir, "Sent");
    let auth = (b.as_str(), a.as_str(), t.as_str());
    let conn = test_open_db(data_dir.path().to_str().unwrap(), &user_hash);
    conn.execute_batch("UPDATE messages SET message_id = '<offer@example.com>', thread_id = '<offer@example.com>' WHERE uid = 1;").unwrap();
    drop(conn);

    let body = format!(r#"{{"folder_id":"{sent_id}","uid":1,"days":0}}"#);
    let (status, _) = post_json(app.clone(), "/api/follow-ups", body, auth).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "days out of range");
    let body = format!(r#"{{"folder_id":"{sent_id}","uid":2,"days":3}}"#);
    let (status, _) = post_json(app.clone(), "/api/follow-ups", body, auth).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "no Message-ID");

    let body = format!(r#"{{"folder_id":"{sent_id}","uid":1,"days":3}}"#);
    let (status, json) = post_json(app.clone(), "/api/follow-ups", body, auth).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!((json["folder"].as_str(), json["uid"].as_u64(), json["days"].as_i64()), (Some("Sent"), Some(1), Some(3)));
    assert!(json["returned_at"].is_null());
    let id = json["id"].as_str().unwrap().to_string();

    let (_, json) = send_json(app.clone(), "GET", "/api/follow-ups", None, auth).await;
    assert_eq!(json["items"].as_array().unwrap().len(), 1);

    let (status, _) = send_json(app.clone(), "DELETE", &format!("/api/follow-ups/{id}"), None, auth).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = send_json(app.clone(), "DELETE", &format!("/api/follow-ups/{id}"), None, auth).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_follow_up_is_about_the_message_it_was_set_on_and_not_in_the_trash() {
    let data_dir = TempDir::new().unwrap();
    let (app, trash_id, b, a, t, user_hash) = setup_bulk_test_messages(&data_dir, "Trash");
    let auth = (b.as_str(), a.as_str(), t.as_str());
    let conn = test_open_db(data_dir.path().to_str().unwrap(), &user_hash);
    conn.execute_batch("UPDATE messages SET message_id = '<offer@example.com>' WHERE uid = 1;").unwrap();
    drop(conn);
    let body = format!(r#"{{"folder_id":"{trash_id}","uid":1,"days":3}}"#);
    let (status, _) = post_json(app.clone(), "/api/follow-ups", body, auth).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "not in the trash");

    let data_dir = TempDir::new().unwrap();
    let (app, sent_id, b, a, t, user_hash) = setup_bulk_test_messages(&data_dir, "Sent");
    let auth = (b.as_str(), a.as_str(), t.as_str());
    let conn = test_open_db(data_dir.path().to_str().unwrap(), &user_hash);
    conn.execute_batch("UPDATE messages SET message_id = '<offer@example.com>' WHERE uid = 1; UPDATE folders SET uid_validity = 9 WHERE name = 'Sent';").unwrap();
    drop(conn);
    let body = format!(r#"{{"folder_id":"{sent_id}","uid":1,"days":3}}"#);
    let (status, json) = post_json(app.clone(), "/api/follow-ups", body, auth).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    let conn = test_open_db(data_dir.path().to_str().unwrap(), &user_hash);
    let f = &crate::db::follow_up::list(&conn).unwrap()[0];
    assert_eq!(f.copy, Some(crate::db::follow_up::SentCopy { folder: "Sent".into(), uid: 1, uid_validity: 9 }));
}

#[tokio::test]
async fn a_reminder_chosen_in_compose_waits_for_the_outbox_send() {
    let static_dir = setup_static_dir();
    let data_dir = TempDir::new().unwrap();
    let config = test_config_with_smtp(static_dir.path().to_str().unwrap(), data_dir.path().to_str().unwrap());
    let store = test_store();
    let (b, a, t) = setup_test_account(&store, "alice@example.com");
    let user_hash = crate::auth::user_data::hash_email("alice@example.com");
    provision_user_db(data_dir.path().to_str().unwrap(), &user_hash);
    let app = create_router(AppServices {
        config,
        store,
        search_engine: test_search_engine(data_dir.path().to_str().unwrap()),
        db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()),
        ..test_services("/tmp")
    });
    let auth = (b.as_str(), a.as_str(), t.as_str());

    let body = r#"{"to":["bob@example.com"],"subject":"Offer","text_body":"Hi","follow_up_days":0}"#.to_string();
    let (status, _) = post_json(app.clone(), "/api/outbox", body, auth).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let later = (chrono::Utc::now() + chrono::Duration::days(30)).format("%Y-%m-%dT%H:%M:%SZ");
    let body = format!(r#"{{"to":["bob@example.com"],"subject":"Offer","text_body":"Hi","follow_up_days":3,"send_at":"{later}"}}"#);
    let (status, json) = post_json(app.clone(), "/api/outbox", body, auth).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    let outbox_id = json["id"].as_str().unwrap().to_string();

    let conn = test_open_db(data_dir.path().to_str().unwrap(), &user_hash);
    let (queued, days): (String, i64) = conn.query_row("SELECT outbox_id, days FROM follow_ups", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!((queued.as_str(), days), (outbox_id.as_str(), 3));
    // Not listed (nor watched for) until it is sent.
    assert!(crate::db::follow_up::list(&conn).unwrap().is_empty());
    assert!(!crate::db::follow_up::has_pending(&conn));
}

/// Sent at once with a reminder: it is about the copy the Sent folder got
/// (APPENDUID), not just its Message-ID.
#[tokio::test]
async fn a_reminder_on_a_direct_send_records_the_sent_copy() {
    let static_dir = setup_static_dir();
    let data_dir = TempDir::new().unwrap();
    let config = test_config_with_smtp(static_dir.path().to_str().unwrap(), data_dir.path().to_str().unwrap());
    let store = test_store();
    let (b, a, t) = setup_test_account(&store, "alice@example.com");
    let user_hash = crate::auth::user_data::hash_email("alice@example.com");
    provision_user_db(data_dir.path().to_str().unwrap(), &user_hash);
    let app = create_router(AppServices {
        config,
        store,
        search_engine: test_search_engine(data_dir.path().to_str().unwrap()),
        db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()),
        ..test_services("/tmp")
    });
    let auth = (b.as_str(), a.as_str(), t.as_str());
    let body = r#"{"to":["bob@example.com"],"subject":"Offer","text_body":"Hi","follow_up_days":3}"#.to_string();
    let (status, json) = post_json(app.clone(), "/api/messages/send", body, auth).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    let conn = test_open_db(data_dir.path().to_str().unwrap(), &user_hash);
    let all = crate::db::follow_up::list(&conn).unwrap();
    assert_eq!(all.len(), 1);
    let copy = all[0].copy.clone().expect("the Sent copy");
    assert_eq!((copy.folder.as_str(), copy.uid_validity), ("Sent", 1));
}
