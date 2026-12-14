//! `GET /.well-known/assetlinks.json` (Digital Asset Links): lets the Android
//! app use passkeys for this server. Android's Credential Manager gives an
//! app's WebView passkeys for a domain only when the domain lists the app
//! (package and signing certificate) with
//! `delegate_permission/common.get_login_creds`; without it the phone says
//! "Passkeys not supported for this app".
//!
//! The file must be at the root of the passkeys' domain (`WEBAUTHN_RP_ID`),
//! over https, answered 200 with `application/json` and no redirect. Served
//! only when passkeys are configured, and only for the RP ID's host; 404
//! otherwise. Lists the Play app, plus PASSKEY_ANDROID_APPS.

use std::net::IpAddr;
use std::sync::Arc;

use axum::Extension;
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use crate::config::AppConfig;
use crate::mfa::passkey::{AndroidApp, android_apps};

/// The statement list: one per app build this server trusts.
pub fn statements(apps: &[AndroidApp]) -> Value {
    Value::Array(
        apps.iter()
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

/// The host name without port, lower case (`[v6]` brackets dropped).
fn host_name(value: &str) -> String {
    let v = value.trim();
    let name = if let Some(rest) = v.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        v.rsplit_once(':').filter(|(_, port)| port.chars().all(|c| c.is_ascii_digit())).map_or(v, |(h, _)| h)
    };
    name.trim_end_matches('.').to_ascii_lowercase()
}

/// Whether the request is for the passkeys' domain (WEBAUTHN_RP_ID, or the
/// host of WEBAUTHN_RP_ORIGIN). Android asks `https://<RP ID>/.well-known/…`,
/// so other names that reach Rave get a 404 and do not learn that passkeys
/// are on. A proxy that sends its own address instead of the client's Host
/// (an IP, `localhost`, a container name without dots) is let through, and
/// so is a request that carries no host at all.
fn for_the_rp(config: &AppConfig, headers: &HeaderMap, uri: &Uri) -> bool {
    let mut wanted: Vec<String> = config.webauthn_rp_id.iter().map(|id| host_name(id)).collect();
    if let Some(host) = config.webauthn_rp_origin.as_deref().and_then(|o| url::Url::parse(o).ok()).and_then(|u| u.host_str().map(host_name)) {
        wanted.push(host);
    }
    let names: Vec<String> = [header::HOST.as_str(), "x-forwarded-host"]
        .iter()
        .flat_map(|h| headers.get_all(*h).iter())
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(host_name)
        .chain(uri.authority().map(|a| host_name(a.as_str())))
        .filter(|n| !n.is_empty())
        .collect();
    let internal = |n: &str| n == "localhost" || !n.contains('.') || n.parse::<IpAddr>().is_ok();
    names.is_empty() || names.iter().any(|n| wanted.contains(n) || internal(n))
}

pub async fn asset_links(Extension(config): Extension<Arc<AppConfig>>, headers: HeaderMap, uri: Uri) -> Response {
    if config.webauthn_rp_id.is_none() || config.webauthn_rp_origin.is_none() || !for_the_rp(&config, &headers, &uri) {
        return StatusCode::NOT_FOUND.into_response();
    }
    // Checked at start (PasskeyService::from_config); a bad list never gets here.
    let Ok(apps) = android_apps(&config) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mut resp = axum::Json(statements(&apps)).into_response();
    resp.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("public, max-age=3600"));
    resp
}
