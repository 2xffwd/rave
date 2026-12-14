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
    let resp = app.clone().oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap()).await.unwrap();
    let (status, headers) = (resp.status(), resp.headers().clone());
    (status, headers, resp.into_body().collect().await.unwrap().to_bytes().to_vec())
}

fn check_statements(body: &[u8]) {
    let v: Value = serde_json::from_slice(body).expect("JSON");
    let list = v.as_array().expect("a statement list");
    assert_eq!(list.len(), crate::mfa::passkey::ANDROID_APPS.len());
    let play = list
        .iter()
        .find(|s| s["target"]["package_name"] == "se.sensnology.rave")
        .expect("the Play app");
    assert_eq!(play["relation"], serde_json::json!(["delegate_permission/common.get_login_creds"]));
    assert_eq!(play["target"]["namespace"], "android_app");
    let fp = play["target"]["sha256_cert_fingerprints"][0].as_str().unwrap();
    assert_eq!(fp.len(), 32 * 3 - 1, "colon-separated SHA-256: {fp}");
    assert!(list.iter().any(|s| s["target"]["package_name"] == "se.sensnology.rave.test"));
}

#[tokio::test]
async fn served_as_json_when_passkeys_are_on() {
    let (app, _s) = app(|_| {});
    let (status, headers, body) = get(&app, "/.well-known/assetlinks.json").await;
    assert_eq!(status, StatusCode::OK);
    assert!(headers[axum::http::header::CONTENT_TYPE].to_str().unwrap().starts_with("application/json"));
    check_statements(&body);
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
