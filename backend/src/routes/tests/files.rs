//! Files (`routes::files`, issue #79) through the router: the switch, folder
//! tree uploads and their path rules, streaming limits and the quota, shared
//! blobs, versions with If-Match and conflicts, downloads, the trash, tags
//! and search, Save to Files from mail, the mail attachments place and the
//! realtime event.

use super::*;
use serde_json::json;

const USER: &str = "alice@example.com";

struct Env {
    _data: TempDir,
    _static: TempDir,
    data: String,
    hash: String,
    app: Router,
    auth: (String, String, String),
    services: AppServices,
    inbox: crate::folder_cipher::FolderId,
}

fn env(change: impl FnOnce(&mut AppConfig)) -> Env {
    env_with(change, MockImapClient::new())
}

fn env_with(change: impl FnOnce(&mut AppConfig), imap: MockImapClient) -> Env {
    let data = TempDir::new().unwrap();
    let static_dir = setup_static_dir();
    let data_path = data.path().to_str().unwrap().to_string();
    let mut config = (*test_config_with_imap(static_dir.path().to_str().unwrap(), &data_path)).clone();
    config.files_enabled = true;
    change(&mut config);
    let store = test_store();
    let auth = setup_test_account(&store, USER);
    let inbox = crate::folder_cipher::FolderCipher::from_session_token(&auth.2).encrypt("INBOX");
    let hash = crate::auth::user_data::hash_email(USER);
    provision_user_db(&data_path, &hash);
    let imap_client: Arc<dyn ImapClient> = Arc::new(imap);
    let services = AppServices {
        config: Arc::new(config),
        store,
        imap_client,
        search_engine: test_search_engine(&data_path),
        db_pool_manager: test_db_pool_manager(&data_path),
        ..test_services("/tmp")
    };
    let app = create_router(services.clone());
    Env { _data: data, _static: static_dir, data: data_path, hash, app, auth, services, inbox }
}

impl Env {
    async fn raw(&self, method: &str, uri: &str, headers: &[(&str, &str)], body: Body) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
        let mut req = Request::builder().method(method).uri(uri).header("x-requested-with", "XMLHttpRequest");
        for (name, value) in auth_headers(&self.auth.0, &self.auth.1, &self.auth.2) {
            req = req.header(name, value);
        }
        for (name, value) in headers {
            req = req.header(*name, *value);
        }
        let res = self.app.clone().oneshot(req.body(body).unwrap()).await.unwrap();
        let (status, headers) = (res.status(), res.headers().clone());
        (status, headers, res.into_body().collect().await.unwrap().to_bytes().to_vec())
    }

    async fn json(&self, method: &str, uri: &str, body: Option<serde_json::Value>) -> (StatusCode, serde_json::Value) {
        let body = body.map_or_else(Body::empty, |b| Body::from(b.to_string()));
        let (status, _, bytes) = self.raw(method, uri, &[("content-type", "application/json")], body).await;
        (status, serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null))
    }

    /// A multipart upload: `(field name, file name or None for text, bytes)`.
    async fn upload(&self, query: &str, parts: &[(&str, Option<&str>, &[u8])]) -> (StatusCode, serde_json::Value) {
        let boundary = "XboundaryX";
        let mut body = Vec::new();
        for (name, filename, data) in parts {
            body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
            match filename {
                Some(f) => body.extend_from_slice(
                    format!("Content-Disposition: form-data; name=\"{name}\"; filename=\"{f}\"\r\nContent-Type: application/octet-stream\r\n\r\n").as_bytes(),
                ),
                None => body.extend_from_slice(format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n").as_bytes()),
            }
            body.extend_from_slice(data);
            body.extend_from_slice(b"\r\n");
        }
        body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
        let ct = format!("multipart/form-data; boundary={boundary}");
        let (status, _, bytes) = self.raw("POST", &format!("/api/files{query}"), &[("content-type", &ct)], Body::from(body)).await;
        (status, serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null))
    }

    fn db(&self) -> rusqlite::Connection {
        test_open_db(&self.data, &self.hash)
    }

    /// The user's store (`DATA_DIR/<user>/files`, or `FILES_DIR/<user>`).
    fn files_dir(&self) -> std::path::PathBuf {
        crate::files::store::Store::of(&self.services.config, &self.hash).unwrap().root()
    }

    fn blob_count(&self) -> usize {
        crate::files::store::blob_files(&crate::files::store::Store::of(&self.services.config, &self.hash).unwrap()).len()
    }

    fn tmp_count(&self) -> usize {
        std::fs::read_dir(self.files_dir().join("tmp")).map(|d| d.count()).unwrap_or(0)
    }
}

fn code(v: &serde_json::Value) -> &str {
    v["error"]["code"].as_str().unwrap_or("")
}

fn names(v: &serde_json::Value) -> Vec<String> {
    v["items"].as_array().unwrap().iter().map(|i| i["name"].as_str().unwrap().to_string()).collect()
}

#[tokio::test]
async fn off_unless_enabled_and_only_with_a_session() {
    let e = env(|c| c.files_enabled = false);
    let (status, body) = e.json("GET", "/api/files", None).await;
    assert_eq!((status, code(&body)), (StatusCode::NOT_FOUND, "FILES_DISABLED"));
    let (status, body) = e.json("POST", &format!("/api/messages/{}/1/attachments/0/save-to-files", e.inbox), Some(json!({}))).await;
    assert_eq!((status, code(&body)), (StatusCode::NOT_FOUND, "FILES_DISABLED"));
    let (status, body) = e.json("POST", &format!("/api/messages/{}/1/images/save-to-files", e.inbox), Some(json!({ "src": "data:image/png;base64,AAAA" }))).await;
    assert_eq!((status, code(&body)), (StatusCode::NOT_FOUND, "FILES_DISABLED"));

    let e = env(|_| {});
    let req = Request::builder().uri("/api/files").header("x-requested-with", "XMLHttpRequest").body(Body::empty()).unwrap();
    assert_eq!(e.app.clone().oneshot(req).await.unwrap().status(), StatusCode::UNAUTHORIZED);
    let (status, body) = e.json("GET", "/api/files", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["total"], 0);
}

/// FILES_DIR: uploads, their tmp files and downloads are on the share;
/// nothing of Files is written to DATA_DIR/<user>/files.
#[tokio::test]
async fn files_dir_keeps_the_files_on_the_share() {
    let share = TempDir::new().unwrap();
    let e = env(|c| c.files_dir = Some(share.path().to_string_lossy().into_owned()));
    let (status, body) = e.upload("", &[("file", Some("a.txt"), b"on the share")]).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["files"][0]["id"].as_i64().unwrap();
    assert_eq!(e.files_dir(), share.path().join(&e.hash));
    assert_eq!(e.blob_count(), 1);
    assert!(share.path().join(&e.hash).join("blobs").is_dir());
    assert!(!std::path::Path::new(&e.data).join(&e.hash).join("files").exists(), "nothing in DATA_DIR");
    assert_eq!(e.tmp_count(), 0);
    let (status, _, bytes) = e.raw("GET", &format!("/api/files/{id}/content"), &[], Body::empty()).await;
    assert_eq!((status, bytes.as_slice()), (StatusCode::OK, &b"on the share"[..]));
    // The database stays in DATA_DIR.
    assert_eq!(names(&e.json("GET", "/api/files", None).await.1), ["a.txt"]);
}

/// FILES_DIR set while the files are still in DATA_DIR: Files is refused
/// (503, nothing written to the share), not shown without its contents.
#[tokio::test]
async fn files_left_in_data_dir_refuse_files_until_moved() {
    let share = TempDir::new().unwrap();
    let files_dir = share.path().to_string_lossy().into_owned();
    // Uploaded without FILES_DIR first.
    let e = env(|_| {});
    let (status, body) = e.upload("", &[("file", Some("a.txt"), b"before")]).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let id = body["files"][0]["id"].as_i64().unwrap();
    // The same data with FILES_DIR set.
    let mut config = (*e.services.config).clone();
    config.files_dir = Some(files_dir.clone());
    let services = AppServices { config: Arc::new(config), ..e.services.clone() };
    let moved = Env { app: create_router(services.clone()), services, ..e };
    for (method, uri) in [("GET", "/api/files".to_string()), ("GET", format!("/api/files/{id}/content")), ("GET", "/api/files/usage".to_string())] {
        let (status, body) = moved.json(method, &uri, None).await;
        assert_eq!((status, code(&body)), (StatusCode::SERVICE_UNAVAILABLE, "FILES_STORAGE_UNAVAILABLE"), "{uri}: {body}");
        assert!(!body.to_string().contains(&moved.data), "no paths for the user: {body}");
    }
    let (status, body) = moved.upload("", &[("file", Some("b.txt"), b"after")]).await;
    assert_eq!((status, code(&body)), (StatusCode::SERVICE_UNAVAILABLE, "FILES_STORAGE_UNAVAILABLE"));
    assert!(!share.path().join(&moved.hash).exists(), "nothing written to the share");

    // Moved (as files-move does it): Files is back, with the file.
    assert_eq!(crate::files::relocate::move_all(std::path::Path::new(&moved.data), share.path(), &mut |_| {}), 0);
    let fresh = TempDir::new().unwrap();
    std::fs::rename(share.path().join(&moved.hash), fresh.path().join(&moved.hash)).unwrap();
    // A FILES_DIR moved elsewhere goes with its marker (this DATA_DIR's).
    crate::files::marker::copy_marker(std::path::Path::new(&moved.data), fresh.path()).unwrap();
    // (Another FILES_DIR path: the answer above is not kept for it.)
    let mut config = (*moved.services.config).clone();
    config.files_dir = Some(fresh.path().to_string_lossy().into_owned());
    let services = AppServices { config: Arc::new(config), ..moved.services.clone() };
    let back = Env { app: create_router(services.clone()), services, ..moved };
    let (status, _, bytes) = back.raw("GET", &format!("/api/files/{id}/content"), &[], Body::empty()).await;
    assert_eq!((status, bytes.as_slice()), (StatusCode::OK, &b"before"[..]));
}

/// FILES_DIR set and the database lists files, but the share has none for
/// the user (not mounted): refused, not shown as missing files.
#[tokio::test]
async fn a_missing_share_refuses_files() {
    let share = TempDir::new().unwrap();
    let e = env(|c| c.files_dir = Some(share.path().to_string_lossy().into_owned()));
    let content = crate::files::db::NewContent { sha256: "ab".repeat(32), size: 1, mime: "text/plain".into(), created_by: "web".into(), note: None, source: "upload".into() };
    crate::files::db::add_file(&e.db(), None, "a.txt", &content, crate::files::db::OnExisting::Fail, None, 1).unwrap();
    let (status, body) = e.json("GET", "/api/files", None).await;
    assert_eq!((status, code(&body)), (StatusCode::SERVICE_UNAVAILABLE, "FILES_STORAGE_UNAVAILABLE"), "{body}");
}

/// A FILES_DIR that is another DATA_DIR's (a new install meeting the old
/// share, a test instance on the same share): refused for every user and
/// nothing there touched; the same once FILES_DIR is unset while this
/// DATA_DIR keeps its files in one.
#[tokio::test]
async fn a_files_dir_of_another_data_dir_refuses_files() {
    let share = TempDir::new().unwrap();
    let theirs = TempDir::new().unwrap();
    crate::files::marker::adopt(theirs.path(), share.path()).unwrap();
    std::fs::create_dir_all(share.path().join("ab".repeat(32)).join("blobs")).unwrap();
    let e = env(|c| c.files_dir = Some(share.path().to_string_lossy().into_owned()));
    let (status, body) = e.json("GET", "/api/files", None).await;
    assert_eq!((status, code(&body)), (StatusCode::SERVICE_UNAVAILABLE, "FILES_STORAGE_UNAVAILABLE"), "{body}");
    let (status, _) = e.upload("", &[("file", Some("a.txt"), b"x")]).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(!share.path().join(&e.hash).exists() && !crate::files::marker::data_dir_marked(std::path::Path::new(&e.data)));

    // Ours, then unset: refused rather than shown without contents.
    let mine = TempDir::new().unwrap();
    let e = env(|c| c.files_dir = Some(mine.path().to_string_lossy().into_owned()));
    let (status, body) = e.upload("", &[("file", Some("a.txt"), b"mine")]).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let mut config = (*e.services.config).clone();
    config.files_dir = None;
    let services = AppServices { config: Arc::new(config), ..e.services.clone() };
    let unset = Env { app: create_router(services.clone()), services, ..e };
    let (status, body) = unset.json("GET", "/api/files", None).await;
    assert_eq!((status, code(&body)), (StatusCode::SERVICE_UNAVAILABLE, "FILES_STORAGE_UNAVAILABLE"), "{body}");
}

#[tokio::test]
async fn a_dropped_folder_tree_is_uploaded_with_its_folders() {
    let e = env(|_| {});
    let (status, body) = e
        .upload(
            "",
            &[
                ("path", None, b"Project/Specs/a.docx"),
                ("file", Some("a.docx"), b"docx bytes"),
                ("file", Some("Project/b.txt"), b"text"),
                ("folder", None, b"Project/Empty"),
                // Another spelling of the same folders (case): the same folders;
                // a decomposed name (as macOS writes it) is stored in NFC.
                ("path", None, "PROJECT/specs/ra\u{0308}kning.pdf".as_bytes()),
                ("file", Some("x"), b"%PDF-1.4"),
            ],
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let files: Vec<&str> = body["files"].as_array().unwrap().iter().map(|f| f["name"].as_str().unwrap()).collect();
    assert_eq!(files, ["a.docx", "b.txt", "räkning.pdf"]);
    assert_eq!(body["files"][0]["file_type"], "docs");
    assert_eq!(body["files"][0]["mime"], "application/vnd.openxmlformats-officedocument.wordprocessingml.document");
    let folders: Vec<&str> = body["folders"].as_array().unwrap().iter().map(|f| f["name"].as_str().unwrap()).collect();
    assert_eq!(folders, ["Project", "Specs", "Empty"]);

    let (_, top) = e.json("GET", "/api/files", None).await;
    assert_eq!(names(&top), ["Project"]);
    let project = top["items"][0]["id"].as_i64().unwrap();
    let (_, list) = e.json("GET", &format!("/api/files?parent={project}"), None).await;
    assert_eq!(names(&list), ["Empty", "Specs", "b.txt"], "folders first");
    assert_eq!(list["path"], json!([{ "id": project, "name": "Project" }]));
    let specs = list["items"][1]["id"].as_i64().unwrap();
    let (_, list) = e.json("GET", &format!("/api/files?parent={specs}&sort=name&order=desc"), None).await;
    assert_eq!(names(&list), ["räkning.pdf", "a.docx"]);

    // Unsafe paths and names are refused before anything is written.
    for bad in ["../evil.txt", "/etc/passwd", "a//b.txt", "Project/CON", "x/y:z.txt", "trailing./a.txt"] {
        let (status, body) = e.upload("", &[("path", None, bad.as_bytes()), ("file", Some("f"), b"x")]).await;
        assert_eq!((status, code(&body)), (StatusCode::BAD_REQUEST, "FILES_BAD_NAME"), "{bad}: {body}");
    }
    assert_eq!(e.tmp_count(), 0);
    let (_, top) = e.json("GET", "/api/files", None).await;
    assert_eq!(names(&top), ["Project"]);

    // A file where a folder of the path should be.
    let (status, body) = e.upload("", &[("path", None, b"Project/b.txt/c.txt"), ("file", Some("c"), b"x")]).await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "FILES_NAME_TAKEN"), "{body}");

    // The same name again: kept both (default), a new version, or refused.
    let (_, body) = e.upload(&format!("?parent={project}"), &[("file", Some("B.TXT"), b"other")]).await;
    assert_eq!(body["files"][0]["name"], "B (2).TXT");
    let (_, body) = e.upload(&format!("?parent={project}&conflict=version"), &[("file", Some("b.txt"), b"v2")]).await;
    assert_eq!(body["files"][0]["name"], "b.txt");
    let id = body["files"][0]["id"].as_i64().unwrap();
    let (_, versions) = e.json("GET", &format!("/api/files/{id}/versions"), None).await;
    assert_eq!(versions["versions"].as_array().unwrap().len(), 2);
    let (status, body) = e.upload(&format!("?parent={project}&conflict=fail"), &[("file", Some("b.txt"), b"v3")]).await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "FILES_NAME_TAKEN"));
    let (status, _) = e.upload("?conflict=sometimes", &[("file", Some("z"), b"x")]).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, body) = e.upload("?parent=999", &[("file", Some("z"), b"x")]).await;
    assert_eq!((status, code(&body)), (StatusCode::NOT_FOUND, "FILES_NOT_FOUND"));
}

#[tokio::test]
async fn uploads_stream_within_the_size_limit_and_the_quota() {
    let e = env(|c| {
        c.files_max_upload_mb = 1;
        c.files_quota_mb = 2;
    });
    let mb = vec![7u8; 1024 * 1024];
    let (status, body) = e.upload("", &[("file", Some("big.bin"), &[mb.as_slice(), b"x"].concat())]).await;
    assert_eq!((status, code(&body)), (StatusCode::PAYLOAD_TOO_LARGE, "FILES_TOO_LARGE"), "{body}");
    assert_eq!(body["error"]["detail"], "big.bin");
    assert_eq!((e.tmp_count(), e.blob_count()), (0, 0), "nothing left behind");

    let (status, _) = e.upload("", &[("file", Some("one.bin"), &mb)]).await;
    assert_eq!(status, StatusCode::CREATED);
    // The same bytes again cost nothing.
    let (status, _) = e.upload("", &[("file", Some("copy.bin"), &mb)]).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(e.blob_count(), 1);
    let other: Vec<u8> = vec![8u8; 1024 * 1024];
    let (status, _) = e.upload("", &[("file", Some("two.bin"), &other)]).await;
    assert_eq!(status, StatusCode::CREATED);
    let third: Vec<u8> = vec![9u8; 10];
    let (status, body) = e.upload("", &[("file", Some("three.bin"), &third)]).await;
    assert_eq!((status, code(&body)), (StatusCode::INSUFFICIENT_STORAGE, "FILES_QUOTA_EXCEEDED"), "{body}");
    assert_eq!((e.tmp_count(), e.blob_count()), (0, 2));

    let (_, usage) = e.json("GET", "/api/files/usage", None).await;
    assert_eq!(usage["used_bytes"], 2 * 1024 * 1024);
    assert_eq!(usage["quota_bytes"], 2 * 1024 * 1024);
    assert_eq!(usage["max_upload_bytes"], 1024 * 1024);
    assert_eq!(usage["files"], 3);

    // The administrator's quota for the user.
    let hash = e.hash.clone();
    crate::db::server::with_server_db(&e.services.server_db, move |c| crate::db::server::set_files_quota(c, USER, &hash, Some(3)))
        .await
        .unwrap();
    let (status, _) = e.upload("", &[("file", Some("three.bin"), &third)]).await;
    assert_eq!(status, StatusCode::CREATED);
    let (_, usage) = e.json("GET", "/api/files/usage", None).await;
    assert_eq!(usage["quota_bytes"], 3 * 1024 * 1024);
    let (_, status_body) = e.json("GET", "/api/status", None).await;
    assert_eq!(status_body["files"]["quota_bytes"], 3 * 1024 * 1024, "{status_body}");
}

impl Env {
    /// A raw multipart body (boundary `XboundaryX`) to `POST /api/files`.
    async fn upload_raw(&self, body: Vec<u8>) -> (StatusCode, usize, serde_json::Value) {
        let ct = "multipart/form-data; boundary=XboundaryX";
        let (status, _, bytes) = self.raw("POST", "/api/files", &[("content-type", ct)], Body::from(body)).await;
        (status, bytes.len(), serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null))
    }
}

/// The body limit is off for uploads (file parts stream to disk), so
/// everything else in the form is bounded on its own: text fields, part
/// headers, the number of parts, and what an error repeats.
#[tokio::test]
async fn upload_form_fields_and_headers_are_bounded() {
    let e = env(|c| {
        c.files_max_upload_mb = 8;
        c.files_quota_mb = 16;
    });
    let long = "a".repeat(64 * 1024);

    // A huge `path` is refused before it is read in full, and not echoed.
    let (status, len, body) = e.upload_raw(format!(
        "--XboundaryX\r\nContent-Disposition: form-data; name=\"path\"\r\n\r\n{long}\r\n--XboundaryX--\r\n"
    ).into_bytes()).await;
    assert_eq!((status, code(&body)), (StatusCode::BAD_REQUEST, "FILES_UPLOAD_FAILED"), "{body}");
    assert!(len < 2048, "the answer repeats the field: {len} bytes");

    // A field it does not know is refused, not read and ignored.
    let (status, body) = e.upload("", &[("junk", None, long.as_bytes()), ("file", Some("a.txt"), b"a")]).await;
    assert_eq!((status, code(&body)), (StatusCode::BAD_REQUEST, "FILES_UPLOAD_FAILED"), "{body}");

    // Part headers of many MB.
    let name = "h".repeat(5 * 1024 * 1024);
    let (status, len, body) = e.upload_raw(format!(
        "--XboundaryX\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\n\r\nx\r\n--XboundaryX--\r\n"
    ).into_bytes()).await;
    assert_eq!((status, code(&body)), (StatusCode::PAYLOAD_TOO_LARGE, "FILES_UPLOAD_FAILED"), "{body}");
    assert!(len < 2048);

    // A long bad path (each level a good name, too many of them) is cut in `detail`.
    let path = vec!["d".repeat(200); 40].join("/");
    let (status, body) = e.upload("", &[("path", None, path.as_bytes()), ("file", Some("a.txt"), b"a")]).await;
    assert_eq!((status, code(&body)), (StatusCode::BAD_REQUEST, "FILES_BAD_NAME"), "{body}");
    assert!(body["error"]["detail"].as_str().unwrap().len() < 300, "{body}");

    // At most so many parts.
    let mut many = Vec::new();
    for i in 0..1001 {
        many.extend_from_slice(format!("--XboundaryX\r\nContent-Disposition: form-data; name=\"folder\"\r\n\r\nf{i}\r\n").as_bytes());
    }
    many.extend_from_slice(b"--XboundaryX--\r\n");
    let (status, _, body) = e.upload_raw(many).await;
    assert_eq!((status, code(&body)), (StatusCode::BAD_REQUEST, "FILES_UPLOAD_FAILED"), "{body}");

    // File parts are not counted as form data: 6 MB in one part streams.
    let big = vec![5u8; 6 * 1024 * 1024];
    let (status, body) = e.upload("", &[("path", None, b"Big/six.bin"), ("file", Some("six.bin"), &big)]).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["files"][0]["size"], 6 * 1024 * 1024);
    assert_eq!(e.tmp_count(), 0);
}

/// Uploads streaming at the same time share what the quota leaves, so N
/// of them cannot stage N times the room in `tmp/`; and a user has at most
/// a few going at once.
#[tokio::test]
async fn parallel_uploads_cannot_stage_past_the_quota() {
    let e = env(|c| c.files_quota_mb = 1);
    let (tx, rx) = futures::channel::mpsc::unbounded::<Result<axum::body::Bytes, std::io::Error>>();
    let head = "--XboundaryX\r\nContent-Disposition: form-data; name=\"file\"; filename=\"slow.bin\"\r\n\r\n";
    tx.unbounded_send(Ok(head.into())).unwrap();
    tx.unbounded_send(Ok(vec![1u8; 900 * 1024].into())).unwrap();
    let slow = {
        let (app, auth) = (e.app.clone(), e.auth.clone());
        tokio::spawn(async move {
            let mut req = Request::builder().method("POST").uri("/api/files").header("x-requested-with", "XMLHttpRequest");
            for (name, value) in auth_headers(&auth.0, &auth.1, &auth.2) {
                req = req.header(name, value);
            }
            let req = req.header("content-type", "multipart/form-data; boundary=XboundaryX").body(Body::from_stream(rx)).unwrap();
            app.oneshot(req).await.unwrap().status()
        })
    };
    // Wait until the slow one has its 900 KB in tmp/.
    let tmp = e.files_dir().join("tmp");
    for _ in 0..500 {
        let staged: u64 = std::fs::read_dir(&tmp).map(|d| d.flatten().map(|f| f.metadata().unwrap().len()).sum()).unwrap_or(0);
        if staged >= 900 * 1024 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let other = vec![2u8; 900 * 1024];
    let (status, body) = e.upload("", &[("file", Some("fast.bin"), &other)]).await;
    assert_eq!((status, code(&body)), (StatusCode::INSUFFICIENT_STORAGE, "FILES_QUOTA_EXCEEDED"), "{body}");
    assert_eq!(e.tmp_count(), 1, "only the slow one is staged");

    tx.unbounded_send(Ok("\r\n--XboundaryX--\r\n".into())).unwrap();
    drop(tx);
    assert_eq!(slow.await.unwrap(), StatusCode::CREATED);
    assert_eq!(e.tmp_count(), 0);

    // At most four at once.
    let held: Vec<_> = (0..crate::files::store::MAX_UPLOADS).map(|_| crate::files::store::begin_upload(&crate::files::store::Store::of(&e.services.config, &e.hash).unwrap()).unwrap()).collect();
    let (status, body) = e.upload("", &[("file", Some("a.txt"), b"a")]).await;
    assert_eq!((status, code(&body)), (StatusCode::TOO_MANY_REQUESTS, "FILES_TOO_MANY_UPLOADS"), "{body}");
    drop(held);
    let (status, _) = e.upload("", &[("file", Some("a.txt"), b"a")]).await;
    assert_eq!(status, StatusCode::CREATED);
}

#[tokio::test]
async fn saves_need_if_match_and_a_stale_one_becomes_a_conflict_version() {
    let e = env(|_| {});
    let (_, body) = e.upload("", &[("file", Some("notes.txt"), b"one")]).await;
    let file = body["files"][0].clone();
    let id = file["id"].as_i64().unwrap();
    let etag1 = file["etag"].as_str().unwrap().to_string();
    let uri = format!("/api/files/{id}/content");

    let (status, _, bytes) = e.raw("PUT", &uri, &[], Body::from("two")).await;
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!((status, code(&body)), (StatusCode::PRECONDITION_REQUIRED, "FILES_IF_MATCH_REQUIRED"));

    let quoted1 = format!("\"{etag1}\"");
    let (status, headers, bytes) = e.raw("PUT", &format!("{uri}?note=draft"), &[("if-match", &quoted1)], Body::from("two")).await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&bytes));
    let saved: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let etag2 = saved["etag"].as_str().unwrap().to_string();
    assert_ne!(etag1, etag2);
    assert_eq!(headers["etag"], format!("\"{etag2}\""));

    // Saved by someone who still had version 1: kept, not current, 412.
    let (status, headers, bytes) = e.raw("PUT", &uri, &[("if-match", &quoted1)], Body::from("three")).await;
    assert_eq!(status, StatusCode::PRECONDITION_FAILED);
    let conflict: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(code(&conflict), "FILES_CONFLICT");
    assert_eq!(conflict["etag"], etag2.as_str());
    assert_eq!(headers["etag"], format!("\"{etag2}\""));
    let conflict_id = conflict["conflict_version_id"].as_i64().unwrap();

    let (_, _, current) = e.raw("GET", &uri, &[], Body::empty()).await;
    assert_eq!(current, b"two");
    let (_, versions) = e.json("GET", &format!("/api/files/{id}/versions"), None).await;
    let vs = versions["versions"].as_array().unwrap();
    assert_eq!(vs.len(), 3);
    assert_eq!(vs[0]["id"], conflict_id);
    assert_eq!((vs[0]["conflict"].as_bool(), vs[0]["current"].as_bool()), (Some(true), Some(false)));
    assert_eq!(vs[0]["base_version_id"], file["version_id"]);
    assert_eq!(vs[1]["note"], "draft");
    assert_eq!(vs[1]["current"], true);

    // Its bytes by version, and made current by restoring it.
    let (_, _, old) = e.raw("GET", &format!("{uri}?version={conflict_id}"), &[], Body::empty()).await;
    assert_eq!(old, b"three");
    let (status, restored) = e.json("POST", &format!("/api/files/{id}/versions/{conflict_id}/restore"), None).await;
    assert_eq!(status, StatusCode::OK, "{restored}");
    let (_, _, now) = e.raw("GET", &uri, &[], Body::empty()).await;
    assert_eq!(now, b"three");
    // `*` saves over whatever is current.
    let (status, _, _) = e.raw("PUT", &uri, &[("if-match", "*")], Body::from("four")).await;
    assert_eq!(status, StatusCode::OK);

    let (status, pinned) = e.json("PUT", &format!("/api/files/{id}/versions/{conflict_id}/pin"), Some(json!({ "pinned": true }))).await;
    assert_eq!((status, pinned["pinned"].as_bool()), (StatusCode::OK, Some(true)));
    let (status, _) = e.json("PUT", &format!("/api/files/{id}/versions/999/pin"), Some(json!({ "pinned": true }))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // Usage counts (crate::internal_stats): one upload of 3 bytes, three saves (one a conflict).
    let stats = e.services.db_pool_manager.stats();
    use crate::internal_stats::Key;
    assert_eq!((stats.pending(&e.hash, Key::FilesUploaded), stats.pending(&e.hash, Key::FilesUploadedBytes)), (1, 3));
    assert_eq!((stats.pending(&e.hash, Key::FilesEdited), stats.pending(&e.hash, Key::FilesVersions)), (3, 0));
}

/// The editors (OFFICE_EDITOR_URL) save like any client, as `editor`:
/// a new version with If-Match, a stale one kept as a conflict version, and
/// a file the editor saved in another format (a .doc as .docx) uploaded
/// next to the original.
#[tokio::test]
async fn editor_saves_are_versions_with_if_match_and_conflicts() {
    let e = env(|_| {});
    let docx: &[u8] = b"PK\x03\x04 one";
    let (_, body) = e.upload("", &[("file", Some("Report.docx"), docx), ("file", Some("Old.doc"), b"\xD0\xCF\x11\xE0 ole")]).await;
    let file = body["files"][0].clone();
    let id = file["id"].as_i64().unwrap();
    let etag1 = format!("\"{}\"", file["etag"].as_str().unwrap());
    let uri = format!("/api/files/{id}/content?client=editor");

    let (status, _, bytes) = e.raw("PUT", &uri, &[("if-match", &etag1)], Body::from("PK\x03\x04 two")).await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&bytes));
    let saved: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(saved["mime"], file["mime"], "the type stays the file's");
    // Autosave from a second tab that opened version 1.
    let (status, _, bytes) = e.raw("PUT", &uri, &[("if-match", &etag1)], Body::from("PK\x03\x04 three")).await;
    assert_eq!(status, StatusCode::PRECONDITION_FAILED);
    let conflict: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(conflict["etag"], saved["etag"]);
    let conflict_id = conflict["conflict_version_id"].as_i64().unwrap();
    let created_by: Vec<(i64, String, bool)> = {
        let db = e.db();
        let mut st = db.prepare("SELECT id, created_by, conflict FROM file_versions WHERE file_id = ?1 ORDER BY id").unwrap();
        st.query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().map(Result::unwrap).collect()
    };
    assert_eq!(created_by.iter().map(|(_, by, c)| (by.as_str(), *c)).collect::<Vec<_>>(), [("web", false), ("editor", false), ("editor", true)]);
    assert_eq!(created_by[2].0, conflict_id);
    // "Save mine as current": over the version now current.
    let current = format!("\"{}\"", conflict["etag"].as_str().unwrap());
    let (status, _, _) = e.raw("PUT", &uri, &[("if-match", &current)], Body::from("PK\x03\x04 mine")).await;
    assert_eq!(status, StatusCode::OK);
    let (_, _, now) = e.raw("GET", &format!("/api/files/{id}/content"), &[], Body::empty()).await;
    assert_eq!(now, b"PK\x03\x04 mine");

    // Old.doc saved as Old.docx: a new file of the editor's beside it; the .doc stays.
    let (status, up) = e.upload("?conflict=rename&client=editor", &[("file", Some("Old.docx"), b"PK\x03\x04 new")]).await;
    assert_eq!(status, StatusCode::CREATED, "{up}");
    assert_eq!((up["files"][0]["name"].as_str(), up["files"][0]["source"].as_str()), (Some("Old.docx"), Some("editor")));
    let (_, list) = e.json("GET", "/api/files", None).await;
    assert_eq!(names(&list), ["Old.doc", "Old.docx", "Report.docx"]);
    let (status, _) = e.upload("?client=word", &[("file", Some("x.docx"), b"x")]).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

/// An editor's autosaves of one session take each other's place, so a long
/// editing session cannot fill the quota with a copy every 30 seconds; the
/// opened version and a save without `replace` stay.
#[tokio::test]
async fn editor_autosaves_replace_each_other_within_the_quota() {
    let e = env(|c| c.files_quota_mb = 1);
    let big = vec![b'a'; 400 * 1024];
    let (_, body) = e.upload("", &[("file", Some("Deck.pptx"), &big)]).await;
    let id = body["files"][0]["id"].as_i64().unwrap();
    let mut etag = format!("\"{}\"", body["files"][0]["etag"].as_str().unwrap());
    let put = |etag: String, replace: bool, fill: u8| {
        let uri = format!("/api/files/{id}/content?client=editor{}", if replace { "&replace=true" } else { "" });
        let bytes = vec![fill; 400 * 1024];
        let e = &e;
        async move {
            let (status, _, b) = e.raw("PUT", &uri, &[("if-match", &etag)], Body::from(bytes)).await;
            let v: serde_json::Value = serde_json::from_slice(&b).unwrap_or(serde_json::Value::Null);
            (status, format!("\"{}\"", v["etag"].as_str().unwrap_or("")), v)
        }
    };
    // The first autosave of the session is a version; the next ones replace it.
    let (status, next, _) = put(etag.clone(), true, b'b').await;
    assert_eq!(status, StatusCode::OK, "the opened version is the upload's, not replaceable");
    etag = next;
    for fill in *b"cdef" {
        let (status, next, v) = put(etag.clone(), true, fill).await;
        assert_eq!(status, StatusCode::OK, "{v}");
        etag = next;
    }
    let count: i64 = e.db().query_row("SELECT COUNT(*) FROM file_versions WHERE file_id = ?1", [id], |r| r.get(0)).unwrap();
    assert_eq!(count, 2, "the upload and the session's autosave");
    assert_eq!(e.blob_count(), 2, "the replaced autosaves' bytes are gone");
    let (_, _, now) = e.raw("GET", &format!("/api/files/{id}/content"), &[], Body::empty()).await;
    assert_eq!(now, vec![b'f'; 400 * 1024]);
    // Without replace (as before) a third copy is over the 1 MB quota.
    let (status, _, v) = put(etag.clone(), false, b'g').await;
    assert_eq!((status, code(&v)), (StatusCode::INSUFFICIENT_STORAGE, "FILES_QUOTA_EXCEEDED"), "{v}");
    // Not for other clients: a web save never replaces.
    let uri = format!("/api/files/{id}/content?replace=true");
    let (status, _, _) = e.raw("PUT", &uri, &[("if-match", &etag)], Body::from(vec![b'h'; 10])).await;
    assert_eq!(status, StatusCode::OK);
    let count: i64 = e.db().query_row("SELECT COUNT(*) FROM file_versions WHERE file_id = ?1", [id], |r| r.get(0)).unwrap();
    assert_eq!(count, 3);
}

#[tokio::test]
async fn downloads_are_attachments_sandboxed_with_ranges() {
    let e = env(|_| {});
    let (_, body) = e.upload("", &[("file", Some("page.html"), b"<script>alert(1)</script>")]).await;
    let id = body["files"][0]["id"].as_i64().unwrap();
    let (status, h, bytes) = e.raw("GET", &format!("/api/files/{id}/content"), &[], Body::empty()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bytes, b"<script>alert(1)</script>");
    assert!(h["content-disposition"].to_str().unwrap().starts_with("attachment; filename=\"page.html\""));
    assert_eq!(h["x-content-type-options"], "nosniff");
    assert_eq!(h["content-security-policy"], crate::routes::untrusted::SANDBOX_CSP);
    assert_eq!(h["etag"], format!("\"{}\"", body["files"][0]["etag"].as_str().unwrap()));

    let (status, h, bytes) = e.raw("GET", &format!("/api/files/{id}/content"), &[("range", "bytes=8-12")], Body::empty()).await;
    assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(bytes, b"alert");
    assert_eq!(h["content-range"], "bytes 8-12/25");
    assert!(h["content-disposition"].to_str().unwrap().starts_with("attachment"));

    let (status, _, _) = e.raw("GET", "/api/files/999/content", &[], Body::empty()).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _, _) = e.raw("GET", "/api/files/abc/content", &[], Body::empty()).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// Revalidation and ranges go by the version's ETag: after an older
/// version is restored (its blob is older) a cached copy of the newer one
/// is not "not modified", and a resumed download does not splice two
/// versions.
#[tokio::test]
async fn content_conditionals_follow_the_version_not_the_blob() {
    let e = env(|_| {});
    let (_, body) = e.upload("", &[("file", Some("notes.txt"), b"one")]).await;
    let id = body["files"][0]["id"].as_i64().unwrap();
    let v1 = body["files"][0]["version_id"].as_i64().unwrap();
    let etag1 = format!("\"{}\"", body["files"][0]["etag"].as_str().unwrap());
    let uri = format!("/api/files/{id}/content");
    let (status, h, _) = e.raw("PUT", &uri, &[("if-match", &etag1)], Body::from("two")).await;
    assert_eq!(status, StatusCode::OK);
    let etag2 = h["etag"].to_str().unwrap().to_string();

    let (status, h, bytes) = e.raw("GET", &uri, &[("if-none-match", &etag2)], Body::empty()).await;
    assert_eq!((status, bytes.len()), (StatusCode::NOT_MODIFIED, 0));
    assert_eq!(h["etag"], etag2.as_str());
    let (status, h, _) = e.raw("GET", &uri, &[], Body::empty()).await;
    assert_eq!(status, StatusCode::OK);
    assert!(h.get("last-modified").is_none(), "no blob mtime to revalidate by");

    let (status, _) = e.json("POST", &format!("/api/files/{id}/versions/{v1}/restore"), None).await;
    assert_eq!(status, StatusCode::OK);
    let later = httpdate(std::time::SystemTime::now() + std::time::Duration::from_secs(3600));
    let (status, h, bytes) = e.raw("GET", &uri, &[("if-none-match", &etag2), ("if-modified-since", &later)], Body::empty()).await;
    assert_eq!(status, StatusCode::OK, "a stale copy is not revalidated");
    assert_eq!(bytes, b"one");
    let etag3 = h["etag"].to_str().unwrap().to_string();
    assert_ne!(etag3, etag2);
    let (status, _, _) = e.raw("GET", &uri, &[("if-none-match", &format!("\"x\", {etag3}"))], Body::empty()).await;
    assert_eq!(status, StatusCode::NOT_MODIFIED);
    let (status, _, _) = e.raw("GET", &uri, &[("if-modified-since", &later)], Body::empty()).await;
    assert_eq!(status, StatusCode::OK);

    // A range of a version that is no longer current: all of the new one.
    let (status, _, bytes) = e.raw("GET", &uri, &[("range", "bytes=1-2"), ("if-range", &etag2)], Body::empty()).await;
    assert_eq!((status, bytes.as_slice()), (StatusCode::OK, b"one".as_slice()));
    let (status, _, bytes) = e.raw("GET", &uri, &[("range", "bytes=1-2"), ("if-range", &later)], Body::empty()).await;
    assert_eq!((status, bytes.as_slice()), (StatusCode::OK, b"one".as_slice()));
    let (status, _, bytes) = e.raw("GET", &uri, &[("range", "bytes=1-2"), ("if-range", &etag3)], Body::empty()).await;
    assert_eq!((status, bytes.as_slice()), (StatusCode::PARTIAL_CONTENT, b"ne".as_slice()));
}

fn httpdate(t: std::time::SystemTime) -> String {
    use chrono::{DateTime, Utc};
    DateTime::<Utc>::from(t).format("%a, %d %b %Y %H:%M:%S GMT").to_string()
}

/// The web app shows images and PDFs of Files by a plain link (`<img src>`,
/// pdf.js): the session cookies and `?account_id=`, no header. That must be
/// the user's file, not a 401 that would sign the page out.
#[tokio::test]
async fn content_loads_by_link_with_the_account_in_the_query() {
    let e = env(|_| {});
    let (_, body) = e.upload("", &[("file", Some("Palette.png"), b"\x89PNG fake")]).await;
    let id = body["files"][0]["id"].as_i64().unwrap();
    let get = |uri: String, cookies: bool| {
        let mut req = Request::builder().method("GET").uri(uri);
        if cookies {
            req = req.header("cookie", format!("rav_browser={}; rav_session_{}={}", e.auth.0, e.auth.1, e.auth.2));
        }
        e.app.clone().oneshot(req.body(Body::empty()).unwrap())
    };
    let account = &e.auth.1;
    let res = get(format!("/api/files/{id}/content?account_id={account}"), true).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let res = get(format!("/api/files/{id}/content?version={}&account_id={account}", body["files"][0]["version_id"]), true).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    // Without the cookies (or without the account) it is refused, as for mail attachments.
    let res = get(format!("/api/files/{id}/content?account_id={account}"), false).await.unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    let res = get(format!("/api/files/{id}/content"), true).await.unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn office_files_preview_as_pdf_through_the_mail_converter() {
    let mut e = env(|_| {});
    let docx: &[u8] = b"PK\x03\x04 fake docx";
    let (_, body) = e.upload("", &[("file", Some("Report.docx"), docx), ("file", Some("notes.txt"), b"plain")]).await;
    let (doc, txt) = (body["files"][0]["id"].as_i64().unwrap(), body["files"][1]["id"].as_i64().unwrap());
    // No converter on this server.
    let (status, _, _) = e.raw("GET", &format!("/api/files/{doc}/preview.pdf"), &[], Body::empty()).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let preview = Arc::new(crate::office_preview::OfficePreview::cache_only(&e.data, 1024 * 1024));
    let path = preview.cache_path(&e.hash, "docx", docx).unwrap();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, b"%PDF-1.7 seeded").unwrap();
    e.app = create_router(AppServices { office_preview: Some(preview), ..e.services.clone() });

    let (status, h, bytes) = e.raw("GET", &format!("/api/files/{doc}/preview.pdf"), &[], Body::empty()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(h["content-type"], "application/pdf");
    assert_eq!(h["content-disposition"], "inline; filename=\"Report.pdf\"; filename*=UTF-8''Report.pdf");
    assert_eq!(h["content-security-policy"], crate::routes::untrusted::SANDBOX_CSP);
    assert_eq!(bytes, b"%PDF-1.7 seeded");
    let (status, _, bytes) = e.raw("GET", &format!("/api/files/{txt}/preview.pdf"), &[], Body::empty()).await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert!(String::from_utf8_lossy(&bytes).contains("PREVIEW_UNSUPPORTED_TYPE"));

    // OFFICE_CLI_URL alone: an old Excel file has no converter and is
    // refused before anything is sent (an attempt at this address would be a 503).
    let ole: &[u8] = &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, 0];
    let (_, body) = e.upload("", &[("file", Some("Budget.xls"), ole)]).await;
    let xls = body["files"][0]["id"].as_i64().unwrap();
    let mut config = (*e.services.config).clone();
    config.office_cli_url = Some("http://127.0.0.1:9".into());
    let cli = crate::office_preview::OfficePreview::from_config(&config).unwrap();
    assert!(!cli.handles("xls") && cli.handles("xlsx") && cli.handles("docx"));
    e.app = create_router(AppServices { office_preview: Some(cli), ..e.services.clone() });
    let (status, _, _) = e.raw("GET", &format!("/api/files/{xls}/preview.pdf"), &[], Body::empty()).await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
}

#[tokio::test]
async fn folders_move_rename_trash_restore_and_empty() {
    let e = env(|_| {});
    let (status, a) = e.json("POST", "/api/files/folders", Some(json!({ "name": "A" }))).await;
    assert_eq!(status, StatusCode::CREATED, "{a}");
    let a = a["id"].as_i64().unwrap();
    let (_, b) = e.json("POST", "/api/files/folders", Some(json!({ "parent_id": a, "name": "B" }))).await;
    let b = b["id"].as_i64().unwrap();
    let (status, body) = e.json("POST", "/api/files/folders", Some(json!({ "name": "a" }))).await;
    assert_eq!((status, code(&body), body["error"]["detail"].as_str()), (StatusCode::CONFLICT, "FILES_NAME_TAKEN", Some("A")));

    let (status, body) = e.json("PATCH", &format!("/api/files/{a}"), Some(json!({ "parent_id": b }))).await;
    assert_eq!((status, code(&body)), (StatusCode::BAD_REQUEST, "FILES_MOVE_INTO_ITSELF"));
    let (status, moved) = e.json("PATCH", &format!("/api/files/{b}"), Some(json!({ "parent_id": null, "name": "B2" }))).await;
    assert_eq!(status, StatusCode::OK, "{moved}");
    assert_eq!((moved["parent_id"].is_null(), moved["name"].as_str()), (true, Some("B2")));
    // Absent parent_id: stays.
    let (_, renamed) = e.json("PATCH", &format!("/api/files/{b}"), Some(json!({ "name": "B3" }))).await;
    assert!(renamed["parent_id"].is_null());

    let (_, up) = e.upload(&format!("?parent={a}"), &[("file", Some("x.txt"), b"unique bytes")]).await;
    let x = up["files"][0]["id"].as_i64().unwrap();
    let (status, _) = e.json("DELETE", &format!("/api/files/{a}"), None).await;
    assert_eq!(status, StatusCode::OK);
    let (_, top) = e.json("GET", "/api/files", None).await;
    assert_eq!(names(&top), ["B3"]);
    let (_, trash) = e.json("GET", "/api/files/trash", None).await;
    assert_eq!(names(&trash), ["A"]);
    let (status, body) = e.json("POST", &format!("/api/files/{x}/restore"), None).await;
    assert_eq!((status, code(&body)), (StatusCode::BAD_REQUEST, "FILES_NOT_IN_TRASH"));
    let (status, body) = e.json("PATCH", &format!("/api/files/{x}"), Some(json!({ "name": "y.txt" }))).await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "FILES_IN_TRASH"));
    // Searched as listed: the folder deleted, not what is inside it (that
    // comes back with the folder; on its own Restore refuses it).
    let (_, search) = e.json("GET", "/api/files/search?q=in:trash", None).await;
    assert_eq!(search["total"], 1);
    assert_eq!(names(&search), ["A"]);

    let (status, restored) = e.json("POST", &format!("/api/files/{a}/restore"), None).await;
    assert_eq!((status, restored["trashed_at"].is_null()), (StatusCode::OK, true));
    let (_, inside) = e.json("GET", &format!("/api/files?parent={a}"), None).await;
    assert_eq!(names(&inside), ["x.txt"]);

    e.json("DELETE", &format!("/api/files/{a}"), None).await;
    assert_eq!(e.blob_count(), 1);
    let (status, body) = e.json("POST", "/api/files/trash/empty", Some(json!({ "ids": [x] }))).await;
    assert_eq!((status, code(&body)), (StatusCode::BAD_REQUEST, "FILES_NOT_IN_TRASH"));
    let (status, body) = e.json("POST", "/api/files/trash/empty", None).await;
    assert_eq!((status, body["removed"].as_u64()), (StatusCode::OK, Some(1)));
    assert_eq!(e.blob_count(), 0, "the blob went with its last version");
    let (status, _) = e.json("GET", &format!("/api/files/{x}"), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn tags_and_search() {
    let e = env(|_| {});
    crate::db::tags::create_tag(&e.db(), "t1", "Receipts", "#ff0000").unwrap();
    let (_, up) = e
        .upload(
            "",
            &[
                ("path", None, b"Bank/2026/invoice.pdf"),
                ("file", Some("f"), b"%PDF-1.4 invoice"),
                ("path", None, b"Bank/budget.xlsx"),
                ("file", Some("f"), &[0u8; 3000]),
                ("file", Some("holiday.jpg"), b"jpeg"),
            ],
        )
        .await;
    let invoice = up["files"][0]["id"].as_i64().unwrap();
    let (status, tagged) = e.json("PUT", &format!("/api/files/{invoice}/tags/t1"), None).await;
    assert_eq!((status, tagged["tags"][0]["name"].as_str()), (StatusCode::OK, Some("Receipts")));
    let (status, _) = e.json("PUT", &format!("/api/files/{invoice}/tags/nope"), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    for (q, want) in [
        ("tag:receipts", vec!["invoice.pdf"]),
        ("type:pdf", vec!["invoice.pdf"]),
        ("type:sheets", vec!["budget.xlsx"]),
        ("in:bank type:images", vec![]),
        ("in:2026", vec!["invoice.pdf"]),
        ("in:Bank/2026", vec!["invoice.pdf"]),
        ("larger:2k", vec!["budget.xlsx"]),
        ("holiday", vec!["holiday.jpg"]),
        ("name:BUD", vec!["budget.xlsx"]),
        ("-tag:receipts type:pdf", vec![]),
    ] {
        let (status, body) = e.json("GET", &format!("/api/files/search?q={}", url::form_urlencoded::byte_serialize(q.as_bytes()).collect::<String>()), None).await;
        assert_eq!(status, StatusCode::OK);
        let mut got = names(&body);
        got.sort();
        assert_eq!(got, want, "{q}");
    }
    let (_, body) = e.json("GET", "/api/files/search?q=invoice", None).await;
    assert_eq!(body["items"][0]["path"], "Bank/2026");

    let (status, untagged) = e.json("DELETE", &format!("/api/files/{invoice}/tags/t1"), None).await;
    assert_eq!((status, untagged["tags"].as_array().unwrap().len()), (StatusCode::OK, 0));
}

fn mail_with_attachment(data: &[u8]) -> MockImapClient {
    MockImapClient::new().with_bodies(vec![ImapMessageBody {
        uid: 42,
        text_plain: Some("see attached".into()),
        text_html: None,
        attachments: vec![ImapAttachment {
            filename: Some("Report: Q4.pdf".into()),
            content_type: "application/octet-stream".into(),
            size: data.len(),
            data: data.to_vec(),
            content_id: None,
        }],
        raw_headers: String::new(),
        pgp_status: None,
    }])
}

fn cache_message(e: &Env, uid: u32, flags: &str, attachments: serde_json::Value) {
    let conn = e.db();
    let known: bool = conn.query_row("SELECT EXISTS (SELECT 1 FROM folders WHERE name = 'INBOX')", [], |r| r.get(0)).unwrap();
    if !known {
        crate::db::folders::upsert_folder(&conn, UpsertFolderParams { name: "INBOX", delimiter: None, parent: None, flags_csv: "", is_subscribed: true, total_count: 0, unread_count: 0, uid_validity: 0, highest_modseq: 0 }).unwrap();
    }
    crate::db::messages::upsert_message(&conn, "INBOX", uid, UpsertMessageParams { message_id: None, in_reply_to: None, references_header: None, subject: "Quarterly report", from_address: "bob@example.com", from_name: "Bob", to_json: "[]", cc_json: "[]", date: "2026-12-01", date_epoch: 1_796_000_000 + uid as i64, flags_csv: flags, size: 10, has_attachments: true, snippet: "", reaction: None }).unwrap();
    conn.execute("UPDATE messages SET attachments_json = ?1 WHERE uid = ?2", rusqlite::params![attachments.to_string(), uid]).unwrap();
}

#[tokio::test]
async fn save_to_files_links_back_shares_the_blob_and_copies_the_tags() {
    let pdf = b"%PDF-1.4 the report".to_vec();
    let e = env_with(|_| {}, mail_with_attachment(&pdf));
    let keyword = crate::db::tags::create_tag(&e.db(), "t1", "Work", "#00ff00").unwrap();
    cache_message(&e, 42, &keyword, json!([]));
    let mut rx = e.services.event_bus.subscribe(&e.hash).await;

    let uri = format!("/api/messages/{}/42/attachments/0/save-to-files", e.inbox);
    let (status, f) = e.json("POST", &uri, None).await;
    assert_eq!(status, StatusCode::CREATED, "{f}");
    assert_eq!(f["name"], "Report_ Q4.pdf");
    assert_eq!(f["mime"], "application/pdf");
    assert_eq!(f["source"], "attachment");
    assert_eq!((f["source_message"]["uid"].as_u64(), f["source_message"]["attachment_id"].as_str()), (Some(42), Some("0")));
    assert_eq!(f["tags"][0]["name"], "Work", "the message's tags are copied");
    let (_, top) = e.json("GET", "/api/files", None).await;
    assert_eq!(names(&top), ["Saved from mail"]);
    match rx.try_recv().unwrap() {
        crate::realtime::events::MailEvent::FilesChanged { folders, ids } => {
            assert_eq!(ids, [f["id"].as_i64().unwrap()]);
            assert_eq!(folders, [0, f["parent_id"].as_i64().unwrap()], "the new folder at the top, and the file in it");
        }
        other => panic!("{other:?}"),
    }

    // Again, into a folder of the user's choice, under another name: one blob.
    let (_, dir) = e.json("POST", "/api/files/folders", Some(json!({ "name": "Kvitton" }))).await;
    let (status, g) = e.json("POST", &uri, Some(json!({ "parent_id": dir["id"], "name": "q4.pdf" }))).await;
    assert_eq!(status, StatusCode::CREATED, "{g}");
    assert_eq!(e.blob_count(), 1);
    let (_, _, bytes) = e.raw("GET", &format!("/api/files/{}/content", g["id"]), &[], Body::empty()).await;
    assert_eq!(bytes, pdf);

    let (status, body) = e.json("POST", &format!("/api/messages/{}/42/attachments/5/save-to-files", e.inbox), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

#[tokio::test]
async fn mail_attachments_are_listed_without_mail_machinery() {
    let e = env(|_| {});
    let keyword = crate::db::tags::create_tag(&e.db(), "t1", "Work", "#00ff00").unwrap();
    cache_message(
        &e,
        1,
        "",
        json!([
            { "id": "0", "filename": "budget.xlsx", "content_type": "application/octet-stream", "size": 5000 },
            { "id": "1", "filename": "invite.ics", "content_type": "text/calendar", "size": 300 },
            { "id": "2", "filename": "logo.png", "content_type": "image/png", "size": 100, "inline": true },
        ]),
    );
    cache_message(
        &e,
        2,
        &keyword,
        json!([
            { "id": "0", "filename": "Scan.pdf", "content_type": "application/pdf", "size": 90000 },
            { "id": "1", "filename": "photo.jpg", "content_type": "image/jpeg", "size": 4000 },
        ]),
    );
    let (status, body) = e.json("GET", "/api/files/sources/mail-attachments", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let got: Vec<&str> = body["items"].as_array().unwrap().iter().map(|i| i["filename"].as_str().unwrap()).collect();
    assert_eq!(got, ["Scan.pdf", "photo.jpg", "budget.xlsx"], "newest message first; no invitation, no inline image");
    assert_eq!(body["items"][0]["tags"][0]["name"], "Work", "inherited from the message");
    assert_eq!(body["items"][0]["from_address"], "bob@example.com");

    for (q, want) in [
        ("?type=pdf", vec!["Scan.pdf"]),
        ("?q=tag:work%20type:images", vec!["photo.jpg"]),
        ("?q=larger:10k", vec!["Scan.pdf"]),
        ("?from=nobody", vec![]),
        ("?from=bob", vec!["Scan.pdf", "photo.jpg", "budget.xlsx"]),
        ("?account=Work", vec![]),
    ] {
        let (_, body) = e.json("GET", &format!("/api/files/sources/mail-attachments{q}"), None).await;
        let got: Vec<&str> = body["items"].as_array().unwrap().iter().map(|i| i["filename"].as_str().unwrap()).collect();
        assert_eq!(got, want, "{q}");
    }

    let (_, page) = e.json("GET", "/api/files/sources/mail-attachments?limit=2", None).await;
    assert_eq!(page["next_offset"], 2);
    let (_, rest) = e.json("GET", "/api/files/sources/mail-attachments?limit=2&offset=2", None).await;
    assert_eq!((rest["items"].as_array().unwrap().len(), rest["next_offset"].is_null()), (1, true));

    let (_, grouped) = e.json("GET", "/api/files/sources/mail-attachments?group=message", None).await;
    let groups = grouped["groups"].as_array().unwrap();
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0]["attachments"].as_array().unwrap().len(), 2);
    assert_eq!(groups[0]["subject"], "Quarterly report");

    let (status, chat) = e.json("GET", "/api/files/sources/chat-files", None).await;
    assert_eq!((status, chat["available"].as_bool()), (StatusCode::OK, Some(false)));
}

#[cfg(feature = "matrix")]
fn chat_file(event: &str, ts: i64, room: &str, name: &str, mime: &str, size: u64) -> crate::search::chat::ChatDoc {
    crate::search::chat::ChatDoc {
        account: "main".into(),
        room: room.into(),
        room_name: "Book club".into(),
        network: "signal".into(),
        event_id: event.into(),
        sender: "@bob:example.com".into(),
        sender_name: "Bob".into(),
        ts,
        msgtype: "m.file".into(),
        filename: name.into(),
        content_ts: ts,
        media: json!({"msgtype": "m.file", "body": name, "url": "mxc://example.com/f", "info": {"mimetype": mime, "size": size}}).to_string(),
        ..Default::default()
    }
}

// Chat files exist only with chat (feature `matrix`); without it the place
// answers `available: false` (mail_attachments_are_listed_without_mail_machinery).
#[cfg(feature = "matrix")]
#[tokio::test]
async fn chat_files_are_listed_from_the_users_own_chat_index() {
    let e = env(|_| {});
    // No chat: not available, and no index made by asking.
    let (status, body) = e.json("GET", "/api/files/sources/chat-files", None).await;
    assert_eq!((status, body["available"].as_bool()), (StatusCode::OK, Some(false)), "{body}");
    assert!(!std::path::Path::new(&e.data).join(&e.hash).join("tantivy-chat").exists());

    let ix = e.services.search_engine.open_chat_index(&e.hash).unwrap();
    let mut text = chat_file("$t", 1_000, "!b:example.com", "", "", 0);
    (text.msgtype, text.media, text.body) = ("m.text".into(), String::new(), "see you".into());
    ix.apply(
        vec![
            chat_file("$1", 1_000_000, "!b:example.com", "minutes.pdf", "application/pdf", 90_000),
            chat_file("$2", 2_000_000, "!b:example.com", "budget.xlsx", "application/octet-stream", 5_000),
            chat_file("$3", 3_000_000, "!c:example.com", "photo.jpg", "image/jpeg", 300),
            text,
        ],
        &[],
    )
    .unwrap();

    // No chat client running for the account: what the user removed from
    // their history is not known, so nothing of it is listed.
    let (status, body) = e.json("GET", "/api/files/sources/chat-files", None).await;
    assert_eq!((status, body["available"].as_bool(), body["items"].as_array().map(Vec::len)), (StatusCode::OK, Some(true), Some(0)), "{body}");
    // As if its client ran, with nothing removed.
    crate::routes::files_chat::tests::RUNNING.lock().unwrap().insert(e.hash.clone(), vec!["main".to_string()]);

    let (status, body) = e.json("GET", "/api/files/sources/chat-files", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["available"], true);
    let got: Vec<&str> = body["items"].as_array().unwrap().iter().map(|i| i["filename"].as_str().unwrap()).collect();
    assert_eq!(got, ["photo.jpg", "budget.xlsx", "minutes.pdf"], "newest first, files only");
    let first = &body["items"][0];
    assert_eq!((first["room_id"].as_str(), first["network"].as_str(), first["sender_name"].as_str()), (Some("!c:example.com"), Some("signal"), Some("Bob")));
    assert_eq!((first["date"].as_i64(), first["size"].as_u64(), first["file_type"].as_str()), (Some(3000), Some(300), Some("images")));
    assert_eq!((first["thumbnail"].as_bool(), body["items"][1]["thumbnail"].as_bool()), (Some(false), Some(false)), "listed as m.file: no thumbnail");
    assert_eq!(body["items"][1]["file_type"], "sheets", "by its name when the type sent says nothing");

    for (q, want) in [
        ("?type=pdf", vec!["minutes.pdf"]),
        ("?room=!b:example.com", vec!["budget.xlsx", "minutes.pdf"]),
        ("?q=budget", vec!["budget.xlsx"]),
        ("?sender=Bob&network=signal", vec!["photo.jpg", "budget.xlsx", "minutes.pdf"]),
        ("?sender=@carol:example.com", vec![]),
        ("?network=whatsapp", vec![]),
        ("?after=1970-01-01&before=1970-01-01", vec![]),
        ("?account=external", vec![]),
    ] {
        let (_, body) = e.json("GET", &format!("/api/files/sources/chat-files{q}"), None).await;
        let got: Vec<&str> = body["items"].as_array().unwrap().iter().map(|i| i["filename"].as_str().unwrap()).collect();
        assert_eq!(got, want, "{q}");
    }
    let (status, _) = e.json("GET", "/api/files/sources/chat-files?account=other", None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (_, page) = e.json("GET", "/api/files/sources/chat-files?limit=2", None).await;
    assert_eq!(page["next_offset"], 2);
    let (_, rest) = e.json("GET", "/api/files/sources/chat-files?limit=2&offset=2", None).await;
    assert_eq!((rest["items"].as_array().unwrap().len(), rest["next_offset"].is_null()), (1, true));

    let (_, grouped) = e.json("GET", "/api/files/sources/chat-files?group=chat", None).await;
    let groups = grouped["groups"].as_array().unwrap();
    assert_eq!(groups.len(), 2);
    assert_eq!((groups[0]["room_id"].as_str(), groups[1]["files"].as_array().unwrap().len()), (Some("!c:example.com"), 2));

    // Another user sees none of them.
    let other = setup_test_account(&e.services.store, "bob@example.com");
    provision_user_db(&e.data, &crate::auth::user_data::hash_email("bob@example.com"));
    let req = Request::builder().method("GET").uri("/api/files/sources/chat-files").header("x-requested-with", "XMLHttpRequest");
    let req = auth_headers(&other.0, &other.1, &other.2).into_iter().fold(req, |r, (k, v)| r.header(k, v));
    let res = e.app.clone().oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let theirs: serde_json::Value = serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!((theirs["available"].as_bool(), theirs["items"].as_array().map(Vec::len)), (Some(false), Some(0)));

    // Without a session: nothing.
    let res = e.app.clone().oneshot(Request::builder().uri("/api/files/sources/chat-files").header("x-requested-with", "XMLHttpRequest").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    let res = e
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/files/sources/chat-files/save")
                .header("x-requested-with", "XMLHttpRequest")
                .header("content-type", "application/json")
                .body(Body::from(json!({"room_id": "!b:example.com", "event_id": "$1"}).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    // A list's thumbnail: as the file itself, only with a session and for
    // a room the user's chat client has joined.
    let thumb = "/api/chat/rooms/!b:example.com/media/$1?thumbnail=small";
    let res = e.app.clone().oneshot(Request::builder().uri(thumb).header("x-requested-with", "XMLHttpRequest").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    let req = Request::builder().uri(thumb).header("x-requested-with", "XMLHttpRequest");
    let req = auth_headers(&other.0, &other.1, &other.2).into_iter().fold(req, |r, (k, v)| r.header(k, v));
    let res = e.app.clone().oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
    assert!(matches!(res.status(), StatusCode::NOT_FOUND | StatusCode::SERVICE_UNAVAILABLE), "{}", res.status());
    let (status, _) = e.json("GET", thumb, None).await;
    assert!(matches!(status, StatusCode::NOT_FOUND | StatusCode::SERVICE_UNAVAILABLE), "{status}");
    // No chat client runs here: the file cannot be fetched, nothing is saved.
    let (status, _) = e.json("POST", "/api/files/sources/chat-files/save", Some(json!({"room_id": "!b:example.com", "event_id": "$1"}))).await;
    assert!(matches!(status, StatusCode::NOT_FOUND | StatusCode::SERVICE_UNAVAILABLE), "{status}");
    assert_eq!(e.blob_count(), 0);
}

#[tokio::test]
async fn administrators_set_a_users_quota_and_see_their_use() {
    use super::second_factor::{ADMIN, Env as AdminEnv, USER as ERIK};
    let env = AdminEnv::with(|c| {
        c.rave_admin_require_2fa = false;
        c.files_enabled = true;
        c.files_quota_mb = 50;
    })
    .await;
    let admin = env.session(ADMIN);
    let uri = format!("/api/admin/users/{ERIK}/files-quota");
    let (status, body) = env.send("PUT", &uri, Some(&admin), Some(json!({ "quotaMb": 100 }))).await;
    assert_eq!((status, body["quotaMb"].as_u64()), (StatusCode::OK, Some(100)), "{body}");
    // Not for everyone.
    let erik = env.session(ERIK);
    let (status, _) = env.send("PUT", &uri, Some(&erik), Some(json!({ "quotaMb": 100000 }))).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, list) = env.send("GET", "/api/admin/users", Some(&admin), None).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!((list["filesEnabled"].as_bool(), list["filesQuotaMb"].as_u64()), (Some(true), Some(50)));
    let row = list["users"].as_array().unwrap().iter().find(|u| u["login"] == ERIK).unwrap();
    assert_eq!((row["filesQuotaMb"].as_u64(), row["filesBytes"].as_u64()), (Some(100), Some(0)));

    let (_, usage) = env.send("GET", "/api/files/usage", Some(&erik), None).await;
    assert_eq!(usage["quota_bytes"], 100 * 1024 * 1024);
    let (_, _) = env.send("PUT", &uri, Some(&admin), Some(json!({ "quotaMb": null }))).await;
    let (_, usage) = env.send("GET", "/api/files/usage", Some(&erik), None).await;
    assert_eq!(usage["quota_bytes"], 50 * 1024 * 1024);
}

// ---------------------------------------------------------------------------
// Quick edits of pictures (#107)
// ---------------------------------------------------------------------------

/// A `w`×`h` picture in `format`: the top-left pixel green, the rest red.
fn picture(w: u32, h: u32, format: image::ImageFormat) -> Vec<u8> {
    let mut img = image::RgbImage::from_pixel(w, h, image::Rgb([255, 0, 0]));
    img.put_pixel(0, 0, image::Rgb([0, 255, 0]));
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(img).write_to(&mut out, format).unwrap();
    out.into_inner()
}

fn dims(bytes: &[u8]) -> (u32, u32) {
    let img = image::load_from_memory(bytes).unwrap();
    (img.width(), img.height())
}

impl Env {
    async fn image_edit(&self, id: i64, etag: Option<&str>, ops: serde_json::Value) -> (StatusCode, serde_json::Value) {
        let quoted = etag.map(|e| if e == "*" { e.to_string() } else { format!("\"{e}\"") });
        let mut headers = vec![("content-type", "application/json")];
        if let Some(q) = quoted.as_deref() {
            headers.push(("if-match", q));
        }
        let (status, _, bytes) = self.raw("POST", &format!("/api/files/{id}/image-edit"), &headers, Body::from(json!({ "ops": ops }).to_string())).await;
        (status, serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null))
    }

    async fn content_of(&self, id: i64) -> Vec<u8> {
        self.raw("GET", &format!("/api/files/{id}/content"), &[], Body::empty()).await.2
    }

    fn version_count(&self, id: i64) -> i64 {
        self.db().query_row("SELECT COUNT(*) FROM file_versions WHERE file_id = ?1", [id], |r| r.get(0)).unwrap()
    }
}

#[tokio::test]
async fn image_edits_are_saved_as_a_new_version_in_the_same_format() {
    let e = env(|_| {});
    let (_, body) = e.upload("", &[("file", Some("photo.png"), &picture(40, 20, image::ImageFormat::Png)), ("file", Some("scan.jpg"), &picture(40, 20, image::ImageFormat::Jpeg))]).await;
    let (png, jpg) = (body["files"][0].clone(), body["files"][1].clone());
    let id = png["id"].as_i64().unwrap();
    let mut rx = e.services.event_bus.subscribe(&e.hash).await;

    // Each step on its own.
    for (op, size) in [
        (json!({ "op": "rotate_left" }), (20, 40)),
        (json!({ "op": "rotate_right" }), (40, 20)),
        (json!({ "op": "flip_horizontal" }), (40, 20)),
        (json!({ "op": "flip_vertical" }), (40, 20)),
        (json!({ "op": "resize", "percent": 50 }), (20, 10)),
        (json!({ "op": "resize", "max_side": 10 }), (10, 5)),
        (json!({ "op": "crop", "x": 0.0, "y": 0.0, "width": 0.5, "height": 1.0 }), (5, 5)),
    ] {
        let (status, f) = e.image_edit(id, Some("*"), json!([op.clone()])).await;
        assert_eq!(status, StatusCode::OK, "{op}: {f}");
        assert_eq!((f["id"].as_i64(), f["mime"].as_str(), f["name"].as_str()), (Some(id), Some("image/png"), Some("photo.png")));
        let bytes = e.content_of(id).await;
        assert_eq!(image::guess_format(&bytes).unwrap(), image::ImageFormat::Png, "{op}");
        assert_eq!(dims(&bytes), size, "{op}");
    }
    // A version per edit, the original first in the history.
    assert_eq!(e.version_count(id), 8);
    assert!(matches!(rx.try_recv().unwrap(), crate::realtime::events::MailEvent::FilesChanged { .. }));

    // Chained, on the JPEG: rotated, then the left half kept, then halved; still a JPEG.
    let jid = jpg["id"].as_i64().unwrap();
    let ops = json!([{ "op": "rotate_right" }, { "op": "crop", "x": 0.0, "y": 0.0, "width": 0.5, "height": 1.0 }, { "op": "resize", "percent": 50 }]);
    let (status, f) = e.image_edit(jid, jpg["etag"].as_str(), ops).await;
    assert_eq!(status, StatusCode::OK, "{f}");
    assert_ne!(f["etag"], jpg["etag"]);
    let bytes = e.content_of(jid).await;
    assert_eq!(image::guess_format(&bytes).unwrap(), image::ImageFormat::Jpeg);
    assert_eq!(dims(&bytes), (5, 20));
    assert_eq!(e.version_count(jid), 2);
}

#[tokio::test]
async fn image_edits_apply_the_exif_orientation_first() {
    let e = env(|_| {});
    let jpeg = crate::files::image_edit::tests::jpeg_with_orientation(8, 4, 6);
    let (_, body) = e.upload("", &[("file", Some("upright.jpg"), &jpeg)]).await;
    let f = body["files"][0].clone();
    let id = f["id"].as_i64().unwrap();
    // Shown 4×8: the top half is 4×4, dark (the stored left half).
    let (status, saved) = e.image_edit(id, f["etag"].as_str(), json!([{ "op": "crop", "x": 0, "y": 0, "width": 1, "height": 0.5 }])).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    let img = image::load_from_memory(&e.content_of(id).await).unwrap();
    assert_eq!((img.width(), img.height()), (4, 4));
    assert!(img.to_luma8().get_pixel(2, 2).0[0] < 60);
}

#[tokio::test]
async fn image_edits_need_if_match_and_a_stale_one_is_a_conflict_version() {
    let e = env(|_| {});
    let (_, body) = e.upload("", &[("file", Some("photo.png"), &picture(4, 2, image::ImageFormat::Png))]).await;
    let file = body["files"][0].clone();
    let id = file["id"].as_i64().unwrap();
    let etag1 = file["etag"].as_str().unwrap().to_string();
    let flip = json!([{ "op": "flip_horizontal" }]);

    let (status, body) = e.image_edit(id, None, flip.clone()).await;
    assert_eq!((status, code(&body)), (StatusCode::PRECONDITION_REQUIRED, "FILES_IF_MATCH_REQUIRED"));
    let (status, saved) = e.image_edit(id, Some(&etag1), json!([{ "op": "rotate_right" }])).await;
    assert_eq!(status, StatusCode::OK, "{saved}");

    // An edit of version 1 made in another tab: kept as a conflict version
    // of version 1 edited, the rotated one stays current.
    let (status, conflict) = e.image_edit(id, Some(&etag1), flip.clone()).await;
    assert_eq!((status, code(&conflict)), (StatusCode::PRECONDITION_FAILED, "FILES_CONFLICT"));
    assert_eq!(conflict["etag"], saved["etag"]);
    let cid = conflict["conflict_version_id"].as_i64().unwrap();
    assert_eq!(dims(&e.content_of(id).await), (2, 4));
    let (_, _, kept) = e.raw("GET", &format!("/api/files/{id}/content?version={cid}"), &[], Body::empty()).await;
    assert_eq!(dims(&kept), (4, 2), "the edit of version 1");
    let base: Option<i64> = e.db().query_row("SELECT base_version_id FROM file_versions WHERE id = ?1", [cid], |r| r.get(0)).unwrap();
    assert_eq!(base, file["version_id"].as_i64());

    // An etag that names no version of the file: nothing saved.
    let before = e.version_count(id);
    let (status, body) = e.image_edit(id, Some("999-abcdef"), flip).await;
    assert_eq!((status, code(&body)), (StatusCode::PRECONDITION_FAILED, "FILES_CONFLICT"));
    assert_eq!(e.version_count(id), before);
}

#[tokio::test]
async fn image_edits_take_drawn_marks_over_two_megabytes_and_pixelated_boxes() {
    use base64::Engine;
    let e = env(|_| {});
    let (_, body) = e.upload("", &[("file", Some("photo.png"), &picture(300, 200, image::ImageFormat::Png))]).await;
    let id = body["files"][0]["id"].as_i64().unwrap();
    // Marks drawn at twice the size, as noise that does not compress: a
    // request of several megabytes, over the default body limit.
    let mut seed = 0x2545_f491u32;
    let marks = image::RgbaImage::from_fn(1200, 800, |_, _| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        image::Rgba(seed.to_le_bytes())
    });
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(marks).write_to(&mut out, image::ImageFormat::Png).unwrap();
    let png = base64::engine::general_purpose::STANDARD.encode(out.into_inner());
    assert!(png.len() > 2 << 20);
    let ops = json!([{ "op": "overlay", "png": png }, { "op": "pixelate", "x": 0, "y": 0, "width": 0.5, "height": 0.5 }]);
    let (status, f) = e.image_edit(id, Some("*"), ops).await;
    assert_eq!(status, StatusCode::OK, "{f}");
    let saved = image::load_from_memory(&e.content_of(id).await).unwrap().to_rgb8();
    assert_eq!(saved.dimensions(), (300, 200));
    // The pixelated quarter is blocks of 5 px (300 / 64, rounded up): one colour each.
    let block = crate::files::image_edit::block_size(300, 200);
    assert_eq!(block, 5);
    for (x, y) in [(0, 0), (5, 10), (145, 95)] {
        let c = saved.get_pixel(x, y);
        for dy in 0..block {
            for dx in 0..block {
                assert_eq!(saved.get_pixel(x + dx, y + dy), c, "block at ({x},{y})");
            }
        }
    }
    let (status, body) = e.image_edit(id, Some("*"), json!([{ "op": "overlay", "png": "not a png" }])).await;
    assert_eq!((status, code(&body)), (StatusCode::BAD_REQUEST, "FILES_IMAGE_BAD_OPS"));
}

#[tokio::test]
async fn image_edits_refuse_huge_pictures_bad_steps_and_what_is_not_a_picture() {
    let e = env(|_| {});
    let huge = crate::files::image_edit::tests::png_claiming(10_000, 10_000);
    let (_, body) = e.upload("", &[("file", Some("huge.png"), &huge), ("file", Some("notes.txt"), b"hello"), ("file", Some("photo.png"), &picture(4, 2, image::ImageFormat::Png))]).await;
    let ids: Vec<i64> = body["files"].as_array().unwrap().iter().map(|f| f["id"].as_i64().unwrap()).collect();
    let rotate = json!([{ "op": "rotate_left" }]);

    let (status, body) = e.image_edit(ids[0], Some("*"), rotate.clone()).await;
    assert_eq!((status, code(&body)), (StatusCode::PAYLOAD_TOO_LARGE, "FILES_IMAGE_TOO_LARGE"));
    let (status, body) = e.image_edit(ids[1], Some("*"), rotate.clone()).await;
    assert_eq!((status, code(&body)), (StatusCode::UNSUPPORTED_MEDIA_TYPE, "FILES_IMAGE_UNSUPPORTED"));
    for ops in [json!([]), json!([{ "op": "crop", "x": 0.5, "y": 0, "width": 0.9, "height": 1 }]), json!([{ "op": "resize", "percent": 400 }])] {
        let (status, body) = e.image_edit(ids[2], Some("*"), ops.clone()).await;
        assert_eq!((status, code(&body)), (StatusCode::BAD_REQUEST, "FILES_IMAGE_BAD_OPS"), "{ops}");
    }
    let (status, _) = e.image_edit(ids[2], Some("*"), json!([{ "op": "sharpen" }])).await;
    assert!(status.is_client_error());
    // Nothing was saved.
    for id in ids {
        assert_eq!(e.version_count(id), 1);
    }

    // A mail attachment larger than the upload limit is not decoded.
    let e = env_with(|c| c.files_max_upload_mb = 1, mail_with_attachment(&vec![0u8; 1024 * 1024 + 1]));
    cache_message(&e, 42, "", json!([]));
    let uri = format!("/api/messages/{}/42/attachments/0/save-to-files", e.inbox);
    let (status, body) = e.json("POST", &uri, Some(json!({ "image_ops": rotate }))).await;
    assert_eq!((status, code(&body)), (StatusCode::PAYLOAD_TOO_LARGE, "FILES_TOO_LARGE"));
}

#[tokio::test]
async fn image_edits_of_another_users_file_are_not_found() {
    let e = env(|_| {});
    let (_, body) = e.upload("", &[("file", Some("photo.png"), &picture(4, 2, image::ImageFormat::Png))]).await;
    let id = body["files"][0]["id"].as_i64().unwrap();
    let bob = setup_test_account(&e.services.store, "bob@example.com");
    provision_user_db(&e.data, &crate::auth::user_data::hash_email("bob@example.com"));
    let mut req = Request::builder().method("POST").uri(format!("/api/files/{id}/image-edit")).header("x-requested-with", "XMLHttpRequest").header("content-type", "application/json").header("if-match", "*");
    for (name, value) in auth_headers(&bob.0, &bob.1, &bob.2) {
        req = req.header(name, value);
    }
    let res = e.app.clone().oneshot(req.body(Body::from(json!({ "ops": [{ "op": "rotate_left" }] }).to_string())).unwrap()).await.unwrap();
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(e.version_count(id), 1);
    let (status, _) = e.image_edit(9999, Some("*"), json!([{ "op": "rotate_left" }])).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_gif_edit_is_saved_as_png_next_to_it() {
    let e = env(|_| {});
    let (_, dir) = e.json("POST", "/api/files/folders", Some(json!({ "name": "Pictures" }))).await;
    let gif = picture(4, 2, image::ImageFormat::Gif);
    let (_, body) = e.upload(&format!("?parent={}", dir["id"]), &[("file", Some("anim.gif"), &gif)]).await;
    let f = body["files"][0].clone();
    let id = f["id"].as_i64().unwrap();
    let (status, saved) = e.image_edit(id, f["etag"].as_str(), json!([{ "op": "rotate_right" }])).await;
    assert_eq!(status, StatusCode::CREATED, "{saved}");
    assert_ne!(saved["id"].as_i64(), Some(id));
    assert_eq!((saved["name"].as_str(), saved["mime"].as_str(), saved["parent_id"].as_i64()), (Some("anim.png"), Some("image/png"), dir["id"].as_i64()));
    let bytes = e.content_of(saved["id"].as_i64().unwrap()).await;
    assert_eq!(image::guess_format(&bytes).unwrap(), image::ImageFormat::Png);
    assert_eq!(dims(&bytes), (2, 4));
    // The GIF is as it was.
    assert_eq!(e.content_of(id).await, gif);
    assert_eq!(e.version_count(id), 1);
    // Again: a numbered name beside the first.
    let (status, again) = e.image_edit(id, Some("*"), json!([{ "op": "rotate_left" }])).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_ne!(again["name"], "anim.png");
}

#[tokio::test]
async fn an_edited_mail_attachment_is_saved_to_files_as_a_copy() {
    let jpeg = picture(40, 20, image::ImageFormat::Jpeg);
    let e = env_with(|_| {}, mail_with_attachment(&jpeg));
    cache_message(&e, 42, "", json!([]));
    let uri = format!("/api/messages/{}/42/attachments/0/save-to-files", e.inbox);
    let (status, f) = e.json("POST", &uri, Some(json!({ "name": "photo.jpg", "image_ops": [{ "op": "rotate_left" }, { "op": "resize", "max_side": 10 }] }))).await;
    assert_eq!(status, StatusCode::CREATED, "{f}");
    assert_eq!((f["name"].as_str(), f["mime"].as_str(), f["source"].as_str()), (Some("photo.jpg"), Some("image/jpeg"), Some("attachment")));
    let bytes = e.content_of(f["id"].as_i64().unwrap()).await;
    assert_eq!(image::guess_format(&bytes).unwrap(), image::ImageFormat::Jpeg);
    assert_eq!(dims(&bytes), (5, 10));

    let (status, body) = e.json("POST", &uri, Some(json!({ "image_ops": [{ "op": "crop", "x": 2, "y": 0, "width": 1, "height": 1 }] }))).await;
    assert_eq!((status, code(&body)), (StatusCode::BAD_REQUEST, "FILES_IMAGE_BAD_OPS"));

    // A GIF attachment edited: saved as PNG.
    let e = env_with(|_| {}, mail_with_attachment(&picture(4, 2, image::ImageFormat::Gif)));
    cache_message(&e, 42, "", json!([]));
    let uri = format!("/api/messages/{}/42/attachments/0/save-to-files", e.inbox);
    let (status, f) = e.json("POST", &uri, Some(json!({ "name": "anim.gif", "image_ops": [{ "op": "flip_vertical" }] }))).await;
    assert_eq!(status, StatusCode::CREATED, "{f}");
    assert_eq!((f["name"].as_str(), f["mime"].as_str()), (Some("anim.png"), Some("image/png")));
}

// ---------------------------------------------------------------------------
// Thumbnails for the grid view (#108)
// ---------------------------------------------------------------------------

impl Env {
    fn thumb_files(&self) -> usize {
        let dir = self.files_dir().join(crate::files::store::THUMBS);
        std::fs::read_dir(dir).map(|d| d.flatten().map(|p| std::fs::read_dir(p.path()).map(|f| f.count()).unwrap_or(0)).sum()).unwrap_or(0)
    }
}

#[tokio::test]
async fn pictures_have_cached_thumbnails_that_go_with_the_file() {
    let e = env(|_| {});
    let (_, body) = e.upload("", &[("file", Some("photo.jpg"), &picture(800, 400, image::ImageFormat::Jpeg)), ("file", Some("notes.txt"), b"hello")]).await;
    let (photo, notes) = (body["files"][0].clone(), body["files"][1].clone());
    let id = photo["id"].as_i64().unwrap();
    let etag = photo["etag"].as_str().unwrap();

    let (status, h, bytes) = e.raw("GET", &format!("/api/files/{id}/thumb?v={etag}"), &[], Body::empty()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(h["content-type"], "image/jpeg");
    assert_eq!(h["x-content-type-options"], "nosniff");
    assert!(h["cache-control"].to_str().unwrap().contains("immutable"));
    assert_eq!(dims(&bytes), (256, 128));
    assert_eq!(e.thumb_files(), 1);
    // Again by its ETag: not modified. Without the current etag: revalidated.
    let tag = h["etag"].to_str().unwrap().to_string();
    let (status, _, _) = e.raw("GET", &format!("/api/files/{id}/thumb"), &[("if-none-match", &tag)], Body::empty()).await;
    assert_eq!(status, StatusCode::NOT_MODIFIED);
    let (_, h, _) = e.raw("GET", &format!("/api/files/{id}/thumb?v=stale"), &[], Body::empty()).await;
    assert_eq!(h["cache-control"], "private, no-cache");

    // Not a picture, a folder, another user's file: none.
    let (status, _, bytes) = e.raw("GET", &format!("/api/files/{}/thumb", notes["id"]), &[], Body::empty()).await;
    assert_eq!((status, code(&serde_json::from_slice(&bytes).unwrap())), (StatusCode::UNSUPPORTED_MEDIA_TYPE, "FILES_NO_THUMBNAIL"));
    let (_, dir) = e.json("POST", "/api/files/folders", Some(json!({ "name": "Pictures" }))).await;
    let (status, _, _) = e.raw("GET", &format!("/api/files/{}/thumb", dir["id"]), &[], Body::empty()).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let bob = setup_test_account(&e.services.store, "bob@example.com");
    provision_user_db(&e.data, &crate::auth::user_data::hash_email("bob@example.com"));
    let mut req = Request::builder().method("GET").uri(format!("/api/files/{id}/thumb")).header("x-requested-with", "XMLHttpRequest");
    for (name, value) in auth_headers(&bob.0, &bob.1, &bob.2) {
        req = req.header(name, value);
    }
    let res = e.app.clone().oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(res.status(), StatusCode::NOT_FOUND);

    // A broken picture is remembered as having none.
    let (_, body) = e.upload("", &[("file", Some("broken.png"), b"\x89PNG not really")]).await;
    let (status, _, _) = e.raw("GET", &format!("/api/files/{}/thumb", body["files"][0]["id"]), &[], Body::empty()).await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(e.thumb_files(), 2);

    // Deleted for good: the thumbnail goes with the blob.
    e.json("DELETE", &format!("/api/files/{id}"), None).await;
    let (status, _) = e.json("POST", "/api/files/trash/empty", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(e.thumb_files(), 1);
}

/// An office converter whose slots and wait queue are all taken: the next
/// conversion is busy (and nothing is ever sent to the address).
fn busy_converter(data: &str) -> Arc<crate::office_preview::OfficePreview> {
    let p = crate::office_preview::OfficePreview::new("http://127.0.0.1:9", data, 1 << 20, std::time::Duration::from_secs(5), 1 << 20, 1).unwrap();
    p.saturate_for_test();
    Arc::new(p)
}

#[tokio::test]
async fn an_office_thumbnail_while_the_converter_is_busy_is_503_to_retry() {
    let mut e = env(|_| {});
    let (_, body) = e.upload("", &[("file", Some("Report.docx"), b"PK\x03\x04 fake docx"), ("file", Some("notes.txt"), b"plain")]).await;
    let (doc, txt) = (body["files"][0]["id"].as_i64().unwrap(), body["files"][1]["id"].as_i64().unwrap());
    e.app = create_router(AppServices { office_preview: Some(busy_converter(&e.data)), ..e.services.clone() });
    let (status, h, bytes) = e.raw("GET", &format!("/api/files/{doc}/thumb"), &[], Body::empty()).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(h["retry-after"], crate::files::thumbs::BUSY_RETRY_AFTER);
    assert!(String::from_utf8_lossy(&bytes).contains("PREVIEW_BUSY"));
    assert_eq!(e.thumb_files(), 0, "nothing remembered: asked again later");
    // A file with no thumbnail stays 415.
    let (status, _, _) = e.raw("GET", &format!("/api/files/{txt}/thumb"), &[], Body::empty()).await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
}

// ---------------------------------------------------------------------------
// Thumbnails of mail attachments (#115)
// ---------------------------------------------------------------------------

fn attachment(name: &str, ct: &str, data: &[u8]) -> ImapAttachment {
    ImapAttachment { filename: Some(name.into()), content_type: ct.into(), size: data.len(), data: data.to_vec(), content_id: None }
}

/// Message 42 with a picture, a PDF, a broken picture, an encrypted part
/// and a PDF that kills the (fake) worker.
fn mail_with_pictures() -> MockImapClient {
    MockImapClient::new().with_bodies(vec![ImapMessageBody {
        uid: 42,
        text_plain: Some("photos".into()),
        text_html: None,
        attachments: vec![
            attachment("photo.jpg", "image/jpeg", &picture(800, 400, image::ImageFormat::Jpeg)),
            attachment("scan.pdf", "application/pdf", &crate::ocr::pdf_thumb::tests::fixture("page.pdf")),
            attachment("broken.png", "image/png", b"\x89PNG not really"),
            attachment("encrypted.asc", "application/octet-stream", b"-----BEGIN PGP MESSAGE-----"),
            attachment("crash.pdf", "application/pdf", b"%PDF-1.7 crash"),
        ],
        raw_headers: String::new(),
        pgp_status: None,
    }])
}

impl Env {
    fn mail_thumbs_dir(&self) -> std::path::PathBuf {
        std::path::Path::new(&self.data).join(&self.hash).join(crate::files::mail_thumbs::DIR)
    }

    fn mail_thumb_files(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.mail_thumbs_dir()).map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect()).unwrap_or_default();
        names.sort();
        names
    }

    /// INBOX known with this UIDVALIDITY (0: not known yet).
    fn inbox_validity(&self, uid_validity: u32) {
        crate::db::folders::upsert_folder(&self.db(), UpsertFolderParams { name: "INBOX", delimiter: None, parent: None, flags_csv: "", is_subscribed: true, total_count: 1, unread_count: 0, uid_validity, highest_modseq: 0 }).unwrap();
    }

    async fn mail_thumb(&self, part: usize, headers: &[(&str, &str)]) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
        self.raw("GET", &format!("/api/messages/{}/42/attachments/{part}/thumb?size=small", self.inbox), headers, Body::empty()).await
    }
}

#[tokio::test]
async fn mail_attachment_thumbnails_are_made_cached_and_kept_by_message() {
    let jpeg = crate::files::thumbs::tests::fake_worker();
    let e = env_with(|_| {}, mail_with_pictures());
    e.inbox_validity(7);

    // Only with a session.
    let uri = format!("/api/messages/{}/42/attachments/0/thumb", e.inbox);
    let req = Request::builder().uri(&uri).header("x-requested-with", "XMLHttpRequest").body(Body::empty()).unwrap();
    assert_eq!(e.app.clone().oneshot(req).await.unwrap().status(), StatusCode::UNAUTHORIZED);
    let (status, _, _) = e.raw("GET", &format!("{uri}?size=huge"), &[], Body::empty()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // A picture: made, hardened, cached for good under the message's key.
    let (status, h, bytes) = e.mail_thumb(0, &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(h["content-type"], "image/jpeg");
    assert_eq!(h["x-content-type-options"], "nosniff");
    assert!(h.contains_key("content-security-policy"));
    assert_eq!(h["cache-control"], "private, max-age=31536000, immutable");
    assert_eq!(dims(&bytes), (256, 128));
    let key = crate::files::mail_thumbs::message_key("INBOX", 7, 42, 0);
    assert_eq!(h["etag"].to_str().unwrap(), format!("\"t-{key}\""));
    assert_eq!(e.mail_thumb_files(), std::slice::from_ref(&key));
    let (status, _, _) = e.mail_thumb(0, &[("if-none-match", h["etag"].to_str().unwrap())]).await;
    assert_eq!(status, StatusCode::NOT_MODIFIED);
    // The cache answers (the message is not decoded again).
    let marker = picture(3, 2, image::ImageFormat::Jpeg);
    std::fs::write(e.mail_thumbs_dir().join(&key), &marker).unwrap();
    let (_, _, bytes) = e.mail_thumb(0, &[]).await;
    assert_eq!(bytes, marker);
    // The grid asks for the same picture.
    let (status, _, bytes) = e.raw("GET", &format!("{uri}?size=grid"), &[], Body::empty()).await;
    assert_eq!((status, bytes), (StatusCode::OK, marker));

    // A PDF's first page, from the worker.
    let (status, h, bytes) = e.mail_thumb(1, &[]).await;
    assert_eq!((status, h["content-type"].to_str().unwrap()), (StatusCode::OK, "image/jpeg"));
    assert_eq!(bytes, jpeg);

    // A broken picture and an encrypted part: none, remembered.
    for part in [2, 3] {
        let (status, _, body) = e.mail_thumb(part, &[]).await;
        assert_eq!((status, code(&serde_json::from_slice(&body).unwrap())), (StatusCode::UNSUPPORTED_MEDIA_TYPE, "FILES_NO_THUMBNAIL"), "part {part}");
        let none = e.mail_thumbs_dir().join(crate::files::mail_thumbs::message_key("INBOX", 7, 42, part));
        assert_eq!(std::fs::metadata(&none).unwrap().len(), 0, "part {part}");
    }
    // The worker dies on it: tried again once, then remembered as none.
    let crash = e.mail_thumbs_dir().join(crate::files::mail_thumbs::message_key("INBOX", 7, 42, 4));
    assert_eq!(e.mail_thumb(4, &[]).await.0, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert!(!crash.exists());
    assert_eq!(e.mail_thumb(4, &[]).await.0, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(std::fs::metadata(&crash).unwrap().len(), 0);

    // No such part.
    assert_eq!(e.mail_thumb(9, &[]).await.0, StatusCode::NOT_FOUND);

    // Another user cannot use this user's folder ids, nor their cache.
    let bob = setup_test_account(&e.services.store, "bob@example.com");
    let bob_hash = crate::auth::user_data::hash_email("bob@example.com");
    provision_user_db(&e.data, &bob_hash);
    let mut req = Request::builder().method("GET").uri(&uri).header("x-requested-with", "XMLHttpRequest");
    for (name, value) in auth_headers(&bob.0, &bob.1, &bob.2) {
        req = req.header(name, value);
    }
    let res = e.app.clone().oneshot(req.body(Body::empty()).unwrap()).await.unwrap();
    assert!(res.status().is_client_error(), "{}", res.status());
    assert!(!std::path::Path::new(&e.data).join(&bob_hash).join(crate::files::mail_thumbs::DIR).exists());
}

#[tokio::test]
async fn an_office_attachment_thumbnail_while_the_converter_is_busy_is_503_to_retry() {
    let docx = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
    let mail = MockImapClient::new().with_bodies(vec![ImapMessageBody {
        uid: 42,
        text_plain: Some("report".into()),
        text_html: None,
        attachments: vec![attachment("Report.docx", docx, b"PK\x03\x04 fake docx")],
        raw_headers: String::new(),
        pgp_status: None,
    }]);
    let mut e = env_with(|_| {}, mail);
    e.inbox_validity(7);
    let (status, _, _) = e.mail_thumb(0, &[]).await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE, "no converter: none");
    e.app = create_router(AppServices { office_preview: Some(busy_converter(&e.data)), ..e.services.clone() });
    let (status, h, bytes) = e.mail_thumb(0, &[]).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(h["retry-after"], crate::files::thumbs::BUSY_RETRY_AFTER);
    assert!(String::from_utf8_lossy(&bytes).contains("PREVIEW_BUSY"));
    assert!(e.mail_thumb_files().is_empty(), "nothing remembered: asked again later");
}

/// Office documents get the first page of their PDF as the thumbnail, in
/// Files and in Mail attachments, through the preview's converter and its
/// cache (here pre-seeded, as with OFFICE_PREVIEW_CACHE_ONLY); without a
/// converter they keep their icon and nothing is remembered.
#[tokio::test]
async fn office_thumbnails_in_files_and_mail_attachments_come_from_the_preview_cache() {
    let jpeg = crate::files::thumbs::tests::fake_worker();
    let docx: &[u8] = b"PK\x03\x04 fake docx";
    const DOCX: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
    let mail = MockImapClient::new().with_bodies(vec![ImapMessageBody {
        uid: 42,
        text_plain: Some("the report".into()),
        text_html: None,
        attachments: vec![attachment("Report.docx", DOCX, docx)],
        raw_headers: String::new(),
        pgp_status: None,
    }]);
    let mut e = env_with(|_| {}, mail);
    e.inbox_validity(7);
    let (_, body) = e.upload("", &[("file", Some("Report.docx"), docx)]).await;
    let doc = body["files"][0]["id"].as_i64().unwrap();

    // No converter: the icon, nothing kept.
    let (status, _, _) = e.raw("GET", &format!("/api/files/{doc}/thumb"), &[], Body::empty()).await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(e.mail_thumb(0, &[]).await.0, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert!(e.mail_thumb_files().is_empty(), "a converter configured later makes it");

    let preview = Arc::new(crate::office_preview::OfficePreview::cache_only(&e.data, 1024 * 1024));
    let path = preview.cache_path(&e.hash, "docx", docx).unwrap();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, crate::ocr::pdf_thumb::tests::fixture("page.pdf")).unwrap();
    e.app = create_router(AppServices { office_preview: Some(preview), ..e.services.clone() });

    let (status, h, bytes) = e.raw("GET", &format!("/api/files/{doc}/thumb"), &[], Body::empty()).await;
    assert_eq!((status, h["content-type"].to_str().unwrap()), (StatusCode::OK, "image/jpeg"));
    assert_eq!(bytes, jpeg);
    let (status, h, bytes) = e.mail_thumb(0, &[]).await;
    assert_eq!((status, h["content-type"].to_str().unwrap()), (StatusCode::OK, "image/jpeg"));
    assert_eq!(bytes, jpeg);
    assert_eq!(e.mail_thumb_files(), [crate::files::mail_thumbs::message_key("INBOX", 7, 42, 0)]);
}

#[tokio::test]
async fn without_a_known_uidvalidity_mail_thumbnails_are_kept_by_content() {
    let e = env_with(|_| {}, mail_with_pictures());
    e.inbox_validity(0);
    let (status, h, bytes) = e.mail_thumb(0, &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(h["cache-control"], "private, no-cache");
    assert_eq!(dims(&bytes), (256, 128));
    let key = crate::files::mail_thumbs::content_key(&picture(800, 400, image::ImageFormat::Jpeg));
    assert_eq!(e.mail_thumb_files(), [key]);
    let (status, _, _) = e.mail_thumb(0, &[("if-none-match", h["etag"].to_str().unwrap())]).await;
    assert_eq!(status, StatusCode::NOT_MODIFIED);
}

/// The parts of a zip, by name.
fn zip_parts(bytes: &[u8]) -> std::collections::HashMap<String, String> {
    use std::io::Read;
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("a zip");
    (0..z.len())
        .map(|i| {
            let mut f = z.by_index(i).unwrap();
            let mut s = String::new();
            f.read_to_string(&mut s).unwrap();
            (f.name().unwrap().to_string(), s)
        })
        .collect()
}

#[tokio::test]
async fn new_documents_are_valid_office_files_with_unique_names() {
    let e = env(|_| {});
    let mut rx = e.services.event_bus.subscribe(&e.hash).await;
    let kinds = [
        ("document", "Untitled document", "Untitled document.docx", "wordprocessingml.document", "word/document.xml", "wordprocessingml.document.main+xml"),
        ("spreadsheet", "Untitled spreadsheet", "Untitled spreadsheet.xlsx", "spreadsheetml.sheet", "xl/workbook.xml", "spreadsheetml.sheet.main+xml"),
        ("presentation", "Untitled presentation", "Untitled presentation.pptx", "presentationml.presentation", "ppt/presentation.xml", "presentationml.presentation.main+xml"),
    ];
    for (kind, name, file, mime, main, main_type) in kinds {
        let (status, f) = e.json("POST", "/api/files/new", Some(json!({ "type": kind, "name": name }))).await;
        assert_eq!(status, StatusCode::CREATED, "{f}");
        assert_eq!(f["name"], file);
        assert_eq!(f["mime"], format!("application/vnd.openxmlformats-officedocument.{mime}"));
        assert_eq!((f["parent_id"].is_null(), f["source"].as_str()), (true, Some("new")));
        let parts = zip_parts(&e.content_of(f["id"].as_i64().unwrap()).await);
        assert!(parts.contains_key(main), "{kind}: {:?}", parts.keys());
        assert!(parts["[Content_Types].xml"].contains(main_type), "{kind}");
        match rx.try_recv().unwrap() {
            crate::realtime::events::MailEvent::FilesChanged { folders, ids } => {
                assert_eq!((folders, ids), (vec![0], vec![f["id"].as_i64().unwrap()]));
            }
            other => panic!("unexpected {other:?}"),
        }
    }
    // A taken name gets a number, an extension is not doubled, and the same
    // kind shares one blob.
    let blobs = e.blob_count();
    let (status, f) = e.json("POST", "/api/files/new", Some(json!({ "type": "document", "name": "Untitled document.docx" }))).await;
    assert_eq!(status, StatusCode::CREATED, "{f}");
    let second = f["name"].as_str().unwrap().to_string();
    assert!(second != "Untitled document.docx" && second.starts_with("Untitled document") && second.ends_with(".docx"), "{second}");
    assert_eq!(e.blob_count(), blobs);

    // In a folder.
    let (_, folder) = e.json("POST", "/api/files/folders", Some(json!({ "name": "Plans" }))).await;
    let (status, f) = e.json("POST", "/api/files/new", Some(json!({ "type": "spreadsheet", "parent_id": folder["id"], "name": "Budget" }))).await;
    assert_eq!((status, f["name"].as_str(), f["parent_id"].as_i64()), (StatusCode::CREATED, Some("Budget.xlsx"), folder["id"].as_i64()), "{f}");

    // Refused: another type, a bad name, a folder that is gone or in the trash.
    let (status, _) = e.json("POST", "/api/files/new", Some(json!({ "type": "picture", "name": "x" }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, body) = e.json("POST", "/api/files/new", Some(json!({ "type": "document", "name": "a/b" }))).await;
    assert_eq!((status, code(&body)), (StatusCode::BAD_REQUEST, "FILES_BAD_NAME"), "{body}");
    let (status, body) = e.json("POST", "/api/files/new", Some(json!({ "type": "document", "parent_id": 9999, "name": "x" }))).await;
    assert_eq!((status, code(&body)), (StatusCode::NOT_FOUND, "FILES_NOT_FOUND"), "{body}");
    let (status, _) = e.json("DELETE", &format!("/api/files/{}", folder["id"]), None).await;
    assert!(status.is_success());
    let (status, body) = e.json("POST", "/api/files/new", Some(json!({ "type": "document", "parent_id": folder["id"], "name": "x" }))).await;
    assert_eq!((status, code(&body)), (StatusCode::CONFLICT, "FILES_IN_TRASH"), "{body}");
    assert_eq!(e.tmp_count(), 0);
}

#[tokio::test]
async fn new_documents_count_against_the_quota() {
    let e = env(|c| c.files_quota_mb = 1);
    let full = vec![7u8; 1024 * 1024 - 100];
    let (status, _) = e.upload("", &[("file", Some("full.bin"), &full)]).await;
    assert_eq!(status, StatusCode::CREATED);
    for kind in ["document", "spreadsheet", "presentation"] {
        let (status, body) = e.json("POST", "/api/files/new", Some(json!({ "type": kind, "name": "New" }))).await;
        assert_eq!((status, code(&body)), (StatusCode::INSUFFICIENT_STORAGE, "FILES_QUOTA_EXCEEDED"), "{kind}: {body}");
    }
    assert_eq!((e.tmp_count(), e.blob_count()), (0, 1), "nothing left behind");
    let (_, top) = e.json("GET", "/api/files", None).await;
    assert_eq!(names(&top), ["full.bin"]);
}

fn data_uri(mime: &str, bytes: &[u8]) -> String {
    use base64::Engine;
    format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes))
}

#[tokio::test]
async fn a_picture_embedded_in_a_mail_is_saved_like_an_attachment() {
    let e = env(|_| {});
    let keyword = crate::db::tags::create_tag(&e.db(), "t1", "Work", "#00ff00").unwrap();
    cache_message(&e, 42, &keyword, json!([]));
    let uri = format!("/api/messages/{}/42/images/save-to-files", e.inbox);
    let png = picture(4, 3, image::ImageFormat::Png);

    // The bytes of a data: URI (line breaks as some mailers write them).
    let mut src = data_uri("image/png", &png);
    src.insert(40, '\n');
    let (status, f) = e.json("POST", &uri, Some(json!({ "src": src }))).await;
    assert_eq!(status, StatusCode::CREATED, "{f}");
    assert_eq!((f["name"].as_str(), f["mime"].as_str()), (Some("image.png"), Some("image/png")));
    assert_eq!(f["source"], "attachment");
    assert_eq!(f["source_message"]["uid"].as_u64(), Some(42), "linked back to the message");
    assert_eq!(f["tags"][0]["name"], "Work", "the message's tags are copied");
    let (_, top) = e.json("GET", "/api/files", None).await;
    assert_eq!(names(&top), ["Saved from mail"]);
    assert_eq!(e.content_of(f["id"].as_i64().unwrap()).await, png);

    // Into a folder, under another name; the type is the bytes', not the label's.
    let (_, dir) = e.json("POST", "/api/files/folders", Some(json!({ "name": "Bilder" }))).await;
    let jpeg = picture(2, 2, image::ImageFormat::Jpeg);
    let (status, g) = e.json("POST", &uri, Some(json!({ "src": data_uri("image/png", &jpeg), "parent_id": dir["id"], "name": "logo.jpg" }))).await;
    assert_eq!(status, StatusCode::CREATED, "{g}");
    assert_eq!((g["name"].as_str(), g["parent_id"].as_i64()), (Some("logo.jpg"), dir["id"].as_i64()));
    let (status, g) = e.json("POST", &uri, Some(json!({ "src": data_uri("image/png", &jpeg) }))).await;
    assert_eq!((status, g["name"].as_str()), (StatusCode::CREATED, Some("image.jpg")));

    // Not pictures: SVG (it can carry script), other types, broken base64.
    for src in [
        data_uri("image/svg+xml", b"<svg xmlns='http://www.w3.org/2000/svg'><script>alert(1)</script></svg>"),
        data_uri("text/html", &png),
        "data:image/png,plain".to_string(),
        "data:image/png;base64,***".to_string(),
        data_uri("image/png", b"not a picture at all"),
    ] {
        let (status, body) = e.json("POST", &uri, Some(json!({ "src": src }))).await;
        assert_eq!((status, code(&body)), (StatusCode::UNSUPPORTED_MEDIA_TYPE, "FILES_IMAGE_UNSUPPORTED"), "{src:.40}");
    }

    // No larger than the image proxy fetches.
    let mut big = png.clone();
    big.resize(crate::image_proxy::MAX_BYTES + 3, 0);
    let (status, body) = e.json("POST", &uri, Some(json!({ "src": data_uri("image/png", &big) }))).await;
    assert_eq!((status, code(&body)), (StatusCode::PAYLOAD_TOO_LARGE, "FILES_TOO_LARGE"));

    // Anything else is not fetched by the server.
    let (status, _) = e.json("POST", &uri, Some(json!({ "src": "https://img.example/cat.png" }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, body) = e.json("POST", &uri, Some(json!({ "src": format!("/api/img/{}/1/2/3", e.hash) }))).await;
    assert_eq!((status, code(&body)), (StatusCode::NOT_FOUND, "FILES_IMAGE_UNAVAILABLE"), "no image proxy here");
    assert_eq!(e.blob_count(), 2);
}

#[tokio::test]
async fn a_remote_picture_is_saved_through_the_image_proxy_for_its_user_only() {
    let e = env(|_| {});
    cache_message(&e, 42, "", json!([]));
    let proxy = Arc::new(crate::image_proxy::ImageProxy::new(&e.data, 0).unwrap());
    crate::image_proxy::install_for_this_thread(proxy.clone());
    let png = picture(5, 5, image::ImageFormat::Png);
    let remote = "https://img.example/news/Katt%20%C3%A5.png?w=600";
    // Fetched before, by the message's view: the save takes it from the cache.
    proxy.seed_cache(&e.hash, remote, &png, "image/png");
    let html = proxy.rewrite_html(&format!(r#"<img src="{remote}">"#), &e.hash, "https://mail.example.com").html;
    let src = html.split('"').nth(1).unwrap().to_string();
    assert!(src.starts_with("https://mail.example.com/api/img/"), "{src}");

    let uri = format!("/api/messages/{}/42/images/save-to-files", e.inbox);
    let (status, f) = e.json("POST", &uri, Some(json!({ "src": src }))).await;
    assert_eq!(status, StatusCode::CREATED, "{f}");
    assert_eq!((f["name"].as_str(), f["mime"].as_str()), (Some("Katt å.png"), Some("image/png")), "named after the address");
    assert_eq!(f["source_message"]["uid"].as_u64(), Some(42));
    assert_eq!(e.content_of(f["id"].as_i64().unwrap()).await, png);

    // Another user's address, a forged signature, a malformed one: not found.
    let other = src.replace(&e.hash, &"0".repeat(e.hash.len()));
    let (prefix, sig_and_u) = src.rsplit_once('/').map(|(a, u)| (a.rsplit_once('/').unwrap().0.to_string(), u.to_string())).unwrap();
    let forged = format!("{prefix}/{}/{sig_and_u}", "ab".repeat(16));
    for bad in [other, forged, format!("{src}/extra")] {
        let (status, body) = e.json("POST", &uri, Some(json!({ "src": bad }))).await;
        assert_eq!((status, code(&body)), (StatusCode::NOT_FOUND, "FILES_IMAGE_UNAVAILABLE"), "{bad}");
    }
}

// ---------------------------------------------------------------------------
// The text inside files (`files::text`, `search::files`)
// ---------------------------------------------------------------------------

fn testdata(path: &str) -> Vec<u8> {
    std::fs::read(format!("{}/testdata/{path}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

impl Env {
    fn indexer(&self) -> crate::files::text::Indexer {
        crate::files::text::Indexer::new(self.services.search_engine.clone(), self.services.db_pool_manager.clone(), self.data.clone(), self.services.config.files_dir().map(str::to_string))
    }

    /// The index brought up to date and everything due read, with Rave's own
    /// readers (no OCR, no Tika).
    async fn settle(&self) {
        self.settle_with(crate::search::extract::tests::builtin()).await;
    }

    /// As `settle`, PDFs read for sure: by the server binary as the worker,
    /// or the test fails saying why.
    async fn settle_reading_pdfs(&self) {
        self.settle_with(crate::search::extract::tests::builtin_reading_pdfs()).await;
    }

    async fn settle_with(&self, builtin: Arc<crate::search::builtin::Builtin>) {
        let x = crate::search::extract::Extractor::new(Some(builtin), None, None);
        self.indexer().settle(&self.hash, &x).await;
    }

    async fn search(&self, q: &str) -> serde_json::Value {
        let (status, body) = self.json("GET", &format!("/api/files/search?q={}", url::form_urlencoded::byte_serialize(q.as_bytes()).collect::<String>()), None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    fn files_index(&self) -> crate::search::files::FilesIndex {
        self.services.search_engine.open_files_index(&self.hash).unwrap()
    }
}

/// The snippet's highlighted parts.
fn highlighted(item: &serde_json::Value) -> Vec<String> {
    let snippet: Vec<u16> = item["snippet"].as_str().unwrap().encode_utf16().collect();
    item["snippet_highlights"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| String::from_utf16_lossy(&snippet[r[0].as_u64().unwrap() as usize..r[1].as_u64().unwrap() as usize]))
        .collect()
}

#[tokio::test]
async fn text_inside_files_is_found_in_pdfs_docx_and_text() {
    let e = env(|_| {});
    let (status, up) = e
        .upload(
            "",
            &[
                ("file", Some("scan.pdf"), &testdata("extract/standard-font.pdf")),
                ("file", Some("report.docx"), &testdata("extract/sample.docx")),
                ("file", Some("notes.txt"), b"Minutes of the board meeting: the garden budget was approved."),
                ("file", Some("archive.zip"), b"PK\x03\x04 not read"),
            ],
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{up}");
    // Before the text is read: names only.
    assert!(names(&e.search("4711").await).is_empty());
    e.settle_reading_pdfs().await;
    assert_eq!(e.files_index().progress().unwrap(), crate::search::files::Progress { files: 4, pending: 0, with_text: 3 }, "the zip has no text");

    assert_eq!(names(&e.search("4711").await), ["scan.pdf"], "a PDF's text layer");
    assert_eq!(names(&e.search("quarterly").await), ["report.docx"]);
    let mut both = names(&e.search("garden").await);
    both.sort();
    assert_eq!(both, ["notes.txt", "report.docx"]);
    // Words may be in the name or the text.
    assert_eq!(names(&e.search("notes approved").await), ["notes.txt"]);
    assert!(names(&e.search("garden nowhere").await).is_empty());
    // The match shown, highlighted.
    let hit = &e.search("Minutes").await["items"][0];
    assert!(hit["snippet"].as_str().unwrap().starts_with("Minutes of the board"), "{hit}");
    assert_eq!(highlighted(hit), ["Minutes"]);
    // `content:` is the text only; `name:` the name only.
    assert!(names(&e.search("content:notes").await).is_empty());
    assert_eq!(names(&e.search("content:minutes").await), ["notes.txt"]);
    assert!(names(&e.search("name:minutes").await).is_empty());
    assert_eq!(names(&e.search("notes content:board").await), ["notes.txt"]);
    // The operators narrow text matches too.
    assert_eq!(names(&e.search("garden name:report").await), ["report.docx"]);
    assert_eq!(names(&e.search("4711 type:pdf").await), ["scan.pdf"]);
    assert!(names(&e.search("4711 type:images").await).is_empty());
    assert!(names(&e.search("garden in:trash").await).is_empty());
    // And name matches still need no index.
    assert_eq!(names(&e.search("arch").await), ["archive.zip"]);

    // Through the global search's Files group.
    let (status, all) = e.json("GET", "/api/search/all?q=4711", None).await;
    assert_eq!(status, StatusCode::OK);
    let files = all["groups"].as_array().unwrap().iter().find(|g| g["kind"] == "files").unwrap();
    assert_eq!(files["items"][0]["name"], "scan.pdf");
    assert_eq!(highlighted(&files["items"][0]), ["4711"]);
}

#[tokio::test]
async fn name_matches_come_before_text_matches() {
    let e = env(|_| {});
    e.upload("", &[("file", Some("a.txt"), b"the budget for next year")]).await;
    e.upload("", &[("file", Some("b.txt"), b"budget budget budget budget")]).await;
    e.upload("", &[("file", Some("budget.txt"), b"nothing of note")]).await;
    e.settle().await;
    let found = e.search("budget").await;
    assert_eq!(names(&found)[0], "budget.txt");
    assert_eq!(found["total"], 3);
    assert!(found["items"][0].get("snippet").is_none(), "a name match has no snippet");
    // Text matches: the better one first.
    assert_eq!(names(&found)[1..], ["b.txt", "a.txt"]);
}

#[tokio::test]
async fn the_index_follows_versions_renames_moves_tags_trash_and_deletion() {
    let e = env(|_| {});
    crate::db::tags::create_tag(&e.db(), "t1", "Receipts", "#ff0000").unwrap();
    let (_, up) = e.upload("", &[("file", Some("draft.txt"), b"first agenda")]).await;
    let id = up["files"][0]["id"].as_i64().unwrap();
    let etag = up["files"][0]["etag"].as_str().unwrap().to_string();
    e.settle().await;
    assert_eq!(names(&e.search("agenda").await), ["draft.txt"]);

    // A new version: its text replaces the old one's.
    let (status, _, bytes) = e.raw("PUT", &format!("/api/files/{id}/content"), &[("if-match", &format!("\"{etag}\""))], Body::from("final minutes")).await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&bytes));
    e.settle().await;
    assert!(names(&e.search("agenda").await).is_empty());
    assert_eq!(names(&e.search("minutes").await), ["draft.txt"]);

    // Renamed and moved: the text stays, nothing is read again.
    let (_, folder) = e.json("POST", "/api/files/folders", Some(json!({ "name": "Board" }))).await;
    let (status, _) = e.json("PATCH", &format!("/api/files/{id}"), Some(json!({ "name": "final.txt", "parent_id": folder["id"] }))).await;
    assert_eq!(status, StatusCode::OK);
    let r = e.indexer().sync(&e.hash, crate::search::files::PRIO_CHANGE).await.unwrap();
    assert_eq!((r.renamed, r.queued), (1, 0));
    assert_eq!(e.files_index().get(id).unwrap().name, "final.txt");
    assert_eq!(names(&e.search("minutes in:board").await), ["final.txt"]);
    assert_eq!(names(&e.search("final").await), ["final.txt"]);
    // Tags narrow text matches.
    e.json("PUT", &format!("/api/files/{id}/tags/t1"), None).await;
    assert_eq!(names(&e.search("minutes tag:receipts").await), ["final.txt"]);
    assert!(names(&e.search("minutes -tag:receipts").await).is_empty());

    // The trash takes it out of search; restored, it is back unread.
    e.json("DELETE", &format!("/api/files/{id}"), None).await;
    e.settle().await;
    assert!(e.files_index().get(id).is_none());
    assert!(names(&e.search("minutes").await).is_empty());
    e.json("POST", &format!("/api/files/{id}/restore"), None).await;
    let r = e.indexer().sync(&e.hash, crate::search::files::PRIO_CHANGE).await.unwrap();
    assert_eq!((r.added, r.queued), (1, 0), "its text was kept");
    assert_eq!(names(&e.search("minutes").await), ["final.txt"]);

    // Deleted for good: gone, and so is its kept text.
    e.json("DELETE", &format!("/api/files/{id}"), None).await;
    e.json("POST", "/api/files/trash/empty", None).await;
    e.settle().await;
    assert_eq!(e.files_index().progress().unwrap().files, 0);
    let (_, up) = e.upload("", &[("file", Some("again.txt"), b"final minutes")]).await;
    assert!(up["files"][0]["id"].as_i64().is_some());
    assert_eq!(e.indexer().sync(&e.hash, crate::search::files::PRIO_CHANGE).await.unwrap().queued, 1, "read again");
}

#[tokio::test]
async fn the_backfill_resumes_and_reads_each_content_once() {
    let e = env(|_| {});
    for (name, text) in [("one.txt", "alpha words"), ("two.txt", "bravo words"), ("three.txt", "charlie words"), ("copy.txt", "alpha words")] {
        e.upload("", &[("file", Some(name), text.as_bytes())]).await;
    }
    // Files from before: queued, with the copy sharing its original's read.
    let r = e.indexer().sync(&e.hash, crate::search::files::PRIO_BACKFILL).await.unwrap();
    assert_eq!((r.added, r.queued), (4, 4));
    let x = crate::search::extract::Extractor::new(Some(crate::search::extract::tests::builtin()), None, None);
    assert_eq!(e.indexer().read_turn(&e.hash, &x, 1).await.unwrap(), crate::files::text::Turn::Read(1));
    let left = e.files_index().progress().unwrap().pending;
    assert!(left == 2 || left == 3, "{left}");

    // A restart: the index opened again and a new indexer find the queue
    // where it was.
    let engine = e.services.search_engine.clone();
    tokio::task::spawn_blocking({
        let (engine, hash) = (engine.clone(), e.hash.clone());
        move || engine.close_user(&hash)
    })
    .await
    .unwrap();
    let indexer = e.indexer();
    assert_eq!(indexer.sync(&e.hash, crate::search::files::PRIO_BACKFILL).await.unwrap(), crate::search::files::Reconciled::default());
    assert_eq!(engine.open_files_index(&e.hash).unwrap().progress().unwrap().pending, left);
    // Three contents, three reads (the copy's text comes with its original's).
    let mut reads = 1;
    while let crate::files::text::Turn::Read(n) = indexer.read_turn(&e.hash, &x, 1).await.unwrap() {
        reads += n;
    }
    assert_eq!(reads, 3);
    assert_eq!(engine.open_files_index(&e.hash).unwrap().progress().unwrap().pending, 0);
    let mut alpha = names(&e.search("alpha").await);
    alpha.sort();
    assert_eq!(alpha, ["copy.txt", "one.txt"]);
    // A new file with known content: nothing to read.
    e.upload("", &[("file", Some("bravo again.txt"), b"bravo words")]).await;
    assert_eq!(indexer.sync(&e.hash, crate::search::files::PRIO_CHANGE).await.unwrap().queued, 0);
}

#[tokio::test]
async fn another_users_files_are_never_found() {
    let e = env(|_| {});
    e.upload("", &[("file", Some("plan.txt"), b"the secret plan")]).await;
    e.settle().await;
    let bob = setup_test_account(&e.services.store, "bob@example.com");
    let bob_hash = crate::auth::user_data::hash_email("bob@example.com");
    provision_user_db(&e.data, &bob_hash);
    let bob_search = |q: &str| {
        let mut req = Request::builder().method("GET").uri(format!("/api/files/search?q={q}")).header("x-requested-with", "XMLHttpRequest");
        for (name, value) in auth_headers(&bob.0, &bob.1, &bob.2) {
            req = req.header(name, value);
        }
        e.app.clone().oneshot(req.body(Body::empty()).unwrap())
    };
    let res = bob_search("secret").await.unwrap();
    let body: serde_json::Value = serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(body["total"], 0, "{body}");
    // Bob's own index (once he has one) holds only his files.
    e.indexer().sync(&bob_hash, crate::search::files::PRIO_CHANGE).await.unwrap();
    let res = bob_search("content:secret").await.unwrap();
    let body: serde_json::Value = serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(body["total"], 0, "{body}");
    assert_eq!(names(&e.search("secret").await), ["plan.txt"]);
}

/// A picture read by the real OCR worker (the server binary, which `cargo
/// test` builds for the integration tests). Needs the `ocr` feature and
/// swe+eng language data, as `tests/ocr_worker.rs`; skipped without them.
#[cfg(feature = "ocr")]
#[tokio::test]
async fn text_in_a_picture_is_found_through_the_ocr() {
    let tessdata = std::env::var("OCR_TESSDATA").unwrap_or_else(|_| crate::ocr::IMAGE_TESSDATA.to_string());
    if !["swe", "eng"].iter().all(|l| std::path::Path::new(&tessdata).join(format!("{l}.traineddata")).is_file()) {
        assert!(std::env::var_os("OCR_TESSDATA").is_none(), "no language data in OCR_TESSDATA={tessdata}");
        eprintln!("skipped: no swe+eng language data in {tessdata} (set OCR_TESSDATA)");
        return;
    }
    // The server binary (see `search::builtin::tests::server_bin`).
    let bin = match crate::search::builtin::tests::server_bin() {
        Ok(bin) => bin,
        Err(why) => {
            eprintln!("skipped: {why}");
            return;
        }
    };
    let e = env(|_| {});
    e.upload("", &[("file", Some("IMG_0001.png"), &testdata("ocr/letter.png"))]).await;
    let config: AppConfig = figment::Figment::new().merge(("ocr_min_image_bytes", 1)).extract().unwrap();
    let ocr = Arc::new(crate::ocr::Ocr::new(bin, vec![], tessdata.into(), "swe+eng".into(), &config));
    let x = crate::search::extract::Extractor::new(Some(crate::search::extract::tests::builtin()), None, Some(ocr));
    e.indexer().settle(&e.hash, &x).await;
    let found = e.search("årsmöte").await;
    assert_eq!(names(&found), ["IMG_0001.png"], "{found}");
    assert!(highlighted(&found["items"][0]).iter().any(|h| h.to_lowercase() == "årsmöte"));
}
