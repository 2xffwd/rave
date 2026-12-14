//! Empty Trash and Junk automatically (`routes::auto_empty`) through the
//! router: the settings and the preview. The job is tested in `crate::auto_empty`.

use super::*;

#[tokio::test]
async fn settings_take_only_the_offered_periods_and_the_preview_counts_per_folder() {
    let data_dir = TempDir::new().unwrap();
    let (_, _, _, _, _, user_hash) = setup_bulk_test_messages(&data_dir, "Trash");
    let conn = test_open_db(data_dir.path().to_str().unwrap(), &user_hash);
    conn.execute("UPDATE folders SET flags = '\\Trash' WHERE name = 'Trash'", []).unwrap();
    drop(conn);
    let static_dir = setup_static_dir();
    let config = test_config_with_imap(static_dir.path().to_str().unwrap(), data_dir.path().to_str().unwrap());
    let mock = Arc::new(MockImapClient::new().with_mailbox(&[("Trash", 0), ("INBOX", 0)]));
    let today = chrono::Utc::now().date_naive();
    mock.put_dated("Trash", 1, &[], today - chrono::Duration::days(40), None);
    mock.put_dated("Trash", 2, &[], today - chrono::Duration::days(2), None);
    mock.put_dated("INBOX", 1, &[], today - chrono::Duration::days(400), None);
    let store = test_store();
    let (b, a, t) = setup_test_account(&store, "alice@example.com");
    let app = create_router(AppServices {
        config,
        store,
        imap_client: mock.clone() as Arc<dyn ImapClient>,
        search_engine: test_search_engine(data_dir.path().to_str().unwrap()),
        db_pool_manager: test_db_pool_manager(data_dir.path().to_str().unwrap()),
        ..test_services("/tmp")
    });
    let auth = (b.as_str(), a.as_str(), t.as_str());

    let (status, json) = send_json(app.clone(), "GET", "/api/settings/auto-empty", None, auth).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!((json["trash_days"].clone(), json["junk_days"].clone()), (serde_json::Value::Null, serde_json::Value::Null), "off by default");

    let (status, json) = send_json(app.clone(), "GET", "/api/settings/auto-empty/preview?trash_days=30&junk_days=7", None, auth).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    let folders = json["folders"].as_array().unwrap();
    assert_eq!(folders.len(), 2);
    assert_eq!((folders[0]["kind"].as_str(), folders[0]["folder"].as_str(), folders[0]["count"].as_u64()), (Some("trash"), Some("Trash"), Some(1)));
    assert_eq!((folders[1]["kind"].as_str(), folders[1]["status"].as_str()), (Some("junk"), Some("missing")), "no Junk folder: not the inbox");
    assert_eq!(mock.mailbox()["Trash"].len(), 2, "a preview removes nothing");
    assert_eq!(mock.mailbox()["INBOX"].len(), 1);

    let (status, _) = send_json(app.clone(), "GET", "/api/settings/auto-empty/preview?trash_days=8", None, auth).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = send_json(app.clone(), "PUT", "/api/settings/auto-empty", Some(r#"{"trash_days":3}"#.into()), auth).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, json) = send_json(app.clone(), "PUT", "/api/settings/auto-empty", Some(r#"{"trash_days":30,"junk_days":null}"#.into()), auth).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!((json["trash_days"].as_u64(), json["junk_days"].as_u64()), (Some(30), None));
    let (_, json) = send_json(app, "GET", "/api/settings/auto-empty", None, auth).await;
    assert_eq!(json["trash_days"].as_u64(), Some(30));
}
