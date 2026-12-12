//! Signing in starts a sync at once: mail that arrived while signed out is
//! there when the list loads, not ~30 s later at the next sync round.

use super::second_factor::{Env, PASSWORD, USER};
use super::*;
use crate::db::folders::UpsertFolderParams;
use crate::imap::client::mock::MockImapClient;
use crate::imap::types::{EmailAddress, FolderStatusExtended, ImapMessageHeader};

fn header(uid: u32, subject: &str) -> ImapMessageHeader {
    ImapMessageHeader {
        uid,
        subject: Some(subject.to_string()),
        from: vec![EmailAddress { name: Some("Carol".into()), address: "carol@example.com".into() }],
        to: vec![],
        date: Some("2024-01-01T10:00:00Z".to_string()),
        date_epoch: uid as i64,
        flags: vec![],
        has_attachments: false,
        size: 1024,
        message_id: None,
        in_reply_to: None,
        references: None,
        cc: vec![],
        reaction: None,
        fetched_from: None,
        delivered_to: vec![], arrived: None,
    }
}

#[tokio::test]
async fn sign_in_syncs_mail_that_came_while_signed_out_right_away() {
    let mut env = Env::new().await;
    let user_hash = crate::auth::user_data::hash_email(USER);
    // Cached from the last session: INBOX with message 1.
    crate::db::pool::with_user_db(&env.services.db_pool_manager, &user_hash, |conn| {
        crate::db::folders::upsert_folder(conn, UpsertFolderParams { name: "INBOX", delimiter: None, parent: None, flags_csv: "", is_subscribed: true, total_count: 1, unread_count: 0, uid_validity: 1, highest_modseq: 0 })?;
        crate::db::messages::upsert_message(conn, "INBOX", 1, crate::db::messages::UpsertMessageParams { message_id: None, in_reply_to: None, references_header: None, subject: "Before", from_address: "carol@example.com", from_name: "Carol", to_json: "[]", cc_json: "[]", date: "2024-01-01T00:00:00Z", date_epoch: 1, flags_csv: "\\Seen", size: 512, has_attachments: false, snippet: "", reaction: None })?;
        Ok(())
    })
    .await
    .unwrap();
    // Meanwhile on the server: message 2. The sync worker talks to this mock
    // server; sign-in itself to the fake one.
    let imap = Arc::new(
        MockImapClient::new()
            .with_headers(vec![header(1, "Before"), header(2, "While you were away")])
            .with_folder_status_extended(FolderStatusExtended { uid_validity: 1, exists: 2, uid_next: 3, unseen: 1, highest_modseq: 0 }),
    );
    let s = &env.services;
    env.services.sync_worker_manager = Arc::new(crate::realtime::worker::SyncWorkerManager::new(
        s.config.clone(),
        imap.clone(),
        s.event_bus.clone(),
        s.search_engine.clone(),
        s.smtp_client.clone(),
        s.transport.clone(),
        s.db_pool_manager.clone(),
    ));
    env.fresh();

    let (status, body) = env.login(USER, PASSWORD, serde_json::json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    // No WebSocket and no list request yet: the sign-in alone fetched it,
    // with the user's login.
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let cached = crate::db::pool::with_user_db(&env.services.db_pool_manager, &user_hash, |conn| {
            crate::db::messages::get_single_message(conn, "INBOX", 2)
        })
        .await
        .unwrap();
        if let Some(m) = cached {
            assert_eq!(m.subject, "While you were away");
            break;
        }
        assert!(std::time::Instant::now() < deadline, "message 2 not synced after sign-in");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(imap.logins.lock().unwrap().iter().any(|c| c.email == USER && c.password == PASSWORD));
}
