//! The Immich client against a small Immich stand-in (the endpoints Rave
//! uses, answering as Immich 3.4 does), and the pure parts: addresses,
//! search bodies, pages, assets, the stored account.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};

use super::*;

pub(crate) const KEY: &str = "good-key";
/// A key without `asset.download` or `album.read`.
pub(crate) const VIEW_KEY: &str = "view-only-key";
/// A key with only `asset.read`.
pub(crate) const READ_KEY: &str = "read-only-key";
pub(crate) const BEACH: &str = "c4e997f9-d8df-49de-996f-28e9e108c41e";
pub(crate) const CLIP: &str = "d0c9946f-49e1-4a25-aac9-f96b687c068d";
pub(crate) const ALBUM: &str = "1d5591ba-d99e-4ba9-ab46-eb1ae474cc84";
pub(crate) const MISSING: &str = "00000000-0000-4000-8000-000000000000";
/// An asset whose original breaks off after a few bytes.
pub(crate) const BROKEN: &str = "0b0b0b0b-0000-4000-8000-000000000000";

/// The stand-in's state: the search bodies it was sent, the bytes of the
/// originals, and how originals are sent and were asked for.
#[derive(Clone, Default)]
pub(crate) struct Mock {
    pub bodies: Arc<Mutex<Vec<(String, Value)>>>,
    pub original: Arc<Mutex<Vec<u8>>>,
    /// The size an asset says it has (`exifInfo.fileSizeInByte`); 0: the usual.
    pub size: Arc<AtomicU64>,
    /// Originals in 64 KiB chunks without a `Content-Length`.
    pub chunked: Arc<AtomicBool>,
    /// Wait this long before answering an original.
    pub delay_ms: Arc<AtomicU64>,
    /// Originals asked for, being answered now, and the most at once.
    pub downloads: Arc<AtomicUsize>,
    pub running: Arc<AtomicUsize>,
    pub most: Arc<AtomicUsize>,
    /// The keys were deleted in Immich: `/api/api-keys/me` answers 401.
    pub revoked: Arc<AtomicBool>,
}

fn permissions(key: &str) -> Option<Vec<&'static str>> {
    match key {
        KEY => Some(vec!["asset.read", "asset.view", "asset.download", "album.read"]),
        VIEW_KEY => Some(vec!["asset.read", "asset.view"]),
        READ_KEY => Some(vec!["asset.read"]),
        "all-key" => Some(vec!["all"]),
        _ => None,
    }
}

fn key_of(h: &HeaderMap) -> String {
    h.get("x-api-key").and_then(|v| v.to_str().ok()).unwrap_or_default().to_string()
}

fn refuse(h: &HeaderMap, need: &str) -> Option<Response> {
    let Some(p) = permissions(&key_of(h)) else {
        return Some((StatusCode::UNAUTHORIZED, Json(json!({"message": "Invalid API key"}))).into_response());
    };
    if !p.contains(&need) && !p.contains(&"all") {
        return Some((StatusCode::FORBIDDEN, Json(json!({"message": format!("Missing required permission: {need}")}))).into_response());
    }
    None
}

pub(crate) fn asset_json(id: &str, name: &str, kind: &str, mime: &str, date: &str) -> Value {
    json!({
        "id": id, "type": kind, "originalFileName": name, "originalMimeType": mime,
        "fileCreatedAt": date, "localDateTime": date, "createdAt": "2026-12-15T22:07:02.640Z",
        "updatedAt": "2026-12-15T22:07:03.595Z", "thumbhash": "ohsDBYCYyGiQl5meKJYshl2IwAja",
        "width": 1600, "height": 1200, "isFavorite": kind == "VIDEO", "isTrashed": false,
        "visibility": "timeline", "ownerId": "c7b9ad9d-28ec-4fac-ac76-72cba1f9cc60",
        "originalPath": "/data/upload/secret/path.jpg", "checksum": "x", "duration": null,
        "exifInfo": {"fileSizeInByte": 46057}
    })
}

fn assets() -> Vec<Value> {
    vec![
        asset_json(BEACH, "beach.jpg", "IMAGE", "image/jpeg", "2026-10-10T10:00:00.000Z"),
        asset_json(CLIP, "clip.mp4", "VIDEO", "video/mp4", "2026-09-18T10:00:00.000Z"),
    ]
}

/// Serve the stand-in on 127.0.0.1; its address (Immich at `/`, and a
/// server that is not Immich under `/other`).
pub(crate) async fn serve(mock: Mock) -> String {
    let app = Router::new()
        .route(
            "/api/api-keys/me",
            get(|State(m): State<Mock>, h: HeaderMap| async move {
                match permissions(&key_of(&h)).filter(|_| !m.revoked.load(Ordering::SeqCst)) {
                    Some(p) => Json(json!({"id": "f6bbb64c-b078-446b-bd1a-e396f1afa596", "name": "Rave", "permissions": p})).into_response(),
                    None => (StatusCode::UNAUTHORIZED, Json(json!({"message": "Invalid API key"}))).into_response(),
                }
            }),
        )
        .route("/api/server/version", get(|| async { Json(json!({"major": 3, "minor": 4, "patch": 2, "prerelease": null})) }))
        .route("/api/server/features", get(|| async { Json(json!({"smartSearch": true, "search": true})) }))
        .route(
            "/api/search/metadata",
            post(|State(m): State<Mock>, h: HeaderMap, Json(body): Json<Value>| async move {
                if let Some(r) = refuse(&h, "asset.read") {
                    return r;
                }
                m.bodies.lock().unwrap().push(("metadata".into(), body.clone()));
                let mut items = assets();
                if body["albumIds"].is_array() {
                    items.truncate(1);
                }
                if body["type"] == "VIDEO" {
                    items.retain(|a| a["type"] == "VIDEO");
                }
                if let Some(n) = body["originalFileName"].as_str() {
                    items.retain(|a| a["originalFileName"].as_str().unwrap().contains(n));
                }
                // Page 1 says there is a page 2 (as Immich does, a string); page 2 ends.
                let next = if body["page"].is_null() && body["cursor"].is_null() { json!("2") } else { Value::Null };
                Json(json!({"albums": {"total": 0, "count": 0, "items": [], "facets": []},
                    "assets": {"total": items.len(), "count": items.len(), "items": items, "facets": [], "nextPage": next, "nextCursor": null}}))
                .into_response()
            }),
        )
        .route(
            "/api/search/smart",
            post(|State(m): State<Mock>, h: HeaderMap, Json(body): Json<Value>| async move {
                if let Some(r) = refuse(&h, "asset.read") {
                    return r;
                }
                m.bodies.lock().unwrap().push(("smart".into(), body.clone()));
                Json(json!({"albums": {"items": []}, "assets": {"items": [assets()[0]], "nextPage": null}})).into_response()
            }),
        )
        .route(
            "/api/albums",
            get(|h: HeaderMap| async move {
                if let Some(r) = refuse(&h, "album.read") {
                    return r;
                }
                Json(json!([
                    {"id": "93046511-a670-4c06-8611-0a5342515aa0", "albumName": "Empty album", "assetCount": 0, "albumThumbnailAssetId": null,
                     "shared": false, "updatedAt": "2026-12-15T22:07:02.740Z"},
                    {"id": ALBUM, "albumName": "Summer trip", "assetCount": 3, "albumThumbnailAssetId": BEACH, "shared": true,
                     "startDate": "2026-07-10T10:00:00.000Z", "endDate": "2026-10-10T10:00:00.000Z",
                     "lastModifiedAssetTimestamp": "2026-12-15T23:00:00.000Z", "updatedAt": "2026-12-15T22:07:02.706Z"},
                    {"albumName": "no id"}
                ]))
                .into_response()
            }),
        )
        .route(
            "/api/assets/{id}",
            get(|State(m): State<Mock>, Path(id): Path<String>, h: HeaderMap| async move {
                if let Some(r) = refuse(&h, "asset.read") {
                    return r;
                }
                let mut all = assets();
                all.push(asset_json(BROKEN, "broken.jpg", "IMAGE", "image/jpeg", "2026-08-01T10:00:00.000Z"));
                match all.into_iter().find(|a| a["id"] == id.as_str()) {
                    Some(mut a) => {
                        let size = m.size.load(Ordering::SeqCst);
                        if size > 0 {
                            a["exifInfo"]["fileSizeInByte"] = json!(size);
                        }
                        Json(a).into_response()
                    }
                    None => (StatusCode::BAD_REQUEST, Json(json!({"message": "Not found or no asset.read access"}))).into_response(),
                }
            }),
        )
        .route(
            "/api/assets/{id}/thumbnail",
            get(|Path(id): Path<String>, h: HeaderMap, q: axum::extract::Query<std::collections::HashMap<String, String>>| async move {
                if let Some(r) = refuse(&h, "asset.view") {
                    return r;
                }
                if id == MISSING {
                    return (StatusCode::BAD_REQUEST, Json(json!({"message": "Not found or no asset.view access"}))).into_response();
                }
                let (ct, body) = match q.get("size").map(String::as_str) {
                    Some("preview") => ("image/jpeg", b"preview-jpeg".to_vec()),
                    _ => ("image/webp", b"RIFF-thumb-webp".to_vec()),
                };
                ([("content-type", ct)], body).into_response()
            }),
        )
        .route(
            "/api/assets/{id}/original",
            get(|State(m): State<Mock>, Path(id): Path<String>, h: HeaderMap| async move {
                if let Some(r) = refuse(&h, "asset.download") {
                    return r;
                }
                m.downloads.fetch_add(1, Ordering::SeqCst);
                let now = m.running.fetch_add(1, Ordering::SeqCst) + 1;
                m.most.fetch_max(now, Ordering::SeqCst);
                tokio::time::sleep(std::time::Duration::from_millis(m.delay_ms.load(Ordering::SeqCst))).await;
                m.running.fetch_sub(1, Ordering::SeqCst);
                if id == BROKEN {
                    // Some bytes and the headers first, then the break.
                    use futures::StreamExt;
                    let parts = futures::stream::iter([false, true]).then(|cut| async move {
                        if cut {
                            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                            Err(std::io::Error::other("cut"))
                        } else {
                            Ok(axum::body::Bytes::from_static(b"abc"))
                        }
                    });
                    return ([("content-type", "image/jpeg")], axum::body::Body::from_stream(parts)).into_response();
                }
                let data = m.original.lock().unwrap().clone();
                if m.chunked.load(Ordering::SeqCst) {
                    let parts: Vec<Result<axum::body::Bytes, std::io::Error>> = data.chunks(64 * 1024).map(|c| Ok(axum::body::Bytes::copy_from_slice(c))).collect();
                    return ([("content-type", "image/jpeg")], axum::body::Body::from_stream(futures::stream::iter(parts))).into_response();
                }
                if let Some(range) = h.get("range").and_then(|v| v.to_str().ok()) {
                    let (a, b) = range.trim_start_matches("bytes=").split_once('-').unwrap();
                    let (a, b): (usize, usize) = (a.parse().unwrap(), b.parse().unwrap());
                    let part = data[a..=b].to_vec();
                    return (
                        StatusCode::PARTIAL_CONTENT,
                        [("content-type", "image/jpeg".to_string()), ("content-range", format!("bytes {a}-{b}/{}", data.len())), ("accept-ranges", "bytes".to_string())],
                        part,
                    )
                        .into_response();
                }
                ([("content-type", "image/jpeg"), ("content-disposition", "inline; filename*=UTF-8''beach%20%C3%A5.jpg"), ("accept-ranges", "bytes")], data).into_response()
            }),
        )
        .route("/other/api/api-keys/me", get(|| async { (StatusCode::NOT_FOUND, [("content-type", "text/html")], "<html>Not here</html>") }))
        .route("/moved/api/api-keys/me", get(|| async { (StatusCode::FOUND, [("location", "http://10.1.2.3/")]) }))
        .with_state(mock);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    format!("http://{addr}")
}

fn svc() -> Immich {
    Immich::new(PrivateHosts::parse_for("127.0.0.1/32", "IMMICH_ALLOWED_PRIVATE_HOSTS").unwrap(), &[7u8; 32]).unwrap()
}

fn conn(svc: &Immich, base: &str, key: &str) -> Conn {
    Conn { base: svc.check_url(base).unwrap(), key: key.into() }
}

#[test]
fn addresses_lose_api_and_slashes_and_private_ones_must_be_listed() {
    assert_eq!(base_of(" https://photos.example.com/api/ "), "https://photos.example.com");
    assert_eq!(base_of("https://example.com/immich/API"), "https://example.com/immich");
    assert_eq!(base_of("https://example.com/apis"), "https://example.com/apis");

    let none = Immich::new(PrivateHosts::default(), &[1u8; 32]).unwrap();
    assert!(!none.allows_private());
    assert_eq!(none.check_url("http://192.168.1.20:2283").unwrap_err(), Fail::Url("refused"));
    assert_eq!(none.check_url("http://photos.example.com").unwrap_err(), Fail::Url("http_not_allowed"));
    assert_eq!(none.check_url("ftp://photos.example.com").unwrap_err(), Fail::Url("bad_url"));
    assert_eq!(none.check_url("https://user:pw@photos.example.com").unwrap_err(), Fail::Url("bad_url"));
    assert_eq!(none.check_url("https://photos.example.com/?x=1").unwrap_err(), Fail::Url("bad_url"));
    assert_eq!(none.check_url("http://169.254.169.254").unwrap_err(), Fail::Url("refused"));
    assert!(none.check_url("https://photos.example.com/api").is_ok());

    let lan = Immich::new(PrivateHosts::parse_for("192.168.1.0/24 immich.internal", "IMMICH_ALLOWED_PRIVATE_HOSTS").unwrap(), &[1u8; 32]).unwrap();
    assert!(lan.allows_private());
    assert_eq!(lan.check_url("http://192.168.1.20:2283/api").unwrap().as_str(), "http://192.168.1.20:2283/");
    assert!(lan.check_url("http://immich.internal:2283").is_ok());
    assert_eq!(lan.check_url("http://10.0.0.5:2283").unwrap_err(), Fail::Url("refused"));
    // Link-local stays refused even inside a listed range.
    let wide = Immich::new(PrivateHosts::parse_for("0.0.0.0/0", "IMMICH_ALLOWED_PRIVATE_HOSTS").unwrap(), &[1u8; 32]).unwrap();
    assert_eq!(wide.check_url("http://169.254.169.254").unwrap_err(), Fail::Url("refused"));
}

#[tokio::test]
async fn a_stored_account_says_why_it_does_not_work() {
    let mock = Mock::default();
    let base = serve(mock.clone()).await;
    let svc = svc();
    let stored = |user: &str, url: &str, key: &str| Stored {
        url_sealed: svc.seal(user, "url", url),
        key_sealed: svc.seal(user, "key", key),
        host: String::new(),
        key_name: String::new(),
        permissions: String::new(),
        version: String::new(),
        smart_search: false,
        connected_at: 0,
        checked_at: 0,
    };
    let good = stored("u1", &base, KEY);
    assert!(svc.conn_state("u1", &good).is_ok());
    assert_eq!(svc.problem("u1", &good, true).await, None);
    // Sealed for another user (or another key file): unreadable here.
    assert_eq!(svc.conn_state("u2", &good).unwrap_err(), Problem::Unreadable);
    // An address the administrator no longer allows.
    let refused = stored("u1", "http://10.9.9.9:2283", KEY);
    assert_eq!(svc.problem("u1", &refused, false).await, Some(Problem::AddressRefused));
    // The key deleted in Immich: only seen when Immich is asked.
    mock.revoked.store(true, Ordering::SeqCst);
    assert_eq!(svc.problem("u1", &good, false).await, None);
    assert_eq!(svc.problem("u1", &good, true).await, Some(Problem::KeyRejected));
    // Nothing answering there.
    let gone = stored("u1", "http://127.0.0.1:9", KEY);
    assert_eq!(svc.problem("u1", &gone, true).await, Some(Problem::Unreachable));
    assert_eq!(serde_json::to_value(Problem::KeyRejected).unwrap(), json!("key_rejected"));
}

#[test]
fn ids_are_uuids_before_they_go_into_a_path() {
    assert!(checked_id(BEACH).is_ok());
    for bad in ["../albums", "c4e997f9-d8df-49de-996f-28e9e108c41", "c4e997f9xd8df-49de-996f-28e9e108c41e", "c4e997f9-d8df-49de-996f-28e9e108c4%2", ""] {
        assert_eq!(checked_id(bad), Err(Fail::NotFound), "{bad}");
    }
}

#[test]
fn search_bodies_follow_what_is_asked() {
    let s = |f: &dyn Fn(&mut Search)| {
        let mut s = Search { size: 100, ..Default::default() };
        f(&mut s);
        s
    };
    // The timeline: no order, no dates (Immich 3.2 refuses `order` with a cursor).
    let (path, body) = search_request(&s(&|_| {}), true);
    assert_eq!((path, body), ("/search/metadata", json!({"size": 100, "withExif": true})));
    let (path, body) = search_request(&s(&|s| s.q = Some("  beach at sunset ".into())), true);
    assert_eq!((path, &body["query"]), ("/search/smart", &json!("beach at sunset")));
    let (path, body) = search_request(&s(&|s| s.q = Some("IMG_12".into())), false);
    assert_eq!((path, &body["originalFileName"]), ("/search/metadata", &json!("IMG_12")));
    let (_, body) = search_request(&s(&|s| s.q = Some("   ".into())), true);
    assert!(body.get("query").is_none() && body.get("originalFileName").is_none());
    let (_, body) = search_request(&s(&|s| {
        s.album = Some(ALBUM.into());
        s.media = Some("video".into());
        s.size = 5000;
    }), false);
    assert_eq!((&body["albumIds"], &body["type"], &body["size"]), (&json!([ALBUM]), &json!("VIDEO"), &json!(MAX_PAGE)));
    let (_, body) = search_request(&s(&|s| s.album = Some("../x".into())), false);
    assert!(body.get("albumIds").is_none());
    // Where the last page ended: a page number, or a cursor (not for smart search).
    let (_, body) = search_request(&s(&|s| s.next = Some("p:3".into())), false);
    assert_eq!(body["page"], 3);
    let (_, body) = search_request(&s(&|s| s.next = Some("c:abc".into())), false);
    assert_eq!(body["cursor"], "abc");
    let (_, body) = search_request(&s(&|s| {
        s.next = Some("c:abc".into());
        s.q = Some("cat".into());
    }), true);
    assert!(body.get("cursor").is_none());
    let (_, body) = search_request(&s(&|s| s.next = Some("p:nonsense".into())), false);
    assert!(body.get("page").is_none());
}

#[test]
fn the_next_page_is_a_cursor_or_a_number() {
    assert_eq!(next_token(&json!({"nextPage": "2", "nextCursor": null})), Some("p:2".into()));
    assert_eq!(next_token(&json!({"nextPage": 3})), Some("p:3".into()));
    assert_eq!(next_token(&json!({"nextPage": "2", "nextCursor": "eyJ0"})), Some("c:eyJ0".into()));
    assert_eq!(next_token(&json!({"nextPage": null, "nextCursor": null})), None);
    assert_eq!(next_token(&json!({"nextPage": "two"})), None);
}

#[test]
fn assets_are_read_as_immich_answers_them() {
    let a = asset_of(&asset_json(BEACH, "beach.jpg", "IMAGE", "image/jpeg", "2026-10-10T10:00:00.000Z")).unwrap();
    assert_eq!((a.filename.as_str(), a.content_type.as_str(), a.file_type.as_str(), a.media.as_str()), ("beach.jpg", "image/jpeg", "images", "image"));
    assert_eq!((a.date, a.size, a.width, a.version.as_str()), (1_791_626_400, 46057, Some(1600), "ohsDBYCYyGiQl5meKJYshl2IwAja"));
    let v = asset_of(&asset_json(CLIP, "clip.mp4", "VIDEO", "video/mp4", "2026-09-18T10:00:00.000Z")).unwrap();
    assert_eq!((v.media.as_str(), v.favorite), ("video", true));
    // A name with a path or nothing at all, no type: made storable.
    let mut odd = asset_json(BEACH, "../../etc/passwd", "IMAGE", "", "nonsense");
    odd["fileCreatedAt"] = Value::Null;
    odd["originalMimeType"] = Value::Null;
    let a = asset_of(&odd).unwrap();
    assert!(!a.filename.contains('/'));
    assert_eq!(a.date, 1_797_372_422, "createdAt when there is no file date");
    let mut nameless = asset_json(BEACH, "", "IMAGE", "image/jpeg", "2026-10-10T10:00:00.000Z");
    nameless["exifInfo"] = Value::Null;
    let a = asset_of(&nameless).unwrap();
    assert_eq!((a.filename.as_str(), a.size), ("photo", 0));
    // In the trash, or no proper id: left out.
    let mut trashed = asset_json(BEACH, "a.jpg", "IMAGE", "image/jpeg", "2026-10-10T10:00:00.000Z");
    trashed["isTrashed"] = json!(true);
    assert!(asset_of(&trashed).is_none());
    assert!(asset_of(&asset_json("../x", "a.jpg", "IMAGE", "image/jpeg", "2026-10-10T10:00:00.000Z")).is_none());
}

#[test]
fn disposition_names_are_decoded() {
    assert_eq!(disposition_name("inline; filename*=UTF-8''beach%20%C3%A5.jpg").as_deref(), Some("beach å.jpg"));
    assert_eq!(disposition_name("attachment; filename=\"a b.png\"").as_deref(), Some("a b.png"));
    assert_eq!(disposition_name("inline"), None);
    assert!(valid_range("bytes=0-99") && valid_range("bytes=100-") && valid_range("bytes=-500"));
    assert!(!valid_range("bytes=0-1,5-6") && !valid_range("bytes=-") && !valid_range("items=0-1") && !valid_range("bytes=a-b"));
}

#[tokio::test]
async fn the_key_is_checked_with_its_own_permissions() {
    let base = serve(Mock::default()).await;
    let svc = svc();
    let info = svc.key_info(&conn(&svc, &base, KEY)).await.unwrap();
    assert_eq!(info.name, "Rave");
    assert!(info.missing_required().is_empty());
    assert_eq!(svc.key_info(&conn(&svc, &base, READ_KEY)).await.unwrap().missing_required(), vec!["asset.view".to_string()]);
    assert!(svc.key_info(&conn(&svc, &base, "all-key")).await.unwrap().missing_required().is_empty());
    assert_eq!(svc.key_info(&conn(&svc, &base, "wrong")).await.unwrap_err(), Fail::BadKey);
    assert_eq!(svc.key_info(&conn(&svc, &format!("{base}/other"), KEY)).await.unwrap_err(), Fail::NotImmich);
    // A redirect is not followed (here to a private address Rave may not reach).
    assert_eq!(svc.key_info(&conn(&svc, &format!("{base}/moved"), KEY)).await.unwrap_err(), Fail::Unreachable("redirect".into()));
    assert_eq!(svc.server_info(&conn(&svc, &base, KEY)).await, ("3.4.2".to_string(), true));
    // Nothing listening.
    let closed = Conn { base: svc.check_url("http://127.0.0.1:9").unwrap(), key: KEY.into() };
    assert!(matches!(svc.key_info(&closed).await.unwrap_err(), Fail::Unreachable(_)));
    assert_eq!(svc.server_info(&closed).await, (String::new(), false));
}

#[tokio::test]
async fn searches_albums_thumbnails_and_originals() {
    let mock = Mock::default();
    *mock.original.lock().unwrap() = b"0123456789".to_vec();
    let base = serve(mock.clone()).await;
    let svc = svc();
    let c = conn(&svc, &format!("{base}/api/"), KEY);

    let page = svc.search(&c, &Search { size: 50, ..Default::default() }, true).await.unwrap();
    assert_eq!(page.items.iter().map(|a| a.filename.as_str()).collect::<Vec<_>>(), ["beach.jpg", "clip.mp4"]);
    assert_eq!((page.next.as_deref(), page.smart), (Some("p:2"), false));
    let page = svc.search(&c, &Search { size: 50, next: page.next, ..Default::default() }, true).await.unwrap();
    assert_eq!(page.next, None);
    let page = svc.search(&c, &Search { q: Some("sunset".into()), size: 50, ..Default::default() }, true).await.unwrap();
    assert!(page.smart);
    let page = svc.search(&c, &Search { q: Some("clip".into()), size: 50, ..Default::default() }, false).await.unwrap();
    assert_eq!(page.items.len(), 1);
    let bodies = mock.bodies.lock().unwrap().clone();
    assert_eq!(bodies.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), ["metadata", "metadata", "smart", "metadata"]);
    assert_eq!(bodies[1].1["page"], 2);

    let albums = svc.albums(&c).await.unwrap();
    assert_eq!(albums.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["Summer trip", "Empty album"], "newest change first, no album without an id");
    assert_eq!((albums[0].count, albums[0].cover.as_deref(), albums[0].shared), (3, Some(BEACH), true));

    let (bytes, mime) = svc.thumbnail(&c, BEACH, ThumbSize::Thumbnail).await.unwrap();
    assert_eq!((bytes.as_slice(), mime.as_str()), (b"RIFF-thumb-webp".as_slice(), "image/webp"));
    let (_, mime) = svc.thumbnail(&c, BEACH, ThumbSize::Preview).await.unwrap();
    assert_eq!(mime, "image/jpeg");
    assert_eq!(svc.thumbnail(&c, MISSING, ThumbSize::Thumbnail).await.unwrap_err(), Fail::NotFound);
    assert_eq!(svc.thumbnail(&c, "../../server/about", ThumbSize::Thumbnail).await.unwrap_err(), Fail::NotFound);

    let (data, mime, name) = svc.original_bytes(&c, BEACH, 100).await.unwrap();
    assert_eq!((data.as_slice(), mime.as_str(), name.as_deref()), (b"0123456789".as_slice(), "image/jpeg", Some("beach å.jpg")));
    assert_eq!(svc.original_bytes(&c, BEACH, 5).await.unwrap_err(), Fail::TooLarge);
    let part = svc.original(&c, BEACH, Some("bytes=2-4")).await.unwrap();
    assert_eq!(part.status(), reqwest::StatusCode::PARTIAL_CONTENT);
    assert_eq!(svc.asset(&c, CLIP).await.unwrap().filename, "clip.mp4");
    assert_eq!(svc.asset(&c, MISSING).await.unwrap_err(), Fail::NotFound);

    // An original that breaks off: the error says why, never where.
    use futures::StreamExt;
    let broken = svc.original(&c, BROKEN, None).await.unwrap();
    let parts: Vec<_> = super::body_stream(broken).collect().await;
    let err = parts.iter().find_map(|p| p.as_ref().err()).expect("the break is an error").to_string();
    assert!(err.starts_with("Immich: the original broke off"), "{err}");
    assert!(!err.contains("127.0.0.1") && !err.contains("/api/assets"), "{err}");

    // A narrower key: Immich's refusal names the permission.
    let view = conn(&svc, &base, VIEW_KEY);
    assert_eq!(svc.original_bytes(&view, BEACH, 100).await.unwrap_err(), Fail::Missing("asset.download".into()));
    assert_eq!(svc.albums(&view).await.unwrap_err(), Fail::Missing("album.read".into()));
    assert!(svc.thumbnail(&view, BEACH, ThumbSize::Thumbnail).await.is_ok());
}

#[test]
fn the_account_is_stored_sealed_and_bound_to_its_user() {
    let c = crate::db::pool::open_test_db();
    let svc = svc();
    assert_eq!(load(&c).unwrap(), None);
    let s = Stored {
        url_sealed: svc.seal("u1", "url", "http://127.0.0.1:2283/"),
        key_sealed: svc.seal("u1", "key", KEY),
        host: "http://127.0.0.1:2283".into(),
        key_name: "Rave".into(),
        permissions: "asset.read asset.view".into(),
        version: "3.4.2".into(),
        smart_search: true,
        connected_at: 100,
        checked_at: 100,
    };
    save(&c, &s).unwrap();
    let back = load(&c).unwrap().unwrap();
    assert_eq!(back, s);
    let conn = svc.conn_of("u1", &back).unwrap();
    assert_eq!((conn.base.as_str(), conn.key.as_str()), ("http://127.0.0.1:2283/", KEY));
    assert!(!format!("{conn:?}").contains(KEY), "the key is never in a debug print");
    // Another user's row does not open; neither does a value moved between fields.
    assert!(svc.conn_of("u2", &back).is_none());
    assert!(svc.open("u1", "url", &back.key_sealed).is_none());
    // Another key file: as if not connected.
    assert!(Immich::new(PrivateHosts::parse_for("127.0.0.1/32", "X").unwrap(), &[8u8; 32]).unwrap().conn_of("u1", &back).is_none());

    let view = back.view();
    assert_eq!((view.can_download, view.can_albums, view.broad), (false, false, false));
    // The same server again: the first connection's date stays; another server: a new one.
    save(&c, &Stored { permissions: "all".into(), connected_at: 200, checked_at: 200, ..s.clone() }).unwrap();
    let again = load(&c).unwrap().unwrap();
    assert_eq!((again.connected_at, again.checked_at), (100, 200));
    let view = again.view();
    assert_eq!((view.can_download, view.can_albums, view.broad), (true, true, true));
    save(&c, &Stored { host: "https://photos.example.com".into(), connected_at: 300, checked_at: 300, ..s }).unwrap();
    assert_eq!(load(&c).unwrap().unwrap().connected_at, 300);
    assert!(delete(&c).unwrap());
    assert!(!delete(&c).unwrap());
    assert_eq!(load(&c).unwrap(), None);
}

/// Against a real Immich server (not run by default): `IMMICH_TEST_URL`,
/// `IMMICH_TEST_KEY` (asset.read, asset.view, asset.download, album.read),
/// `IMMICH_TEST_VIEW_KEY` (asset.read, asset.view), `IMMICH_TEST_HOSTS`
/// (what to allow, e.g. `172.17.0.1/32`); the library needs a few photos
/// and an album.
#[tokio::test]
#[ignore]
async fn against_a_real_immich() {
    let env = |k: &str| std::env::var(k).unwrap_or_else(|_| panic!("{k}"));
    let svc = Immich::new(PrivateHosts::parse_for(&env("IMMICH_TEST_HOSTS"), "IMMICH_TEST_HOSTS").unwrap(), &[9u8; 32]).unwrap();
    let c = conn(&svc, &env("IMMICH_TEST_URL"), &env("IMMICH_TEST_KEY"));
    let info = svc.key_info(&c).await.unwrap();
    assert!(info.missing_required().is_empty(), "{info:?}");
    let (version, smart) = svc.server_info(&c).await;
    eprintln!("Immich {version}, smart search {smart}, key {:?} {:?}", info.name, info.permissions);
    let first = svc.search(&c, &Search { size: 3, ..Default::default() }, smart).await.unwrap();
    assert_eq!(first.items.len(), 3);
    assert!(first.items.windows(2).all(|w| w[0].date >= w[1].date), "newest first");
    let second = svc.search(&c, &Search { size: 3, next: first.next.clone(), ..Default::default() }, smart).await.unwrap();
    assert!(!second.items.is_empty());
    assert!(second.items.iter().all(|a| first.items.iter().all(|b| a.id != b.id)), "the next page is another page");
    eprintln!("pages: {:?} then {:?}", first.items.iter().map(|a| &a.filename).collect::<Vec<_>>(), second.items.iter().map(|a| &a.filename).collect::<Vec<_>>());
    let a = &first.items[0];
    assert!(a.size > 0 && a.width.is_some() && !a.version.is_empty(), "{a:?}");
    if smart {
        let found = svc.search(&c, &Search { q: Some("sunset".into()), size: 5, ..Default::default() }, true).await.unwrap();
        assert!(found.smart && !found.items.is_empty());
        eprintln!("smart 'sunset': {:?}", found.items.iter().map(|a| &a.filename).collect::<Vec<_>>());
    }
    let by_name = svc.search(&c, &Search { q: Some(a.filename[..3].to_string()), size: 5, ..Default::default() }, false).await.unwrap();
    assert!(by_name.items.iter().any(|x| x.id == a.id));
    let albums = svc.albums(&c).await.unwrap();
    let album = albums.iter().find(|al| al.count > 0).expect("an album with photos");
    let inside = svc.search(&c, &Search { album: Some(album.id.clone()), size: 50, ..Default::default() }, smart).await.unwrap();
    assert_eq!(inside.items.len() as u64, album.count);
    let videos = svc.search(&c, &Search { media: Some("video".into()), size: 50, ..Default::default() }, smart).await.unwrap();
    assert!(videos.items.iter().all(|v| v.media == "video"));
    let (thumb, mime) = svc.thumbnail(&c, &a.id, ThumbSize::Thumbnail).await.unwrap();
    assert!(!thumb.is_empty() && mime == "image/webp", "{mime}");
    let (_, mime) = svc.thumbnail(&c, &a.id, ThumbSize::Preview).await.unwrap();
    assert_eq!(mime, "image/jpeg");
    let (data, _, name) = svc.original_bytes(&c, &a.id, 50 << 20).await.unwrap();
    assert_eq!(data.len() as u64, a.size);
    assert_eq!(name.as_deref(), Some(a.filename.as_str()));
    let part = svc.original(&c, &a.id, Some("bytes=0-9")).await.unwrap();
    assert_eq!(part.status(), reqwest::StatusCode::PARTIAL_CONTENT);
    assert_eq!(svc.asset(&c, &a.id).await.unwrap().id, a.id);
    assert_eq!(svc.thumbnail(&c, MISSING, ThumbSize::Thumbnail).await.unwrap_err(), Fail::NotFound);

    let view = conn(&svc, &env("IMMICH_TEST_URL"), &env("IMMICH_TEST_VIEW_KEY"));
    assert_eq!(svc.original_bytes(&view, &a.id, 50 << 20).await.unwrap_err(), Fail::Missing("asset.download".into()));
    assert_eq!(svc.albums(&view).await.unwrap_err(), Fail::Missing("album.read".into()));
    let wrong = conn(&svc, &env("IMMICH_TEST_URL"), "not-a-key");
    assert_eq!(svc.key_info(&wrong).await.unwrap_err(), Fail::BadKey);
}
