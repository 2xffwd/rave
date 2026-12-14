//! `GET /.well-known/assetlinks.json` (Digital Asset Links): lets the Android
//! app use passkeys for this server. Android's Credential Manager gives an
//! app's WebView passkeys for a domain only when the domain lists the app
//! (package and signing certificate) with
//! `delegate_permission/common.get_login_creds`; without it the phone says
//! "Passkeys not supported for this app".
//!
//! The file must be at the root of the passkeys' domain (`WEBAUTHN_RP_ID`),
//! over https, answered 200 with `application/json` and no redirect. Served
//! only when passkeys are configured; 404 otherwise.

use std::sync::Arc;

use axum::Extension;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use crate::config::AppConfig;
use crate::mfa::passkey::ANDROID_APPS;

/// The statement list: one per app build in `ANDROID_APPS`.
pub fn statements() -> Value {
    Value::Array(
        ANDROID_APPS
            .iter()
            .map(|app| {
                json!({
                    "relation": ["delegate_permission/common.get_login_creds"],
                    "target": {
                        "namespace": "android_app",
                        "package_name": app.package,
                        "sha256_cert_fingerprints": [app.cert_sha256],
                    },
                })
            })
            .collect(),
    )
}

pub async fn asset_links(Extension(config): Extension<Arc<AppConfig>>) -> Response {
    if config.webauthn_rp_id.is_none() || config.webauthn_rp_origin.is_none() {
        return StatusCode::NOT_FOUND.into_response();
    }
    let mut resp = axum::Json(statements()).into_response();
    resp.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("public, max-age=3600"));
    resp
}
