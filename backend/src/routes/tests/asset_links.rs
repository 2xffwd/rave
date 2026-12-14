//! `/.well-known/assetlinks.json` through the router: what Android's
//! Credential Manager needs before the app's WebView may use passkeys for
//! this server (JSON, no redirect, the app builds with get_login_creds), and
//! nothing when passkeys are off. With BASE_PATH it is at the host's root.

use super::*;
use serde_json::Value;

fn app(config: impl FnOnce(&mut AppConfig)) -> (Router, TempDir) {
    let static_dir = setup_static_dir();
    let mut cfg = (*test_config(static_dir.path().to_str().unwrap())).clone();
    cfg.webauthn_rp_id = Some("mail.example.com".into());
    cfg.webauthn_rp_origin = Some("https://mail.example.com".into());
    config(&mut cfg);
    let app = create_router(AppServices { config: Arc::new(cfg), ..test_services("/tmp") });
    (app, static_dir)
}

async fn get(app: &Router, uri: &str) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    get_host(app, uri, "mail.example.com").await
}

async fn get_host(app: &Router, uri: &str, host: &str) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let req = Request::builder().uri(uri).header("host", host).body(Body::empty()).unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let (status, headers) = (resp.status(), resp.headers().clone());
    (status, headers, resp.into_body().collect().await.unwrap().to_bytes().to_vec())
}

fn packages(body: &[u8]) -> Vec<String> {
    let v: Value = serde_json::from_slice(body).expect("JSON");
    v.as_array().expect("a statement list").iter().map(|s| s["target"]["package_name"].as_str().unwrap().to_string()).collect()
}

fn check_statements(body: &[u8]) {
    let v: Value = serde_json::from_slice(body).expect("JSON");
    let list = v.as_array().expect("a statement list");
    let play = list
        .iter()
        .find(|s| s["target"]["package_name"] == "se.sensnology.rave")
        .expect("the Play app");
    assert_eq!(play["relation"], serde_json::json!(["delegate_permission/common.get_login_creds"]));
    assert_eq!(play["target"]["namespace"], "android_app");
    let fp = play["target"]["sha256_cert_fingerprints"][0].as_str().unwrap();
    assert_eq!(fp.len(), 32 * 3 - 1, "colon-separated SHA-256: {fp}");
}

#[tokio::test]
async fn served_as_json_when_passkeys_are_on() {
    let (app, _s) = app(|_| {});
    let (status, headers, body) = get(&app, "/.well-known/assetlinks.json").await;
    assert_eq!(status, StatusCode::OK);
    assert!(headers[axum::http::header::CONTENT_TYPE].to_str().unwrap().starts_with("application/json"));
    check_statements(&body);
    // The test build (upload key) is not trusted by default.
    assert_eq!(packages(&body), ["se.sensnology.rave"]);
}

#[tokio::test]
async fn lists_the_builds_the_setting_adds() {
    let fp = vec!["C0"; 32].join(":");
    let (app, _s) = app(|c| c.passkey_android_apps = Some(format!("se.sensnology.rave.test:{fp}")));
    let (status, _, body) = get(&app, "/.well-known/assetlinks.json").await;
    assert_eq!(status, StatusCode::OK);
    check_statements(&body);
    assert_eq!(packages(&body), ["se.sensnology.rave", "se.sensnology.rave.test"]);
    let v: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(v[1]["target"]["sha256_cert_fingerprints"][0], fp.as_str());
}

#[tokio::test]
async fn only_for_the_passkeys_host() {
    let (app, _s) = app(|_| {});
    // Another name that reaches Rave does not learn that passkeys are on.
    let (status, _, _) = get_host(&app, "/.well-known/assetlinks.json", "other.example.com").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // The RP ID with a port or in upper case, and a proxy that sends its
    // own address, are answered.
    for host in ["MAIL.example.com:443", "127.0.0.1:3000", "localhost:3000", "rave:3000", "[::1]:3000"] {
        let (status, _, _) = get_host(&app, "/.well-known/assetlinks.json", host).await;
        assert_eq!(status, StatusCode::OK, "{host}");
    }
    // A proxy that passes the client's name in X-Forwarded-Host.
    let req = Request::builder()
        .uri("/.well-known/assetlinks.json")
        .header("host", "rave.internal.lan")
        .header("x-forwarded-host", "mail.example.com")
        .body(Body::empty())
        .unwrap();
    assert_eq!(app.clone().oneshot(req).await.unwrap().status(), StatusCode::OK);
}

#[tokio::test]
async fn not_found_when_passkeys_are_off() {
    // Not the start page (the static fallback) either: Android would read
    // HTML as a broken file.
    let (app, _s) = app(|c| {
        c.webauthn_rp_id = None;
        c.webauthn_rp_origin = None;
    });
    let (status, _, body) = get(&app, "/.well-known/assetlinks.json").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(!String::from_utf8_lossy(&body).contains("SPA"));
}

#[tokio::test]
async fn at_the_host_root_with_a_base_path() {
    let (app, _s) = app(|c| c.base_path = Some("/rave".into()));
    let (status, _, body) = get(&app, "/.well-known/assetlinks.json").await;
    assert_eq!(status, StatusCode::OK);
    check_statements(&body);
}
