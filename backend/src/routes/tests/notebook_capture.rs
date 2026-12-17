//! Notes from the rest of Rave (`routes::notebook_capture`) through the
//! router: a mail saved as a note in the Inbox and added to a note (with its
//! own pictures and files as attachments), the Inbox, and the `mid:` link
//! back to the mail.

use super::*;
use crate::imap::types::{ImapAttachment, ImapMessageBody};
use serde_json::{Value, json};

const HEADERS: &str = "From: Ann Example <ann@example.com>\r\nSubject: Offer\r\nDate: Tue, 15 Dec 2026 09:30:00 +0100\r\nMessage-ID: <offer-1@example.com>";

fn mail_mock() -> MockImapClient {
    MockImapClient::new().with_bodies(vec![ImapMessageBody {
        uid: 1,
        text_plain: Some("Hello".into()),
        text_html: Some("<p>See the <b>offer</b></p><img src=\"cid:pic@x\" alt=\"Pic\">".into()),
        attachments: vec![
            ImapAttachment { filename: Some("pic.png".into()), content_type: "image/png".into(), size: 4, data: b"\x89PNG".to_vec(), content_id: Some("pic@x".into()) },
            ImapAttachment { filename: Some("terms.pdf".into()), content_type: "application/pdf".into(), size: 3, data: b"pdf".to_vec(), content_id: None },
        ],
        raw_headers: HEADERS.into(),
        pgp_status: None,
    }])
}

#[tokio::test]
async fn a_mail_becomes_a_note_in_the_inbox_and_is_added_to_another() {
    let data_dir = TempDir::new().unwrap();
    let (app, folder_id, browser_id, account_id, token, user_hash) = setup_bulk_test_messages_with(&data_dir, "INBOX", mail_mock());
    let auth = (browser_id.as_str(), account_id.as_str(), token.as_str());
    {
        let conn = test_open_db(data_dir.path().to_str().unwrap(), &user_hash);
        conn.execute("UPDATE messages SET message_id = '<offer-1@example.com>' WHERE uid = 1", []).unwrap();
    }

    let body = json!({ "folder_id": folder_id, "uid": 1, "utc_offset": 0, "labels": { "from": "Från", "inbox": "Inkorg" } });
    let (status, n) = send_json(app.clone(), "POST", "/api/notebook/from-mail", Some(body.to_string()), auth).await;
    assert_eq!(status, StatusCode::CREATED, "{n}");
    assert_eq!(n["title"], "Offer");
    let text = n["body"].as_str().unwrap();
    assert!(text.starts_with("**Från:** [Ann Example](mailto:ann@example.com)\\\n**Date:** 2026-12-15 08:30\\\n[Open the email](mid:offer-1@example.com)\n\nSee the **offer**\n\n![Pic](attachment:"), "{text}");
    // Its own picture came along; the PDF only when asked.
    let atts = n["attachments"].as_array().unwrap();
    assert_eq!(atts.len(), 1);
    assert_eq!((atts[0]["name"].as_str(), atts[0]["mime"].as_str()), (Some("pic.png"), Some("image/png")));
    assert!(text.contains(&format!("attachment:{}", atts[0]["id"].as_str().unwrap())));
    // In the Inbox, made with the name given.
    let path = &n["places"][0]["path"];
    assert_eq!(path[0]["title"], "Inkorg");
    let inbox = path[0]["id"].as_str().unwrap().to_string();

    // The Inbox is found again, not made twice.
    let (status, i) = send_json(app.clone(), "POST", "/api/notebook/inbox?name=Other", None, auth).await;
    assert_eq!((status, i["id"].as_str()), (StatusCode::OK, Some(inbox.as_str())), "{i}");

    // Added to the note: a section with the subject, the files too.
    let id = n["id"].as_str().unwrap();
    let body = json!({ "folder_id": folder_id, "uid": 1, "note_id": id, "attachments": true });
    let (status, a) = send_json(app.clone(), "POST", "/api/notebook/from-mail", Some(body.to_string()), auth).await;
    assert_eq!(status, StatusCode::OK, "{a}");
    let text = a["body"].as_str().unwrap();
    assert!(text.contains("\n\n## Offer\n\n**From:** "), "{text}");
    assert!(text.contains("- [terms.pdf](attachment:"), "{text}");
    assert_eq!(a["attachments"].as_array().unwrap().len(), 3);
    let (status, _, bytes) = {
        let pdf = a["attachments"].as_array().unwrap().iter().find(|x| x["name"] == "terms.pdf").unwrap()["id"].as_str().unwrap().to_string();
        let mut req = Request::builder().uri(format!("/api/notebook/attachments/{pdf}")).header("x-requested-with", "XMLHttpRequest");
        for (name, value) in auth_headers(auth.0, auth.1, auth.2) {
            req = req.header(name, value);
        }
        let res = app.clone().oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
        let (s, h) = (res.status(), res.headers().clone());
        (s, h, res.into_body().collect().await.unwrap().to_bytes().to_vec())
    };
    assert_eq!((status, bytes.as_slice()), (StatusCode::OK, b"pdf".as_slice()));

    // The link back finds the mail.
    let (status, m) = send_json(app.clone(), "POST", "/api/notebook/mail-link", Some(json!({ "link": "mid:offer-1@example.com" }).to_string()), auth).await;
    assert_eq!(status, StatusCode::OK, "{m}");
    assert_eq!((m["folder"].as_str(), m["uid"].as_u64()), (Some("INBOX"), Some(1)));
    assert!(m["folder_id"].as_str().is_some_and(|f| !f.is_empty()));
    let (status, m) = send_json(app.clone(), "POST", "/api/notebook/mail-link", Some(json!({ "link": "mid:gone@example.com" }).to_string()), auth).await;
    assert_eq!((status, m["error"]["code"].as_str()), (StatusCode::NOT_FOUND, Some("NOTEBOOK_MAIL_GONE")));
}

#[tokio::test]
async fn bad_targets_and_missing_mail_are_refused() {
    let data_dir = TempDir::new().unwrap();
    let (app, folder_id, browser_id, account_id, token, _) = setup_bulk_test_messages_with(&data_dir, "INBOX", mail_mock());
    let auth = (browser_id.as_str(), account_id.as_str(), token.as_str());
    let code = |v: &Value| v["error"]["code"].as_str().unwrap_or("").to_string();

    let (status, v) = send_json(app.clone(), "POST", "/api/notebook/from-mail", Some(json!({ "folder_id": folder_id, "uid": 1, "note_id": "nope00000000" }).to_string()), auth).await;
    assert_eq!((status, code(&v)), (StatusCode::NOT_FOUND, "NOTEBOOK_NOT_FOUND".to_string()), "{v}");
    let (status, v) = send_json(app.clone(), "POST", "/api/notebook/from-mail", Some(json!({ "folder_id": folder_id, "uid": 7 }).to_string()), auth).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{v}");
    // Nothing was made for a mail that is not there.
    let (_, tree) = send_json(app.clone(), "GET", "/api/notebook/tree", None, auth).await;
    assert!(tree["children"].as_array().unwrap().is_empty(), "{tree}");
    let (status, _) = send_json(app.clone(), "POST", "/api/notebook/from-mail", Some(json!({ "folder_id": "x", "uid": 1 }).to_string()), auth).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}
