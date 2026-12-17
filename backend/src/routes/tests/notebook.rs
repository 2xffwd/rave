//! Notes (`routes::notebook`) through the router: the switch and the demo,
//! notes with If-Match and conflicts, the tree with clones and cycles,
//! removing places and the trash, revisions, backlinks, tags and search,
//! day notes, attachments (quota, headers), export and a Trilium import.

use super::*;
use serde_json::{Value, json};
use std::io::Write;

const USER: &str = "alice@example.com";

struct Env {
    _data: TempDir,
    _static: TempDir,
    data: String,
    hash: String,
    app: Router,
    auth: (String, String, String),
}

fn env(change: impl FnOnce(&mut AppConfig)) -> Env {
    let data = TempDir::new().unwrap();
    let static_dir = setup_static_dir();
    let data_path = data.path().to_str().unwrap().to_string();
    let mut config = (*test_config_with_imap(static_dir.path().to_str().unwrap(), &data_path)).clone();
    change(&mut config);
    let store = test_store();
    let auth = setup_test_account(&store, USER);
    let hash = crate::auth::user_data::hash_email(USER);
    provision_user_db(&data_path, &hash);
    let services = AppServices {
        config: Arc::new(config),
        store,
        imap_client: Arc::new(MockImapClient::new()),
        search_engine: test_search_engine(&data_path),
        db_pool_manager: test_db_pool_manager(&data_path),
        ..test_services("/tmp")
    };
    let app = create_router(services);
    Env { _data: data, _static: static_dir, data: data_path, hash, app, auth }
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

    async fn call(&self, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        self.call_with(method, uri, &[], body).await
    }

    async fn call_with(&self, method: &str, uri: &str, headers: &[(&str, &str)], body: Option<Value>) -> (StatusCode, Value) {
        let mut h = vec![("content-type", "application/json")];
        h.extend_from_slice(headers);
        let body = body.map_or_else(Body::empty, |b| Body::from(b.to_string()));
        let (status, _, bytes) = self.raw(method, uri, &h, body).await;
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    /// A new note; its id.
    async fn note(&self, parent: Option<&str>, title: &str, body: &str) -> String {
        let (status, v) = self.call("POST", "/api/notebook/notes", Some(json!({ "parent_id": parent, "title": title, "body": body }))).await;
        assert_eq!(status, StatusCode::CREATED, "{v}");
        v["id"].as_str().unwrap().to_string()
    }

    async fn titles(&self, parent: &str) -> Vec<String> {
        let (status, v) = self.call("GET", &format!("/api/notebook/tree?parent={parent}"), None).await;
        assert_eq!(status, StatusCode::OK, "{v}");
        v["children"].as_array().unwrap().iter().map(|c| c["title"].as_str().unwrap().to_string()).collect()
    }

    async fn get(&self, id: &str) -> Value {
        let (status, v) = self.call("GET", &format!("/api/notebook/notes/{id}"), None).await;
        assert_eq!(status, StatusCode::OK, "{v}");
        v
    }

    async fn save(&self, id: &str, etag: &str, body: &str) -> (StatusCode, Value) {
        let quoted = format!("\"{etag}\"");
        self.call_with("PATCH", &format!("/api/notebook/notes/{id}"), &[("if-match", &quoted)], Some(json!({ "body": body }))).await
    }
}

fn code(v: &Value) -> &str {
    v["error"]["code"].as_str().unwrap_or("")
}

#[tokio::test]
async fn on_by_default_off_with_the_switch_and_in_the_demo() {
    let e = env(|_| {});
    let (status, v) = e.call("GET", "/api/notebook/tree", None).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    for off in [|c: &mut AppConfig| c.notes_enabled = false, |c: &mut AppConfig| c.demo.mode = true] {
        let e = env(off);
        let (status, v) = e.call("GET", "/api/notebook/tree", None).await;
        assert_eq!((status, code(&v)), (StatusCode::NOT_FOUND, "NOTEBOOK_DISABLED"), "{v}");
    }
    // A session is needed.
    let e = env(|_| {});
    let res = e.app.clone().oneshot(Request::builder().uri("/api/notebook/tree").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn notes_are_saved_with_if_match_and_a_stale_save_is_a_conflict() {
    let e = env(|_| {});
    let id = e.note(None, "Plan", "first").await;
    let n = e.get(&id).await;
    assert_eq!((n["title"].as_str(), n["body"].as_str(), n["kind"].as_str()), (Some("Plan"), Some("first"), Some("text")));
    assert_eq!(n["places"].as_array().unwrap().len(), 1);
    // Without If-Match: refused.
    let (status, v) = e.call("PATCH", &format!("/api/notebook/notes/{id}"), Some(json!({ "body": "x" }))).await;
    assert_eq!((status, code(&v)), (StatusCode::PRECONDITION_REQUIRED, "NOTEBOOK_IF_MATCH_REQUIRED"));
    // With the etag: saved, a new etag.
    let etag = n["etag"].as_str().unwrap();
    let (status, v) = e.save(&id, etag, "second <script>x</script>").await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["body"], "second &lt;script>x&lt;/script>");
    assert_eq!(v["sanitized"], true);
    assert_ne!(v["etag"], etag);
    // The old etag again: a conflict, what was sent kept as a revision.
    let (status, v) = e.save(&id, etag, "from another tab").await;
    assert_eq!((status, code(&v)), (StatusCode::CONFLICT, "NOTEBOOK_CONFLICT"), "{v}");
    let rev = v["error"]["detail"].as_str().unwrap();
    let (_, r) = e.call("GET", &format!("/api/notebook/notes/{id}/revisions/{rev}"), None).await;
    assert_eq!((r["body"].as_str(), r["reason"].as_str()), (Some("from another tab"), Some("conflict")));
    // Hidden from agents needs no etag.
    let (status, v) = e.call("PATCH", &format!("/api/notebook/notes/{id}"), Some(json!({ "hidden": true }))).await;
    assert_eq!((status, v["hidden"].as_bool()), (StatusCode::OK, Some(true)));
    // Unknown ids.
    let (status, v) = e.call("GET", "/api/notebook/notes/nope..", None).await;
    assert_eq!((status, code(&v)), (StatusCode::NOT_FOUND, "NOTEBOOK_NOT_FOUND"));
}

#[tokio::test]
async fn the_tree_with_clones_moves_and_cycles() {
    let e = env(|_| {});
    let p = e.note(None, "Projects", "").await;
    let g = e.note(Some(&p), "Garden", "").await;
    let s = e.note(Some(&g), "Seeds", "").await;
    let w = e.note(None, "Week", "").await;
    assert_eq!(e.titles("root").await, ["Projects", "Week"]);
    // Clone Seeds into Week, first, with a prefix.
    let (status, v) = e.call("POST", &format!("/api/notebook/notes/{s}/clone"), Some(json!({ "parent_id": w, "prefix": "Now" }))).await;
    assert_eq!(status, StatusCode::CREATED, "{v}");
    let clone_entry = v["entry_id"].as_i64().unwrap();
    let (_, tree) = e.call("GET", &format!("/api/notebook/tree?parent={w}"), None).await;
    assert_eq!((tree["children"][0]["places"].as_i64(), tree["children"][0]["prefix"].as_str()), (Some(2), Some("Now")));
    let n = e.get(&s).await;
    let paths: Vec<Vec<&str>> = n["places"].as_array().unwrap().iter().map(|p| p["path"].as_array().unwrap().iter().map(|c| c["title"].as_str().unwrap()).collect()).collect();
    assert_eq!(paths, vec![vec!["Projects", "Garden"], vec!["Week"]]);
    // Again in the same place: refused. Below itself: refused.
    let (status, v) = e.call("POST", &format!("/api/notebook/notes/{s}/clone"), Some(json!({ "parent_id": w }))).await;
    assert_eq!((status, code(&v)), (StatusCode::CONFLICT, "NOTEBOOK_ALREADY_THERE"));
    let (status, v) = e.call("POST", &format!("/api/notebook/notes/{p}/clone"), Some(json!({ "parent_id": s }))).await;
    assert_eq!((status, code(&v)), (StatusCode::BAD_REQUEST, "NOTEBOOK_CYCLE"));
    let p_entry = e.get(&p).await["places"][0]["entry_id"].as_i64().unwrap();
    let (status, v) = e.call("POST", &format!("/api/notebook/entries/{p_entry}/move"), Some(json!({ "parent_id": g }))).await;
    assert_eq!((status, code(&v)), (StatusCode::BAD_REQUEST, "NOTEBOOK_CYCLE"));
    // Move Week below Projects, first.
    let w_entry = e.get(&w).await["places"][0]["entry_id"].as_i64().unwrap();
    let (status, v) = e.call("POST", &format!("/api/notebook/entries/{w_entry}/move"), Some(json!({ "parent_id": p, "position": 0 }))).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(e.titles(&p).await, ["Week", "Garden"]);
    // Prefix and expanded state of a place.
    let (status, v) = e.call("PATCH", &format!("/api/notebook/entries/{clone_entry}"), Some(json!({ "prefix": null, "expanded": true }))).await;
    assert_eq!((status, v["prefix"].is_null(), v["expanded"].as_bool()), (StatusCode::OK, true, Some(true)));
    // Remove the clone: only that place goes.
    let (status, v) = e.call("DELETE", &format!("/api/notebook/entries/{clone_entry}"), None).await;
    assert_eq!((status, v["trashed"].as_array().unwrap().len()), (StatusCode::OK, 0));
    // Its last place: to the trash.
    let s_entry = e.get(&s).await["places"][0]["entry_id"].as_i64().unwrap();
    let (_, v) = e.call("DELETE", &format!("/api/notebook/entries/{s_entry}"), None).await;
    assert_eq!(v["trashed"], json!([s]));
    assert!(e.titles(&g).await.is_empty());
}

#[tokio::test]
async fn the_trash_restores_and_empties() {
    let e = env(|_| {});
    let p = e.note(None, "Projects", "").await;
    let a = e.note(Some(&p), "A", "").await;
    let (status, v) = e.call("DELETE", &format!("/api/notebook/notes/{p}"), None).await;
    assert_eq!((status, v["trashed"].as_array().unwrap().len()), (StatusCode::OK, 2));
    assert!(e.titles("root").await.is_empty());
    let (_, t) = e.call("GET", "/api/notebook/trash", None).await;
    assert_eq!((t[0]["title"].as_str(), t[0]["notes"].as_i64()), (Some("Projects"), Some(2)));
    // A note taken along cannot be restored on its own; changing a trashed one is refused.
    let (status, v) = e.call("POST", &format!("/api/notebook/notes/{a}/restore"), None).await;
    assert_eq!((status, code(&v)), (StatusCode::BAD_REQUEST, "NOTEBOOK_NOT_IN_TRASH"));
    let (status, v) = e.call("PATCH", &format!("/api/notebook/notes/{a}"), Some(json!({ "hidden": true }))).await;
    assert_eq!((status, code(&v)), (StatusCode::CONFLICT, "NOTEBOOK_IN_TRASH"));
    let (status, _) = e.call("POST", &format!("/api/notebook/notes/{p}/restore"), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(e.titles(&p).await, ["A"]);
    e.call("DELETE", &format!("/api/notebook/notes/{p}"), None).await;
    let (status, _) = e.call("POST", "/api/notebook/trash/empty", None).await;
    assert_eq!(status, StatusCode::OK);
    let (_, t) = e.call("GET", "/api/notebook/trash", None).await;
    assert_eq!(t, json!([]));
    let (status, _) = e.call("GET", &format!("/api/notebook/notes/{p}"), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn revisions_backlinks_tags_and_search() {
    let e = env(|_| {});
    {
        let conn = test_open_db(&e.data, &e.hash);
        crate::db::tags::create_tag(&conn, "t1", "Garden", "#00aa00").unwrap();
    }
    let list = e.note(None, "Shopping list", "Leeks and seed potatoes").await;
    let plan = e.note(None, "Spring plan", &format!("Use the [list](note:{list}).")).await;
    let other = e.note(None, "Recipes", "Leek soup with potatoes").await;
    let (_, v) = e.call("GET", &format!("/api/notebook/notes/{list}/backlinks"), None).await;
    assert_eq!(v["items"][0]["id"], plan);
    assert_eq!(e.get(&list).await["backlinks"], 1);
    // Tags.
    let (status, v) = e.call("PUT", &format!("/api/notebook/notes/{other}/tags/t1"), None).await;
    assert_eq!((status, v["tags"][0]["name"].as_str()), (StatusCode::OK, Some("Garden")));
    // Search: words in title or text, a title match first; tag: and title:.
    let (_, v) = e.call("GET", "/api/notebook/search?q=potatoes", None).await;
    assert_eq!(v["total"], 2);
    let (_, v) = e.call("GET", "/api/notebook/search?q=leek", None).await;
    assert_eq!(v["items"][0]["title"], "Recipes", "{v}");
    assert!(v["items"][0]["snippet"].as_str().unwrap().contains("Leek"));
    let (_, v) = e.call("GET", "/api/notebook/search?q=potatoes%20tag%3Agarden", None).await;
    assert_eq!((v["total"].as_i64(), v["items"][0]["title"].as_str()), (Some(1), Some("Recipes")));
    let (_, v) = e.call("GET", "/api/notebook/search?q=title%3Aspring", None).await;
    assert_eq!(v["items"][0]["title"], "Spring plan");
    // An edit is found at once (the index follows before searching).
    let n = e.get(&list).await;
    e.save(&list, n["etag"].as_str().unwrap(), "Only carrots now").await;
    let (_, v) = e.call("GET", "/api/notebook/search?q=carrots", None).await;
    assert_eq!(v["total"], 1);
    // Revisions: the first text was kept; restore it.
    let (_, revs) = e.call("GET", &format!("/api/notebook/notes/{list}/revisions"), None).await;
    let first = revs.as_array().unwrap().iter().find(|r| r["size"].as_i64() == Some("Leeks and seed potatoes".len() as i64)).expect("kept");
    let rid = first["id"].as_i64().unwrap();
    let (status, v) = e.call("POST", &format!("/api/notebook/notes/{list}/revisions/{rid}/restore"), None).await;
    assert_eq!((status, v["body"].as_str()), (StatusCode::OK, Some("Leeks and seed potatoes")));
    let (status, v) = e.call("PUT", &format!("/api/notebook/notes/{list}/revisions/{rid}/pin"), Some(json!({ "pinned": true }))).await;
    assert_eq!((status, v["pinned"].as_bool()), (StatusCode::OK, Some(true)));
    // Titles for the jump box.
    let (_, v) = e.call("GET", "/api/notebook/titles", None).await;
    assert_eq!(v.as_array().unwrap().len(), 3);
}

#[tokio::test]
async fn day_notes() {
    let e = env(|_| {});
    let (status, v) = e.call("GET", "/api/notebook/day/2026-12-16", None).await;
    assert_eq!((status, code(&v)), (StatusCode::NOT_FOUND, "NOTEBOOK_NOT_FOUND"));
    let (status, v) = e.call("POST", "/api/notebook/day/2026-12-16?journal=Dagbok", None).await;
    assert_eq!(status, StatusCode::CREATED, "{v}");
    assert_eq!(v["day"], "2026-12-16");
    let path: Vec<&str> = v["places"][0]["path"].as_array().unwrap().iter().map(|c| c["title"].as_str().unwrap()).collect();
    assert_eq!(path, ["Dagbok", "2026", "12 - December"]);
    let (status, again) = e.call("POST", "/api/notebook/day/2026-12-16", None).await;
    assert_eq!((status, &again["id"]), (StatusCode::OK, &v["id"]));
    let (_, days) = e.call("GET", "/api/notebook/days?from=2026-12-01&to=2026-12-31", None).await;
    assert_eq!(days, json!([{ "date": "2026-12-16", "note_id": v["id"] }]));
    let (status, v) = e.call("POST", "/api/notebook/day/16-12-2026", None).await;
    assert_eq!((status, code(&v)), (StatusCode::BAD_REQUEST, "NOTEBOOK_INVALID"));
}

#[tokio::test]
async fn attachments_are_stored_counted_and_served_safely() {
    let e = env(|c| c.files_quota_mb = 1);
    let id = e.note(None, "Pics", "").await;
    let png = b"\x89PNG\r\n\x1a\nnot-really-a-png";
    let (status, _, bytes) = e.raw("POST", &format!("/api/notebook/notes/{id}/attachments?name=a%2Fb.png"), &[("content-type", "image/png")], Body::from(png.to_vec())).await;
    let a: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(status, StatusCode::CREATED, "{a}");
    assert_eq!(a["name"], "a_b.png", "sanitised");
    let aid = a["id"].as_str().unwrap();
    let (status, h, body) = e.raw("GET", &format!("/api/notebook/attachments/{aid}"), &[], Body::empty()).await;
    assert_eq!((status, body.as_slice()), (StatusCode::OK, png.as_slice()));
    assert_eq!(h["content-type"], "image/png");
    assert!(h["content-disposition"].to_str().unwrap().starts_with("inline"));
    assert_eq!(h["x-content-type-options"], "nosniff");
    // HTML as a picture: a download, never shown.
    let (_, _, bytes) = e.raw("POST", &format!("/api/notebook/notes/{id}/attachments?name=x.png"), &[("content-type", "image/png")], Body::from("<html><script>x</script>")).await;
    let html: Value = serde_json::from_slice(&bytes).unwrap();
    let (_, h, _) = e.raw("GET", &format!("/api/notebook/attachments/{}", html["id"].as_str().unwrap()), &[], Body::empty()).await;
    assert_eq!(h["content-type"], "application/octet-stream");
    assert!(h["content-disposition"].to_str().unwrap().starts_with("attachment"));
    assert_eq!(e.get(&id).await["attachments"].as_array().unwrap().len(), 2);
    // Over the quota (1 MB): refused.
    let (status, _, bytes) = e.raw("POST", &format!("/api/notebook/notes/{id}/attachments?name=big.bin"), &[], Body::from(vec![0u8; 1_100_000])).await;
    let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    assert_eq!((status, code(&v)), (StatusCode::INSUFFICIENT_STORAGE, "FILES_QUOTA_EXCEEDED"), "{v}");
    let (status, _) = e.call("DELETE", &format!("/api/notebook/attachments/{aid}"), None).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = e.call("GET", &format!("/api/notebook/attachments/{aid}"), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_file_of_my_files_is_attached_without_copying_and_outlives_the_file() {
    let off = env(|_| {});
    let id = off.note(None, "Docs", "").await;
    let (status, v) = off.call("POST", &format!("/api/notebook/notes/{id}/attachments/from"), Some(json!({ "file_id": 1 }))).await;
    assert_eq!((status, code(&v)), (StatusCode::NOT_FOUND, "FILES_DISABLED"), "Files off: nothing to take");

    let e = env(|c| {
        c.files_enabled = true;
        c.files_quota_mb = 1;
    });
    let id = e.note(None, "Docs", "").await;
    // A file of My files (multipart upload).
    let data = vec![7u8; 600_000];
    let mut form = b"--XboundaryX\r\nContent-Disposition: form-data; name=\"file\"; filename=\"report.pdf\"\r\nContent-Type: application/pdf\r\n\r\n".to_vec();
    form.extend_from_slice(&data);
    form.extend_from_slice(b"\r\n--XboundaryX--\r\n");
    let (status, _, bytes) = e.raw("POST", "/api/files", &[("content-type", "multipart/form-data; boundary=XboundaryX")], Body::from(form)).await;
    let up: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(status, StatusCode::CREATED, "{up}");
    let file = up["files"][0]["id"].as_i64().unwrap();

    // Attached: the same blob, so the 600 kB counts once (a copy would be over the 1 MB quota).
    let (status, a) = e.call("POST", &format!("/api/notebook/notes/{id}/attachments/from"), Some(json!({ "file_id": file }))).await;
    assert_eq!(status, StatusCode::CREATED, "{a}");
    assert_eq!((a["name"].as_str(), a["size"].as_i64()), (Some("report.pdf"), Some(600_000)));
    let aid = a["id"].as_str().unwrap().to_string();
    let (_, usage) = e.call("GET", "/api/files/usage", None).await;
    assert_eq!(usage["used_bytes"].as_i64(), Some(600_000), "{usage}");

    // The file deleted for good: the note keeps its attachment.
    assert_eq!(e.call("DELETE", &format!("/api/files/{file}"), None).await.0, StatusCode::OK);
    assert_eq!(e.call("POST", "/api/files/trash/empty", None).await.0, StatusCode::OK);
    let (status, _, body) = e.raw("GET", &format!("/api/notebook/attachments/{aid}"), &[], Body::empty()).await;
    assert_eq!((status, body.len()), (StatusCode::OK, data.len()));

    // Gone, a folder, neither or both: refused.
    let (status, v) = e.call("POST", &format!("/api/notebook/notes/{id}/attachments/from"), Some(json!({ "file_id": file }))).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{v}");
    let (status, _) = e.call("POST", &format!("/api/notebook/notes/{id}/attachments/from"), Some(json!({}))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = e.call("POST", &format!("/api/notebook/notes/{id}/attachments/from"), Some(json!({ "file_id": 1, "immich_asset_id": "x" }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    // A note that is not there.
    let (status, _) = e.call("POST", "/api/notebook/notes/nope00000000/attachments/from", Some(json!({ "file_id": 1 }))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // Deleting the attachment frees the blob at last.
    assert_eq!(e.call("DELETE", &format!("/api/notebook/attachments/{aid}"), None).await.0, StatusCode::OK);
    let (_, usage) = e.call("GET", "/api/files/usage", None).await;
    assert_eq!(usage["used_bytes"].as_i64(), Some(0), "{usage}");
}

#[tokio::test]
async fn an_attachment_preview_needs_an_office_converter() {
    let e = env(|_| {});
    let id = e.note(None, "Doc", "").await;
    let (_, _, bytes) = e.raw("POST", &format!("/api/notebook/notes/{id}/attachments?name=a.docx"), &[], Body::from("PK")).await;
    let a: Value = serde_json::from_slice(&bytes).unwrap();
    let (status, _) = e.call("GET", &format!("/api/notebook/attachments/{}/preview.pdf", a["id"].as_str().unwrap()), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn export_gives_a_zip_of_markdown() {
    let e = env(|_| {});
    let p = e.note(None, "Projects", "Top").await;
    e.note(Some(&p), "Garden", "Plant *beans*").await;
    let (status, h, bytes) = e.raw("GET", &format!("/api/notebook/export?parent={p}"), &[], Body::empty()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(h["content-type"], "application/zip");
    assert!(h["content-disposition"].to_str().unwrap().contains("Projects.zip"));
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut text = String::new();
    std::io::Read::read_to_string(&mut zip.by_name("Projects/Garden.md").unwrap(), &mut text).unwrap();
    assert!(text.ends_with("Plant *beans*"), "{text}");
    // No temporary file is left behind.
    let left: Vec<_> = std::fs::read_dir(std::path::Path::new(&e.data).join(&e.hash)).unwrap().flatten().filter(|f| f.file_name().to_string_lossy().starts_with("notebook-export")).collect();
    assert!(left.is_empty());
}

fn small_trilium_zip() -> Vec<u8> {
    let meta = r##"{"formatVersion":2,"appVersion":"0.108.1","files":[{"isClone":false,"noteId":"aaaa1111","title":"Trip","notePosition":10,
        "type":"text","mime":"text/html","format":"html","dataFileName":"Trip.html","dirFileName":"Trip","attributes":[],"attachments":[],
        "children":[{"isClone":false,"noteId":"bbbb2222","title":"Packing","notePosition":10,"type":"text","mime":"text/html","format":"html",
        "dataFileName":"Packing.html","attributes":[{"type":"label","name":"travel","value":""}],"attachments":[]}]}]}"##;
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut buf);
        let o = zip::write::SimpleFileOptions::default();
        for (name, data) in [("!!!meta.json", meta.as_bytes()), ("Trip.html", b"<p>See <a href=\"Trip/Packing.html\">packing</a>.</p>".as_slice()), ("Trip/Packing.html", b"<ul><li>Boots</li></ul>".as_slice())] {
            z.start_file(name, o).unwrap();
            z.write_all(data).unwrap();
        }
        z.finish().unwrap();
    }
    buf.into_inner()
}

#[tokio::test]
async fn a_trilium_import_runs_in_the_background() {
    let e = env(|_| {});
    let target = e.note(None, "Imports", "").await;
    let (status, _, bytes) = e.raw("POST", &format!("/api/notebook/import/trilium?name=trip.zip&parent={target}"), &[("content-type", "application/zip")], Body::from(small_trilium_zip())).await;
    let job: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(status, StatusCode::ACCEPTED, "{job}");
    let id = job["id"].as_i64().unwrap();
    let mut v = Value::Null;
    for _ in 0..100 {
        (_, v) = e.call("GET", &format!("/api/notebook/import/{id}"), None).await;
        if v["state"] != "running" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(v["state"], "done", "{v}");
    assert_eq!((v["summary"]["notes"].as_i64(), v["summary"]["tags"].as_i64(), v["done"].as_i64()), (Some(2), Some(1), Some(2)));
    let root = v["root_id"].as_str().unwrap().to_string();
    assert_eq!(e.titles(&target).await, ["Trip"]);
    let trip = e.get(&root).await;
    let packing = e.titles(&root).await;
    assert_eq!(packing, ["Packing"]);
    assert!(trip["body"].as_str().unwrap().starts_with("See [packing](note:"), "{trip}");
    // The archive is gone; the list has the job; forgetting it keeps the notes.
    assert!(!std::path::Path::new(&e.data).join(&e.hash).join("notebook-import").join(format!("{id}.zip")).exists());
    let (_, list) = e.call("GET", "/api/notebook/import", None).await;
    assert_eq!(list["jobs"][0]["id"], id);
    let (status, _) = e.call("DELETE", &format!("/api/notebook/import/{id}"), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(e.titles(&target).await, ["Trip"]);
    // Not a Trilium export: the job ends in an error.
    let (_, _, bytes) = e.raw("POST", "/api/notebook/import/trilium?name=x.zip", &[], Body::from("not a zip")).await;
    let job: Value = serde_json::from_slice(&bytes).unwrap();
    let id = job["id"].as_i64().unwrap();
    for _ in 0..100 {
        (_, v) = e.call("GET", &format!("/api/notebook/import/{id}"), None).await;
        if v["state"] != "running" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(v["state"], "error", "{v}");
}

#[tokio::test]
async fn icons_and_templates() {
    let e = env(|_| {});
    let p = e.note(None, "Projects", "").await;
    let tpl = e.note(Some(&p), "Meeting", "## Agenda").await;
    e.note(Some(&tpl), "Actions", "- [ ] ").await;
    // An icon and the template mark need no etag; they show in the note, the tree, the path and search.
    let (status, v) = e.call("PATCH", &format!("/api/notebook/notes/{p}"), Some(json!({ "icon": "📁" }))).await;
    assert_eq!((status, v["icon"].as_str()), (StatusCode::OK, Some("📁")), "{v}");
    let (status, v) = e.call("PATCH", &format!("/api/notebook/notes/{tpl}"), Some(json!({ "icon": "📋", "template": true }))).await;
    assert_eq!((status, v["icon"].as_str(), v["template"].as_bool(), v["day_template"].as_bool()), (StatusCode::OK, Some("📋"), Some(true), Some(false)), "{v}");
    assert_eq!(v["places"][0]["path"][0]["icon"], "📁");
    assert!(v["attributes"].as_array().unwrap().iter().any(|a| a["name"] == "iconEmoji" && a["value"] == "📋"));
    let (_, tree) = e.call("GET", &format!("/api/notebook/tree?parent={p}"), None).await;
    assert_eq!((tree["children"][0]["icon"].as_str(), tree["children"][0]["template"].as_bool()), (Some("📋"), Some(true)));
    let (_, found) = e.call("GET", "/api/notebook/search?q=agenda", None).await;
    assert_eq!(found["items"][0]["icon"], "📋");
    // And in the jump box's titles (a note without one has none).
    let (_, titles) = e.call("GET", "/api/notebook/titles", None).await;
    let icon = |title: &str| titles.as_array().unwrap().iter().find(|n| n["title"] == title).map(|n| n["icon"].clone());
    assert_eq!((icon("Projects"), icon("Meeting"), icon("Actions")), (Some(json!("📁")), Some(json!("📋")), Some(json!(null))));
    let (status, v) = e.call("PATCH", &format!("/api/notebook/notes/{p}"), Some(json!({ "icon": "folder" }))).await;
    assert_eq!((status, code(&v)), (StatusCode::BAD_REQUEST, "NOTEBOOK_INVALID"));
    // The templates.
    let (status, list) = e.call("GET", "/api/notebook/templates", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list, json!([{ "id": tpl, "title": "Meeting", "icon": "📋", "day": false, "children": 1 }]));
    // A new note from it: its text, icon and the note below it, titled after it.
    let (status, n) = e.call("POST", "/api/notebook/notes", Some(json!({ "template_id": tpl }))).await;
    assert_eq!(status, StatusCode::CREATED, "{n}");
    assert_eq!((n["title"].as_str(), n["body"].as_str(), n["icon"].as_str(), n["template"].as_bool()), (Some("Meeting"), Some("## Agenda"), Some("📋"), Some(false)));
    assert_eq!(e.titles(n["id"].as_str().unwrap()).await, ["Actions"]);
    let (status, v) = e.call("POST", "/api/notebook/notes", Some(json!({ "template_id": "nope" }))).await;
    assert_eq!((status, code(&v)), (StatusCode::NOT_FOUND, "NOTEBOOK_NOT_FOUND"));
    // The day template: Today's new note is made from it.
    let (_, v) = e.call("PATCH", &format!("/api/notebook/notes/{tpl}"), Some(json!({ "day_template": true }))).await;
    assert_eq!(v["day_template"], true);
    let (_, day) = e.call("POST", "/api/notebook/day/2026-12-16", None).await;
    assert_eq!((day["title"].as_str(), day["body"].as_str(), day["icon"].as_str()), (Some("16 - Wednesday"), Some("## Agenda"), Some("📋")));
    // Removed: the icon goes, the export keeps what is set.
    let (_, v) = e.call("PATCH", &format!("/api/notebook/notes/{p}"), Some(json!({ "icon": null }))).await;
    assert_eq!(v["icon"], Value::Null);
    let (_, _, bytes) = e.raw("GET", &format!("/api/notebook/export?parent={p}"), &[], Body::empty()).await;
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut text = String::new();
    std::io::Read::read_to_string(&mut zip.by_name("Projects/Meeting.md").unwrap(), &mut text).unwrap();
    assert!(text.contains("icon: \"📋\"\n") && text.contains("template: true\n"), "{text}");
    let mut manifest = String::new();
    std::io::Read::read_to_string(&mut zip.by_name("rave-notebook.json").unwrap(), &mut manifest).unwrap();
    assert!(manifest.contains("\"iconEmoji\""), "{manifest}");
}

/// Notes of 1–2 MB (within the body limit) can be saved: the request may
/// be larger than axum's default 2 MiB once the body is escaped in JSON.
#[tokio::test]
async fn large_notes_can_be_saved() {
    let e = env(|_| {});
    let id = e.note(None, "Big", "").await;
    let etag = e.get(&id).await["etag"].as_str().unwrap().to_string();
    // Line breaks take two bytes in JSON: 1.5 MB of them is a 3 MB request.
    let body = "a\n".repeat(750 * 1024);
    let (status, v) = e.save(&id, &etag, &body).await;
    assert_eq!(status, StatusCode::OK, "{}", code(&v));
    assert_eq!(v["body"].as_str().map(str::len), Some(body.len()));
    let (status, _) = e.call("POST", "/api/notebook/notes", Some(json!({ "title": "Big too", "body": body }))).await;
    assert_eq!(status, StatusCode::CREATED);
}

/// A stale save changes nothing, its icon and template mark included.
#[tokio::test]
async fn a_stale_save_does_not_change_the_icon() {
    let e = env(|_| {});
    let id = e.note(None, "Plan", "first").await;
    let old = e.get(&id).await["etag"].as_str().unwrap().to_string();
    let (status, _) = e.save(&id, &old, "second").await;
    assert_eq!(status, StatusCode::OK);
    let quoted = format!("\"{old}\"");
    let (status, v) = e.call_with("PATCH", &format!("/api/notebook/notes/{id}"), &[("if-match", &quoted)], Some(json!({ "body": "stale", "icon": "📁", "template": true }))).await;
    assert_eq!((status, code(&v)), (StatusCode::CONFLICT, "NOTEBOOK_CONFLICT"));
    let n = e.get(&id).await;
    assert_eq!((n["body"].as_str(), n["icon"].clone(), n["template"].as_bool()), (Some("second"), Value::Null, Some(false)));
}

/// While an import's upload comes in, the job is running (not taken for one
/// a restart cut off) and a second is refused; an upload cut off leaves no
/// job and no archive behind.
#[tokio::test]
async fn an_import_upload_in_progress_is_a_running_job_and_a_cut_one_leaves_nothing() {
    let e = env(|_| {});
    let (tx, rx) = futures::channel::mpsc::unbounded::<Result<axum::body::Bytes, std::io::Error>>();
    tx.unbounded_send(Ok(vec![b'P'; 1024].into())).unwrap();
    let upload = {
        let (app, auth) = (e.app.clone(), e.auth.clone());
        tokio::spawn(async move {
            let mut req = Request::builder().method("POST").uri("/api/notebook/import/trilium?name=slow.zip").header("x-requested-with", "XMLHttpRequest");
            for (name, value) in auth_headers(&auth.0, &auth.1, &auth.2) {
                req = req.header(name, value);
            }
            app.oneshot(req.body(Body::from_stream(rx)).unwrap()).await.unwrap().status()
        })
    };
    let dir = std::path::Path::new(&e.data).join(&e.hash).join("notebook-import");
    let mut list = Value::Null;
    for _ in 0..500 {
        (_, list) = e.call("GET", "/api/notebook/import", None).await;
        if list["jobs"].as_array().is_some_and(|j| !j.is_empty()) && std::fs::read_dir(&dir).is_ok_and(|d| d.count() > 0) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(list["jobs"][0]["state"], "running", "{list}");
    let (status, _, _) = e.raw("POST", "/api/notebook/import/trilium?name=x.zip", &[], Body::from(small_trilium_zip())).await;
    assert_eq!(status, StatusCode::CONFLICT);
    // The upload breaks off.
    tx.unbounded_send(Err(std::io::Error::other("gone"))).unwrap();
    drop(tx);
    assert_eq!(upload.await.unwrap(), StatusCode::BAD_REQUEST);
    let (_, list) = e.call("GET", "/api/notebook/import", None).await;
    assert_eq!(list["jobs"], json!([]), "{list}");
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    let (status, _, _) = e.raw("POST", "/api/notebook/import/trilium?name=x.zip", &[], Body::from(small_trilium_zip())).await;
    assert_eq!(status, StatusCode::ACCEPTED);
}

/// What a crash leaves (an export's zip, the archive of an import that is
/// not running) is swept; a running import's archive stays.
#[tokio::test]
async fn leftover_import_and_export_files_are_swept() {
    let e = env(|_| {});
    let home = std::path::Path::new(&e.data).join(&e.hash);
    std::fs::create_dir_all(home.join("notebook-import")).unwrap();
    std::fs::write(home.join("notebook-export-1234.zip"), b"x").unwrap();
    std::fs::write(home.join("notebook-import").join("77.zip"), b"x").unwrap();
    std::fs::write(home.join("keep.txt"), b"x").unwrap();
    assert_eq!(crate::notebook::trilium::sweep_leftovers(&e.data, &e.hash, std::time::Duration::from_secs(3600)), 0, "young ones stay");
    assert_eq!(crate::notebook::trilium::sweep_leftovers(&e.data, &e.hash, std::time::Duration::ZERO), 2);
    assert!(home.join("keep.txt").exists());
}
