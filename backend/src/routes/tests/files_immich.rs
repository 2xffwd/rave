//! Immich in Files (`routes::files_immich`, #99) through the router, against
//! the Immich stand-in of `crate::immich::tests`: connecting (the key's
//! permissions checked, the key never sent back), the timeline, albums,
//! thumbnails and originals through Rave, Save to Files (also edited), and
//! the Files switch.

use super::*;
use crate::immich::tests::{ALBUM, BEACH, KEY, MISSING, Mock, READ_KEY, VIEW_KEY, serve};
use serde_json::json;
use std::sync::atomic::Ordering;

const USER: &str = "alice@example.com";

struct Env {
    _data: TempDir,
    _static: TempDir,
    app: Router,
    auth: (String, String, String),
}

fn env(files: bool) -> Env {
    env_for(USER, |c| c.files_enabled = files)
}

/// Files on for `user`, with the config as `tweak` leaves it.
fn env_for(user: &str, tweak: impl FnOnce(&mut crate::config::AppConfig)) -> Env {
    crate::immich::install_for_tests();
    let data = TempDir::new().unwrap();
    let static_dir = setup_static_dir();
    let data_path = data.path().to_str().unwrap().to_string();
    let mut config = (*test_config_with_imap(static_dir.path().to_str().unwrap(), &data_path)).clone();
    config.files_enabled = true;
    tweak(&mut config);
    let store = test_store();
    let auth = setup_test_account(&store, user);
    let hash = crate::auth::user_data::hash_email(user);
    provision_user_db(&data_path, &hash);
    let services = AppServices {
        config: Arc::new(config),
        store,
        search_engine: test_search_engine(&data_path),
        db_pool_manager: test_db_pool_manager(&data_path),
        ..test_services("/tmp")
    };
    let app = create_router(services);
    Env { _data: data, _static: static_dir, app, auth }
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

    async fn connect(&self, url: &str, key: &str) -> (StatusCode, serde_json::Value) {
        self.json("PUT", "/api/files/sources/immich/account", Some(json!({ "url": url, "api_key": key }))).await
    }
}

fn code(v: &serde_json::Value) -> &str {
    v["error"]["code"].as_str().unwrap_or("")
}

fn picture() -> Vec<u8> {
    let img = image::RgbImage::from_pixel(40, 20, image::Rgb([200, 100, 50]));
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(img).write_to(&mut out, image::ImageFormat::Jpeg).unwrap();
    out.into_inner()
}

#[tokio::test]
async fn off_without_files() {
    let e = env(false);
    for uri in ["/api/files/sources/immich/account", "/api/files/sources/immich/assets", "/api/files/sources/immich/albums"] {
        let (status, body) = e.json("GET", uri, None).await;
        assert_eq!((status, code(&body)), (StatusCode::NOT_FOUND, "FILES_DISABLED"), "{uri}");
    }
}

#[tokio::test]
async fn connecting_checks_the_key_and_never_sends_it_back() {
    let base = serve(Mock::default()).await;
    let e = env(true);
    let (status, body) = e.json("GET", "/api/files/sources/immich/account", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!((body["available"].as_bool(), body["allows_private"].as_bool(), body["account"].is_null()), (Some(true), Some(true), true));
    let (status, body) = e.json("GET", "/api/files/sources/immich/assets", None).await;
    assert_eq!((status, code(&body)), (StatusCode::NOT_FOUND, "IMMICH_NOT_CONNECTED"));

    let (status, body) = e.connect(&base, "wrong").await;
    assert_eq!((status, code(&body)), (StatusCode::BAD_REQUEST, "IMMICH_BAD_KEY"));
    let (status, body) = e.connect(&base, READ_KEY).await;
    assert_eq!((status, code(&body), body["error"]["detail"].as_str()), (StatusCode::FORBIDDEN, "IMMICH_PERMISSION", Some("asset.view")));
    let (status, body) = e.connect("http://10.9.9.9:2283", KEY).await;
    assert_eq!((status, code(&body), body["error"]["detail"].as_str()), (StatusCode::BAD_REQUEST, "IMMICH_URL_REFUSED", Some("refused")));
    let (status, body) = e.connect(&format!("{base}/other"), KEY).await;
    assert_eq!((status, code(&body)), (StatusCode::BAD_GATEWAY, "IMMICH_NOT_IMMICH"));
    let (status, body) = e.connect(&base, "two words").await;
    assert_eq!((status, code(&body)), (StatusCode::BAD_REQUEST, "IMMICH_BAD_KEY"));

    let (status, body) = e.connect(&format!("{base}/api/"), KEY).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let a = &body["account"];
    assert_eq!((a["host"].as_str(), a["key_name"].as_str(), a["version"].as_str()), (Some(base.as_str()), Some("Rave"), Some("3.4.2")));
    assert_eq!((a["can_download"].as_bool(), a["can_albums"].as_bool(), a["broad"].as_bool(), a["smart_search"].as_bool()), (Some(true), Some(true), Some(false), Some(true)));
    let (_, text) = (0, body.to_string());
    assert!(!text.contains(KEY), "the key is never sent back");

    let (status, _) = e.json("DELETE", "/api/files/sources/immich/account", None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, body) = e.json("GET", "/api/files/sources/immich/account", None).await;
    assert!(body["account"].is_null());
}

#[tokio::test]
async fn photos_are_listed_shown_and_saved_through_rave() {
    let mock = Mock::default();
    *mock.original.lock().unwrap() = picture();
    let base = serve(mock.clone()).await;
    let e = env(true);
    assert_eq!(e.connect(&base, KEY).await.0, StatusCode::OK);

    let (status, body) = e.json("GET", "/api/files/sources/immich/assets?limit=10", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["items"].as_array().unwrap().len(), 2);
    assert_eq!((body["next"].as_str(), body["smart"].as_bool()), (Some("p:2"), Some(false)));
    assert!(!body.to_string().contains("/data/upload"), "Immich's paths stay there");
    let (_, body) = e.json("GET", "/api/files/sources/immich/assets?q=sunset", None).await;
    assert_eq!(body["smart"].as_bool(), Some(true));
    let (_, body) = e.json("GET", &format!("/api/files/sources/immich/assets?album={ALBUM}&type=image"), None).await;
    assert_eq!(body["items"].as_array().unwrap().len(), 1);
    let last = mock.bodies.lock().unwrap().last().unwrap().1.clone();
    assert_eq!((&last["albumIds"], &last["type"]), (&json!([ALBUM]), &json!("IMAGE")));
    let (_, body) = e.json("GET", "/api/files/sources/immich/albums", None).await;
    assert_eq!(body["items"][0]["name"], "Summer trip");

    let (status, h, bytes) = e.raw("GET", &format!("/api/files/sources/immich/assets/{BEACH}/thumb?v=x"), &[], Body::empty()).await;
    assert_eq!((status, bytes.as_slice()), (StatusCode::OK, b"RIFF-thumb-webp".as_slice()));
    assert_eq!((h["content-type"].to_str().unwrap(), h["cache-control"].to_str().unwrap()), ("image/webp", "private, max-age=86400"));
    assert_eq!(h["x-content-type-options"], "nosniff");
    let (status, _, _) = e.raw("GET", &format!("/api/files/sources/immich/assets/{BEACH}/thumb?size=original"), &[], Body::empty()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _, bytes) = e.raw("GET", &format!("/api/files/sources/immich/assets/{MISSING}/thumb"), &[], Body::empty()).await;
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!((status, code(&body)), (StatusCode::NOT_FOUND, "IMMICH_NOT_FOUND"));
    let (status, _, _) = e.raw("GET", "/api/files/sources/immich/assets/..%2F..%2Fserver/thumb", &[], Body::empty()).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let uri = format!("/api/files/sources/immich/assets/{BEACH}/original?download=1&name=beach.jpg");
    let (status, h, bytes) = e.raw("GET", &uri, &[], Body::empty()).await;
    assert_eq!((status, bytes.len()), (StatusCode::OK, picture().len()));
    assert!(h["content-disposition"].to_str().unwrap().starts_with("attachment;"));
    assert_eq!(h["content-security-policy"], crate::routes::untrusted::SANDBOX_CSP);
    let (status, h, bytes) = e.raw("GET", &format!("/api/files/sources/immich/assets/{BEACH}/original"), &[("range", "bytes=0-3")], Body::empty()).await;
    assert_eq!((status, bytes.len()), (StatusCode::PARTIAL_CONTENT, 4));
    assert!(h["content-range"].to_str().unwrap().starts_with("bytes 0-3/"));
    assert!(h["content-disposition"].to_str().unwrap().starts_with("inline;"));

    // Save to Files: the original, in *Saved from Immich*, linked to the asset.
    let (status, f) = e.json("POST", "/api/files/sources/immich/save", Some(json!({ "asset_id": BEACH }))).await;
    assert_eq!(status, StatusCode::CREATED, "{f}");
    assert_eq!((f["name"].as_str(), f["mime"].as_str()), (Some("beach.jpg"), Some("image/jpeg")));
    let (_, list) = e.json("GET", "/api/files", None).await;
    assert_eq!(list["items"][0]["name"], crate::routes::files::SAVED_FROM_IMMICH);
    // Quick edits: the edited picture is the copy saved.
    let (status, f) = e.json("POST", "/api/files/sources/immich/save", Some(json!({ "asset_id": BEACH, "name": "turned.jpg", "image_ops": [{ "op": "rotate_left" }] }))).await;
    assert_eq!(status, StatusCode::CREATED, "{f}");
    let (_, _, bytes) = e.raw("GET", &format!("/api/files/{}/content", f["id"]), &[], Body::empty()).await;
    let img = image::load_from_memory(&bytes).unwrap();
    assert_eq!((img.width(), img.height()), (20, 40));
    let (status, body) = e.json("POST", "/api/files/sources/immich/save", Some(json!({ "asset_id": BEACH, "image_ops": [{ "op": "crop", "x": 2, "y": 0, "width": 1, "height": 1 }] }))).await;
    assert_eq!((status, code(&body)), (StatusCode::BAD_REQUEST, "FILES_IMAGE_BAD_OPS"));
    let (status, body) = e.json("POST", "/api/files/sources/immich/save", Some(json!({ "asset_id": MISSING }))).await;
    assert_eq!((status, code(&body)), (StatusCode::NOT_FOUND, "IMMICH_NOT_FOUND"));
}

#[tokio::test]
async fn a_view_only_key_browses_but_does_not_download() {
    let base = serve(Mock::default()).await;
    let e = env(true);
    let (status, body) = e.connect(&base, VIEW_KEY).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!((body["account"]["can_download"].as_bool(), body["account"]["can_albums"].as_bool()), (Some(false), Some(false)));
    assert_eq!(e.json("GET", "/api/files/sources/immich/assets", None).await.0, StatusCode::OK);
    assert_eq!(e.raw("GET", &format!("/api/files/sources/immich/assets/{BEACH}/thumb"), &[], Body::empty()).await.0, StatusCode::OK);
    let (status, body) = e.json("GET", "/api/files/sources/immich/albums", None).await;
    assert_eq!((status, body["error"]["detail"].as_str()), (StatusCode::FORBIDDEN, Some("album.read")));
    let (status, body) = e.json("POST", "/api/files/sources/immich/save", Some(json!({ "asset_id": BEACH }))).await;
    assert_eq!((status, body["error"]["detail"].as_str()), (StatusCode::FORBIDDEN, Some("asset.download")));
}

const MB: u64 = 1024 * 1024;

#[tokio::test]
async fn a_save_that_cannot_fit_is_refused_before_it_is_fetched() {
    let mock = Mock::default();
    *mock.original.lock().unwrap() = picture();
    let base = serve(mock.clone()).await;
    // Over what the quota leaves (1 MB): 507, and Immich was never asked for the original.
    let e = env_for(USER, |c| c.files_quota_mb = 1);
    assert_eq!(e.connect(&base, KEY).await.0, StatusCode::OK);
    mock.size.store(2 * MB, Ordering::SeqCst);
    let (status, body) = e.json("POST", "/api/files/sources/immich/save", Some(json!({ "asset_id": BEACH }))).await;
    assert_eq!((status, code(&body)), (StatusCode::INSUFFICIENT_STORAGE, "FILES_QUOTA_EXCEEDED"));
    // Over the upload limit: 413, also before.
    let e = env_for(USER, |c| c.files_max_upload_mb = 1);
    assert_eq!(e.connect(&base, KEY).await.0, StatusCode::OK);
    let (status, body) = e.json("POST", "/api/files/sources/immich/save", Some(json!({ "asset_id": BEACH }))).await;
    assert_eq!((status, code(&body)), (StatusCode::PAYLOAD_TOO_LARGE, "FILES_TOO_LARGE"));
    // A folder that is not there: 404, also before.
    mock.size.store(0, Ordering::SeqCst);
    let (status, _) = e.json("POST", "/api/files/sources/immich/save", Some(json!({ "asset_id": BEACH, "parent_id": 999 }))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(mock.downloads.load(Ordering::SeqCst), 0, "no original was fetched");
}

#[tokio::test]
async fn an_original_streams_into_files_within_the_upload_limit() {
    let mock = Mock::default();
    mock.chunked.store(true, Ordering::SeqCst);
    let base = serve(mock.clone()).await;
    let e = env_for(USER, |c| c.files_max_upload_mb = 1);
    assert_eq!(e.connect(&base, KEY).await.0, StatusCode::OK);

    // Under the limit, in chunks without a length: saved whole.
    let data: Vec<u8> = (0..900 * 1024).map(|i| (i % 251) as u8).collect();
    *mock.original.lock().unwrap() = data.clone();
    let (status, f) = e.json("POST", "/api/files/sources/immich/save", Some(json!({ "asset_id": BEACH }))).await;
    assert_eq!(status, StatusCode::CREATED, "{f}");
    assert_eq!(f["size"].as_u64(), Some(data.len() as u64));
    let (_, _, bytes) = e.raw("GET", &format!("/api/files/{}/content", f["id"]), &[], Body::empty()).await;
    assert!(bytes == data, "the bytes saved are Immich's");

    // Immich says it is small, then sends more than the limit: stopped while
    // it streams, and nothing is kept.
    *mock.original.lock().unwrap() = vec![7u8; (MB + 300 * 1024) as usize];
    let (status, body) = e.json("POST", "/api/files/sources/immich/save", Some(json!({ "asset_id": BEACH, "name": "big.jpg" }))).await;
    assert_eq!((status, code(&body)), (StatusCode::PAYLOAD_TOO_LARGE, "FILES_TOO_LARGE"));
    let (_, list) = e.json("GET", &format!("/api/files?parent={}", f["parent_id"]), None).await;
    assert!(!list.to_string().contains("big.jpg"), "{list}");

    // An original that breaks off: Immich's failure, without its address.
    let (status, body) = e.json("POST", "/api/files/sources/immich/save", Some(json!({ "asset_id": crate::immich::tests::BROKEN }))).await;
    assert_eq!((status, code(&body)), (StatusCode::BAD_GATEWAY, "IMMICH_UNREACHABLE"), "{body}");
    assert!(!body.to_string().contains("127.0.0.1"), "{body}");
    let (_, list) = e.json("GET", &format!("/api/files?parent={}", f["parent_id"]), None).await;
    assert!(!list.to_string().contains("broken.jpg"), "{list}");
}

#[tokio::test]
async fn saves_from_immich_take_turns() {
    let mock = Mock::default();
    *mock.original.lock().unwrap() = picture();
    mock.delay_ms.store(300, Ordering::SeqCst);
    let base = serve(mock.clone()).await;
    let e = env_for("carol@example.com", |_| {});
    assert_eq!(e.connect(&base, KEY).await.0, StatusCode::OK);
    let saves = (0..5).map(|i| e.json("POST", "/api/files/sources/immich/save", Some(json!({ "asset_id": BEACH, "name": format!("p{i}.jpg") }))));
    let done = futures::future::join_all(saves).await;
    assert!(done.iter().all(|(s, _)| *s == StatusCode::CREATED), "{done:?}");
    assert_eq!(mock.downloads.load(Ordering::SeqCst), 5);
    assert_eq!(mock.most.load(Ordering::SeqCst), crate::routes::files_immich::SAVES_PER_USER, "at most two originals at once per user");
}

#[tokio::test]
async fn settings_learn_when_the_key_no_longer_works() {
    let mock = Mock::default();
    let base = serve(mock.clone()).await;
    let e = env(true);
    assert_eq!(e.connect(&base, KEY).await.0, StatusCode::OK);
    let (_, body) = e.json("GET", "/api/files/sources/immich/account?check=1", None).await;
    assert!(body["problem"].is_null() && body["account"].is_object(), "{body}");
    // The key deleted in Immich: Settings (which asks Immich) says so; the
    // plain answer (Files, without asking) does not wait for Immich.
    mock.revoked.store(true, Ordering::SeqCst);
    let (status, body) = e.json("GET", "/api/files/sources/immich/account?check=1", None).await;
    assert_eq!((status, body["problem"].as_str()), (StatusCode::OK, Some("key_rejected")), "{body}");
    assert!(body["account"].is_object(), "still shown, to change the key");
    let (_, body) = e.json("GET", "/api/files/sources/immich/account", None).await;
    assert!(body["problem"].is_null(), "{body}");
}

/// Notes: *Insert image → From Immich* has the server fetch the photo into
/// the note's attachments (the browser never sends it again).
#[tokio::test]
async fn a_photo_is_attached_to_a_note_by_the_server() {
    let mock = Mock::default();
    *mock.original.lock().unwrap() = picture();
    let base = serve(mock.clone()).await;
    let e = env(true);
    let (status, note) = e.json("POST", "/api/notebook/notes", Some(json!({ "title": "Trip", "body": "" }))).await;
    assert_eq!(status, StatusCode::CREATED, "{note}");
    let id = note["id"].as_str().unwrap().to_string();
    let uri = format!("/api/notebook/notes/{id}/attachments/from");
    let (status, body) = e.json("POST", &uri, Some(json!({ "immich_asset_id": BEACH }))).await;
    assert_eq!((status, code(&body)), (StatusCode::NOT_FOUND, "IMMICH_NOT_CONNECTED"));

    assert_eq!(e.connect(&base, KEY).await.0, StatusCode::OK);
    let (status, a) = e.json("POST", &uri, Some(json!({ "immich_asset_id": BEACH }))).await;
    assert_eq!(status, StatusCode::CREATED, "{a}");
    assert_eq!((a["name"].as_str(), a["mime"].as_str()), (Some("beach.jpg"), Some("image/jpeg")));
    let (status, _, bytes) = e.raw("GET", &format!("/api/notebook/attachments/{}", a["id"].as_str().unwrap()), &[], Body::empty()).await;
    assert_eq!((status, bytes), (StatusCode::OK, picture()));
    // Not a UUID, or not there.
    let (status, _) = e.json("POST", &uri, Some(json!({ "immich_asset_id": "../server" }))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = e.json("POST", &uri, Some(json!({ "immich_asset_id": MISSING }))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // A key that may not download: the original is refused.
    assert_eq!(e.connect(&base, VIEW_KEY).await.0, StatusCode::OK);
    let (status, body) = e.json("POST", &uri, Some(json!({ "immich_asset_id": BEACH }))).await;
    assert_eq!((status, code(&body)), (StatusCode::FORBIDDEN, "IMMICH_PERMISSION"), "{body}");
}
