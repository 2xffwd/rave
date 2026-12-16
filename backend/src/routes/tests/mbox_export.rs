//! Export as mbox (`POST /api/export/mbox`, `GET /api/export/mbox/{token}`):
//! a conversation from the IMAP mock read back, by a small mboxrd reader here
//! and by Python's `mailbox` module (testdata/check_mbox.py, when python3 is
//! there), with every message and attachment as the server gave it.

use super::*;
use base64::Engine;
use mail_parser::MimeHeaders;
use sha2::Digest;

fn sha256_hex(data: &[u8]) -> String {
    sha2::Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

/// A PDF-ish attachment with bytes that look like mbox separators once
/// decoded (they must not matter: they travel as base64).
fn attachment_bytes() -> Vec<u8> {
    let mut data = b"%PDF-1.4\nFrom the start\n>From quoted\r\n".to_vec();
    data.extend((0u8..=255).cycle().take(3000));
    data
}

fn with_attachment() -> Vec<u8> {
    let b64 = base64::engine::general_purpose::STANDARD.encode(attachment_bytes());
    let wrapped: Vec<&str> = b64.as_bytes().chunks(76).map(|c| std::str::from_utf8(c).unwrap()).collect();
    format!(
        "Return-Path: <alice@example.com>\r\n\
         From: Alice <alice@example.com>\r\n\
         To: Bob <bob@example.com>\r\n\
         Subject: Project plan\r\n\
         Date: Mon, 2 Nov 2026 09:00:00 +0100\r\n\
         Message-ID: <p1@example.com>\r\n\
         MIME-Version: 1.0\r\n\
         Content-Type: multipart/mixed; boundary=\"b1\"\r\n\
         \r\n\
         --b1\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\
         \r\n\
         Here is the plan.\r\n\
         --b1\r\n\
         Content-Type: application/pdf; name=\"plan.pdf\"\r\n\
         Content-Disposition: attachment; filename=\"plan.pdf\"\r\n\
         Content-Transfer-Encoding: base64\r\n\
         \r\n\
         {}\r\n\
         --b1--\r\n",
        wrapped.join("\r\n")
    )
    .into_bytes()
}

/// A reply whose body has lines an mbox reader would take for separators.
fn reply_with_from_lines() -> Vec<u8> {
    b"From: Bob <bob@example.com>\r\n\
      To: Alice <alice@example.com>\r\n\
      Subject: Re: Project plan\r\n\
      Date: Mon, 2 Nov 2026 10:30:00 +0100\r\n\
      Message-ID: <p2@example.com>\r\n\
      In-Reply-To: <p1@example.com>\r\n\
      References: <p1@example.com>\r\n\
      \r\n\
      From what I read it looks good.\r\n\
      >From the last meeting:\r\n\
      >>From here on\r\n\
      \r\n\
      From \r\n"
        .to_vec()
}

/// The last message of the thread, in Sent, with a second attachment.
fn sent_reply() -> Vec<u8> {
    b"From: Alice <alice@example.com>\r\n\
      To: Bob <bob@example.com>\r\n\
      Subject: Re: Project plan\r\n\
      Date: Tue, 3 Nov 2026 08:15:00 +0100\r\n\
      Message-ID: <p3@example.com>\r\n\
      In-Reply-To: <p2@example.com>\r\n\
      References: <p1@example.com> <p2@example.com>\r\n\
      MIME-Version: 1.0\r\n\
      Content-Type: multipart/mixed; boundary=\"b3\"\r\n\
      \r\n\
      --b3\r\n\
      Content-Type: text/plain\r\n\
      \r\n\
      Thanks, notes attached.\r\n\
      --b3\r\n\
      Content-Type: text/plain; name=\"notes.txt\"\r\n\
      Content-Disposition: attachment; filename=\"notes.txt\"\r\n\
      \r\n\
      From now on: notes\r\n\
      --b3--\r\n"
        .to_vec()
}

fn unrelated() -> Vec<u8> {
    b"From: Carol <carol@example.com>\r\nSubject: Lunch\r\nDate: Sun, 1 Nov 2026 12:00:00 +0100\r\nMessage-ID: <x1@example.com>\r\n\r\nNoon?\r\n".to_vec()
}

/// Read an mbox (mboxrd) back: each message without its `From ` line and the
/// empty line that ends it, quoting undone, LF made CRLF again.
fn read_mboxrd(data: &[u8]) -> Vec<(String, Vec<u8>)> {
    let text = data;
    let mut out: Vec<(String, Vec<u8>)> = Vec::new();
    let mut current: Option<(String, Vec<Vec<u8>>)> = None;
    for line in text.split(|&b| b == b'\n') {
        if line.starts_with(b"From ") {
            if let Some((from, lines)) = current.take() {
                out.push((from, finish(lines)));
            }
            current = Some((String::from_utf8_lossy(&line[5..]).into_owned(), Vec::new()));
            continue;
        }
        let (_, lines) = current.as_mut().expect("the file starts with a From line");
        let quotes = line.iter().take_while(|&&b| b == b'>').count();
        let line = if quotes > 0 && line[quotes..].starts_with(b"From ") { &line[1..] } else { line };
        lines.push(line.to_vec());
    }
    if let Some((from, mut lines)) = current.take() {
        // What follows the file's last LF.
        assert_eq!(lines.pop().as_deref(), Some(&b""[..]), "the file ends with a line end");
        out.push((from, finish(lines)));
    }
    out
}

/// The lines of one entry without the empty line that ends it, with CRLF
/// line ends.
fn finish(mut lines: Vec<Vec<u8>>) -> Vec<u8> {
    assert_eq!(lines.pop().as_deref(), Some(&b""[..]), "entry ends with an empty line");
    let mut out = Vec::new();
    for l in lines {
        assert!(!l.ends_with(b"\r"), "LF line ends only");
        out.extend_from_slice(&l);
        out.extend_from_slice(b"\r\n");
    }
    out
}

/// A cached message; `thread` is (Message-ID, In-Reply-To, References).
fn upsert(conn: &rusqlite::Connection, folder: &str, uid: u32, thread: (&str, Option<&str>, Option<&str>), subject: &str, epoch: i64) {
    let (mid, irt, refs) = thread;
    conn.execute("INSERT OR IGNORE INTO folders (name) VALUES (?1)", [folder]).unwrap();
    crate::db::messages::upsert_message(
        conn,
        folder,
        uid,
        UpsertMessageParams {
            message_id: Some(mid),
            in_reply_to: irt,
            references_header: refs,
            subject,
            from_address: "alice@example.com",
            from_name: "Alice",
            to_json: "[]",
            cc_json: "[]",
            date: "",
            date_epoch: epoch,
            flags_csv: "\\Seen",
            size: 100,
            has_attachments: false,
            snippet: "",
            reaction: None,
        },
    )
    .unwrap();
}

impl TagTestApp {
    fn mbox_app() -> Self {
        let mock = MockImapClient::new().with_raw_messages(vec![
            ("INBOX", 10, with_attachment()),
            ("INBOX", 11, reply_with_from_lines()),
            ("Sent", 3, sent_reply()),
            ("INBOX", 12, unrelated()),
            ("Archive", 7, with_attachment()),
        ]);
        let t = Self::with_mock(mock);
        let conn = test_open_db(t.data_dir.path().to_str().unwrap(), &t.user_hash);
        upsert(&conn, "INBOX", 10, ("<p1@example.com>", None, None), "Project plan", 1_793_606_400);
        upsert(&conn, "INBOX", 11, ("<p2@example.com>", Some("<p1@example.com>"), Some("<p1@example.com>")), "Re: Project plan", 1_793_611_800);
        upsert(&conn, "Sent", 3, ("<p3@example.com>", Some("<p2@example.com>"), Some("<p1@example.com> <p2@example.com>")), "Re: Project plan", 1_793_690_100);
        // A copy of the first message in another folder: exported once.
        upsert(&conn, "Archive", 7, ("<p1@example.com>", None, None), "Project plan", 1_793_606_400);
        upsert(&conn, "INBOX", 12, ("<x1@example.com>", None, None), "Lunch", 1_793_530_000);
        t
    }

    fn fid(&self, name: &str) -> String {
        crate::folder_cipher::FolderCipher::from_session_token(&self.token).encrypt(name).to_string()
    }

    /// Prepare an export; (status, answer).
    async fn prepare(&self, selection: serde_json::Value) -> (StatusCode, serde_json::Value) {
        self.call("POST", "/api/export/mbox", Some(selection)).await
    }

    /// Follow the download link as a browser does: no CSRF header.
    async fn download(&self, token: &str) -> axum::response::Response {
        let mut req = Request::builder().uri(format!("/api/export/mbox/{token}"));
        for (name, value) in &self.auth {
            if *name != "x-requested-with" {
                req = req.header(*name, value);
            }
        }
        self.app.clone().oneshot(req.body(Body::empty()).unwrap()).await.unwrap()
    }
}

#[tokio::test]
async fn a_conversation_exports_as_mboxrd_with_every_message_unchanged() {
    let t = TagTestApp::mbox_app();
    let (status, ticket) = t.prepare(serde_json::json!({ "kind": "thread", "folder": t.fid("INBOX"), "uid": 11 })).await;
    assert_eq!(status, StatusCode::OK, "{ticket}");
    assert_eq!(ticket["fileName"], "Project plan.mbox");
    assert_eq!(ticket["count"], 3, "the archived copy of the first message counts once: {ticket}");
    let token = ticket["token"].as_str().unwrap().to_string();

    let response = t.download(&token).await;
    assert_eq!(response.status(), StatusCode::OK);
    let h = response.headers().clone();
    assert_eq!(h["content-type"], "application/mbox");
    assert_eq!(h["content-disposition"], "attachment; filename=\"Project plan.mbox\"; filename*=UTF-8''Project%20plan.mbox");
    assert_eq!(h["x-content-type-options"], "nosniff");
    assert_eq!(h["cache-control"], "private, no-store");
    let body = response.into_body().collect().await.unwrap().to_bytes();

    // Oldest first, the first message from one of its two folders, the
    // unrelated message left out.
    let fetched = t.mock.raw_fetches.lock().unwrap().clone();
    assert_eq!(fetched.len(), 3, "{fetched:?}");
    assert!(matches!((fetched[0].0.as_str(), fetched[0].1), ("INBOX", 10) | ("Archive", 7)), "{fetched:?}");
    assert_eq!(fetched[1..], [("INBOX".to_string(), 11), ("Sent".to_string(), 3)]);

    let originals = [with_attachment(), reply_with_from_lines(), sent_reply()];
    let entries = read_mboxrd(&body);
    assert_eq!(entries.len(), 3, "{}", String::from_utf8_lossy(&body));
    assert_eq!(entries[0].0, "alice@example.com Mon Nov  2 08:00:00 2026");
    assert_eq!(entries[1].0, "bob@example.com Mon Nov  2 09:30:00 2026");
    for (i, (entry, original)) in entries.iter().zip(&originals).enumerate() {
        assert_eq!(entry.1, *original, "message {i} as the server gave it");
    }
    // The quoting is there in the file itself.
    let text = String::from_utf8_lossy(&body);
    assert!(text.contains("\n>From what I read"), "{text}");
    assert!(text.contains("\n>>From the last meeting:"));
    assert!(text.contains("\n>>>From here on"));
    assert!(text.contains("\n>From now on: notes"));
    assert!(!text.contains('\r'));

    // The attachments decode to their bytes.
    let first = mail_parser::MessageParser::default().parse(&entries[0].1).unwrap();
    let att = first.attachments().next().expect("plan.pdf");
    assert_eq!(att.attachment_name(), Some("plan.pdf"));
    assert_eq!(att.contents(), attachment_bytes().as_slice());
    let third = mail_parser::MessageParser::default().parse(&entries[2].1).unwrap();
    assert_eq!(third.attachments().next().unwrap().contents(), b"From now on: notes");

    // Python's mailbox module reads the same file the same way.
    if let Some(found) = python_reading(&t, &body) {
        assert_eq!(found.len(), 3, "{found:?}");
        for (i, original) in originals.iter().enumerate() {
            let sha = sha256_hex(original);
            assert_eq!(found[i]["source_sha256"], sha, "message {i} read by Python");
        }
        assert_eq!(found[0]["from_line"], "alice@example.com Mon Nov  2 08:00:00 2026");
        assert_eq!(found[1]["subject"], "Re: Project plan");
        assert_eq!(found[2]["message_id"], "<p3@example.com>");
        assert_eq!(found[0]["attachments"][0]["filename"], "plan.pdf");
        assert_eq!(found[0]["attachments"][0]["sha256"], sha256_hex(&attachment_bytes()));
        assert_eq!(found[2]["attachments"][0]["filename"], "notes.txt");
    }

    // The link can be followed again (the Android app fetches it after its
    // WebView did), a few times in all, then the ticket is used up.
    let again = t.download(&token).await;
    assert_eq!(again.status(), StatusCode::OK);
    assert_eq!(read_mboxrd(&again.into_body().collect().await.unwrap().to_bytes()).len(), 3);
    assert_eq!(t.download(&token).await.status(), StatusCode::OK);
    let used_up = t.download(&token).await;
    assert_eq!(used_up.status(), StatusCode::NOT_FOUND);
    let body = used_up.into_body().collect().await.unwrap().to_bytes();
    assert!(String::from_utf8_lossy(&body).contains("EXPORT_EXPIRED"));
}

/// The Android app: its WebView requests the link, sees a download (the
/// Content-Disposition) and drops the response; the app then fetches the
/// same link with the WebView's cookies and saves the whole file.
#[tokio::test]
async fn a_dropped_first_request_leaves_the_link_for_the_app_to_fetch() {
    let t = TagTestApp::mbox_app();
    let (_, ticket) = t.prepare(serde_json::json!({ "kind": "thread", "folder": t.fid("INBOX"), "uid": 11 })).await;
    let token = ticket["token"].as_str().unwrap().to_string();

    let probe = t.download(&token).await;
    assert_eq!(probe.status(), StatusCode::OK);
    assert!(probe.headers()["content-disposition"].to_str().unwrap().starts_with("attachment;"));
    drop(probe);
    assert!(t.mock.raw_fetches.lock().unwrap().is_empty(), "nothing fetched for a response never read");

    let saved = t.download(&token).await;
    assert_eq!(saved.status(), StatusCode::OK);
    let entries = read_mboxrd(&saved.into_body().collect().await.unwrap().to_bytes());
    assert_eq!(entries.len(), 3);

    // Only for the account that prepared it, also the second time.
    let other = TagTestApp::mbox_app();
    assert_eq!(other.download(&token).await.status(), StatusCode::NOT_FOUND);
}

/// The file read by testdata/check_mbox.py; `None` without python3.
fn python_reading(t: &TagTestApp, body: &[u8]) -> Option<Vec<serde_json::Value>> {
    let path = t.data_dir.path().join("export.mbox");
    std::fs::write(&path, body).unwrap();
    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/check_mbox.py");
    let output = match std::process::Command::new("python3").arg("-I").arg(&script).arg(&path).output() {
        Ok(o) => o,
        Err(_) => {
            eprintln!("python3 not found: the mbox is not checked against Python's mailbox module");
            return None;
        }
    };
    assert!(output.status.success(), "check_mbox.py: {}", String::from_utf8_lossy(&output.stderr));
    Some(serde_json::from_slice(&output.stdout).unwrap())
}

#[tokio::test]
async fn a_selection_exports_oldest_first_and_leaves_out_what_is_gone() {
    let t = TagTestApp::mbox_app();
    let inbox = t.fid("INBOX");
    let (status, ticket) = t
        .prepare(serde_json::json!({ "kind": "messages", "messages": [
            { "folder": inbox, "uid": 11 },
            { "folder": inbox, "uid": 12 },
            { "folder": inbox, "uid": 11 },
            // Not on the server (any more): left out of the file.
            { "folder": inbox, "uid": 99 },
        ]}))
        .await;
    assert_eq!(status, StatusCode::OK, "{ticket}");
    assert_eq!(ticket["count"], 3, "duplicates once");
    assert!(ticket["fileName"].as_str().unwrap().starts_with("messages "), "{ticket}");
    let body = t.download(ticket["token"].as_str().unwrap()).await.into_body().collect().await.unwrap().to_bytes();
    let entries = read_mboxrd(&body);
    assert_eq!(entries.iter().map(|e| e.1.clone()).collect::<Vec<_>>(), vec![unrelated(), reply_with_from_lines()]);

    // One message: named after its subject.
    let (_, ticket) = t.prepare(serde_json::json!({ "kind": "messages", "messages": [{ "folder": inbox, "uid": 12 }] })).await;
    assert_eq!(ticket["fileName"], "Lunch.mbox");

    // Nothing selected, or a folder id from elsewhere: refused.
    let (status, _) = t.prepare(serde_json::json!({ "kind": "messages", "messages": [] })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = t.prepare(serde_json::json!({ "kind": "messages", "messages": [{ "folder": "bogus", "uid": 1 }] })).await;
    assert!(status.is_client_error(), "{status}");
    // A kind not known (yet): refused.
    let (status, _) = t.prepare(serde_json::json!({ "kind": "everything" })).await;
    assert!(status.is_client_error(), "{status}");
}

/// Conversation rows (a folder's list with conversations on): each row's
/// whole conversation, also the reply in Sent, not only the row's message.
#[tokio::test]
async fn conversation_rows_export_their_whole_conversations() {
    let t = TagTestApp::mbox_app();
    let inbox = t.fid("INBOX");
    let (status, ticket) = t.prepare(serde_json::json!({ "kind": "threads", "messages": [{ "folder": inbox, "uid": 11 }] })).await;
    assert_eq!(status, StatusCode::OK, "{ticket}");
    assert_eq!(ticket["count"], 3, "the row's message, the one it answers and the reply in Sent: {ticket}");
    assert_eq!(ticket["fileName"], "Project plan.mbox");
    let body = t.download(ticket["token"].as_str().unwrap()).await.into_body().collect().await.unwrap().to_bytes();
    let entries = read_mboxrd(&body);
    assert_eq!(entries.iter().map(|e| e.1.clone()).collect::<Vec<_>>(), vec![with_attachment(), reply_with_from_lines(), sent_reply()]);

    // Two rows: both conversations, oldest first, each message once (the
    // archived copy too, and a second row of the same conversation adds
    // nothing); a row gone is left out.
    let (status, ticket) = t
        .prepare(serde_json::json!({ "kind": "threads", "messages": [
            { "folder": inbox, "uid": 11 },
            { "folder": inbox, "uid": 12 },
            { "folder": t.fid("Archive"), "uid": 7 },
            { "folder": inbox, "uid": 99 },
        ]}))
        .await;
    assert_eq!(status, StatusCode::OK, "{ticket}");
    assert_eq!(ticket["count"], 4, "{ticket}");
    assert!(ticket["fileName"].as_str().unwrap().starts_with("conversations "), "{ticket}");
    let body = t.download(ticket["token"].as_str().unwrap()).await.into_body().collect().await.unwrap().to_bytes();
    let entries = read_mboxrd(&body);
    assert_eq!(entries.len(), 4);
    assert_eq!(entries[0].1, unrelated());
    assert_eq!(entries[3].1, sent_reply());

    // Nothing selected, or every row gone: refused.
    let (status, _) = t.prepare(serde_json::json!({ "kind": "threads", "messages": [] })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = t.prepare(serde_json::json!({ "kind": "threads", "messages": [{ "folder": inbox, "uid": 99 }] })).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_folder_exports_every_message_the_server_lists() {
    let mock = MockImapClient::new().with_mailbox(&[("Lists", 3)]).with_raw_messages(vec![
        ("Lists", 1, unrelated()),
        ("Lists", 2, reply_with_from_lines()),
        ("Lists", 3, with_attachment()),
    ]);
    let t = TagTestApp::with_mock(mock);
    let (status, ticket) = t.prepare(serde_json::json!({ "kind": "folder", "folder": t.fid("Lists") })).await;
    assert_eq!(status, StatusCode::OK, "{ticket}");
    assert_eq!(ticket["fileName"], "Lists.mbox");
    assert_eq!(ticket["count"], 3);
    let body = t.download(ticket["token"].as_str().unwrap()).await.into_body().collect().await.unwrap().to_bytes();
    let entries = read_mboxrd(&body);
    assert_eq!(entries.iter().map(|e| e.1.clone()).collect::<Vec<_>>(), vec![unrelated(), reply_with_from_lines(), with_attachment()]);

    let (status, _) = t.prepare(serde_json::json!({ "kind": "folder", "folder": t.fid("Nowhere") })).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn an_export_needs_a_session_and_its_own_ticket() {
    let t = TagTestApp::mbox_app();
    // No session: refused, both steps.
    let req = Request::builder()
        .method("POST")
        .uri("/api/export/mbox")
        .header("x-requested-with", "XMLHttpRequest")
        .header("content-type", "application/json")
        .body(Body::from(serde_json::json!({ "kind": "thread", "folder": t.fid("INBOX"), "uid": 10 }).to_string()))
        .unwrap();
    assert_eq!(t.app.clone().oneshot(req).await.unwrap().status(), StatusCode::UNAUTHORIZED);
    let (_, ticket) = t.prepare(serde_json::json!({ "kind": "thread", "folder": t.fid("INBOX"), "uid": 10 })).await;
    let token = ticket["token"].as_str().unwrap();
    let req = Request::builder().uri(format!("/api/export/mbox/{token}")).body(Body::empty()).unwrap();
    assert_eq!(t.app.clone().oneshot(req).await.unwrap().status(), StatusCode::UNAUTHORIZED);
    // A made-up ticket: expired.
    assert_eq!(t.download("0123abcd").await.status(), StatusCode::NOT_FOUND);
    // Preparing is a change: the CSRF header is needed.
    let mut req = Request::builder().method("POST").uri("/api/export/mbox").header("content-type", "application/json");
    for (name, value) in &t.auth {
        if *name != "x-requested-with" {
            req = req.header(*name, value);
        }
    }
    let req = req.body(Body::from(serde_json::json!({ "kind": "thread", "folder": t.fid("INBOX"), "uid": 10 }).to_string())).unwrap();
    assert_eq!(t.app.clone().oneshot(req).await.unwrap().status(), StatusCode::FORBIDDEN);
    // Not cached: not found.
    let (status, _) = t.prepare(serde_json::json!({ "kind": "thread", "folder": t.fid("INBOX"), "uid": 404 })).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_mail_server_failure_stops_the_download() {
    let t = TagTestApp::mbox_app();
    let (_, ticket) = t.prepare(serde_json::json!({ "kind": "thread", "folder": t.fid("INBOX"), "uid": 10 })).await;
    t.mock.fail_with(Some(crate::imap::client::ImapError::ProtocolError("connection lost".into())));
    let response = t.download(ticket["token"].as_str().unwrap()).await;
    assert_eq!(response.status(), StatusCode::OK, "the headers went out before the first message");
    assert!(response.into_body().collect().await.is_err(), "the body ends in an error, so the browser shows the download failed");
}
