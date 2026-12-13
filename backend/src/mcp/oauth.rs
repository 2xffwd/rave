//! OAuth 2.1 for the MCP endpoint, as the MCP authorization spec describes
//! it, so MCP clients that sign in rather than take a pasted token
//! (claude.ai connectors, the Claude apps) can connect (docs/mcp.md).
//!
//! - Discovery: a 401 from `/api/mcp` names the protected resource metadata
//!   (RFC 9728, [`protected_resource`]), which names Rave as its
//!   authorization server (RFC 8414, [`authorization_server`]).
//! - Clients register themselves (RFC 7591, [`register`]): https redirect
//!   URIs, or plain http to a loopback address (native apps, RFC 8252).
//!   Public clients (`none`) or with a secret (`client_secret_basic` /
//!   `client_secret_post`). Per-IP rate limit, a cap on registrations, and
//!   registrations that never connect are pruned after a day.
//! - Authorization code with PKCE, S256 only ([`authorize`]): the request is
//!   checked, then the browser goes to the web app (`/mail?authorize=…`),
//!   which asks the signed-in user (the consent dialog, [`consent_info`],
//!   [`consent`]: session and CSRF header). The user sees the app's name and
//!   where it sends them back, and picks the scopes; sending scopes are never
//!   ticked by themselves. A bad request is shown as a page and never sent
//!   back to the client, so Rave is no open redirector for anyone who
//!   registers a redirect URI; the browser goes to the client only after the
//!   user clicked Allow or Deny.
//! - Tokens ([`token`]): access tokens for an hour, refresh tokens rotate on
//!   every use; a refresh token or code presented twice revokes the
//!   connection (it was stolen, or replayed). Only hashes are stored. Each
//!   token is bound to the MCP URL (`resource`, RFC 8707) and only accepted
//!   there. Revocation: RFC 7009 ([`revoke`]).
//! - The user's approval is a connection: a row of `app_tokens` (see
//!   `crate::db::oauth`), so it works exactly like an agent token for
//!   scopes, the audit log, rate limits, the 90-day idle expiry and
//!   revocation on a password change, and is listed, edited and revoked in
//!   Settings → AI agents.
//! - On with `MCP_ENABLED` unless `MCP_OAUTH_ENABLED=false`; never in DEMO_MODE.

use std::sync::Arc;

use axum::Extension;
use axum::body::Bytes;
use axum::extract::{Query, RawQuery};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use rand::RngCore;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::auth::app_tokens::{self, AppTokenState, hash_secret, same_hash};
use crate::auth::session::SessionState;
use crate::config::AppConfig;
use crate::db::oauth as store;
use crate::db::server::with_server_db;
use crate::error::{AppError, codes};
use crate::routes::{AppServices, FromTrustedProxy};

/// Access tokens: `rvat_` and 32 random bytes.
pub const ACCESS_PREFIX: &str = "rvat_";
const REFRESH_PREFIX: &str = "rvrt_";
const CODE_PREFIX: &str = "rvac_";
const CLIENT_PREFIX: &str = "rvc_";
/// How long an access token works (seconds).
pub const ACCESS_TTL: i64 = 3600;
/// How long a refresh token works if unused: as long as an agent token does.
const REFRESH_TTL: i64 = app_tokens::MCP_IDLE_EXPIRY_SECS;
/// How long a code may wait for its exchange.
const CODE_TTL: i64 = 120;
/// Registered clients at most (after pruning the unused ones).
const MAX_CLIENTS: u32 = 1000;
const MAX_REDIRECT_URIS: usize = 10;
const MAX_URI_LEN: usize = 2000;
const MAX_STATE_LEN: usize = 2048;
const MAX_CLIENT_NAME: usize = 100;
const MAX_REGISTRATION_BODY: usize = 16 * 1024;
const MAX_FORM_BODY: usize = 16 * 1024;
/// Ticked on the consent dialog (as for a new agent token): reading, and
/// drafting. Never sending, changing the calendar, tasks or contacts, or chat.
pub const DEFAULT_SCOPES: &[&str] = &[
    app_tokens::SCOPE_MAIL_READ,
    app_tokens::SCOPE_MAIL_DRAFT,
    app_tokens::SCOPE_CALENDAR_READ,
    app_tokens::SCOPE_TASKS_READ,
    app_tokens::SCOPE_CONTACTS_READ,
    app_tokens::SCOPE_SETTINGS_READ,
];

/// Whether OAuth is offered: MCP on, OAuth not turned off, not the demo.
pub fn enabled(config: &AppConfig) -> bool {
    config.mcp_enabled && config.mcp_oauth_enabled && !config.demo.mode
}

/// This server's address as clients reach it, with BASE_PATH: the issuer.
/// `WEBAUTHN_RP_ORIGIN` when set; else the request's host (`X-Forwarded-Host`
/// from a trusted proxy, or `Host`), https when the proxy says so. A forged
/// header changes only the answer to the request that carries it.
pub fn public_base(config: &AppConfig, headers: &HeaderMap, from_trusted_proxy: bool) -> String {
    base_from(config.webauthn_rp_origin.as_deref(), config.base_path.as_deref(), headers, from_trusted_proxy)
}

fn base_from(origin: Option<&str>, base_path: Option<&str>, headers: &HeaderMap, from_trusted_proxy: bool) -> String {
    let base = base_path.unwrap_or("").trim_end_matches('/');
    if let Some(origin) = origin.map(str::trim).filter(|o| !o.is_empty()) {
        return format!("{}{base}", origin.trim_end_matches('/'));
    }
    let first = |name: &str| {
        headers.get(name).and_then(|v| v.to_str().ok()).and_then(|v| v.split(',').next()).map(str::trim).filter(|v| !v.is_empty())
    };
    let host = from_trusted_proxy
        .then(|| first("x-forwarded-host"))
        .flatten()
        .or_else(|| first(header::HOST.as_str()))
        .filter(|h| h.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b':' | b'[' | b']')))
        .unwrap_or("localhost");
    let scheme = if crate::routes::forwarded_https(headers) { "https" } else { "http" };
    format!("{scheme}://{}{base}", host.to_ascii_lowercase())
}

/// The MCP URL: the resource tokens are for.
pub fn mcp_url(base: &str) -> String {
    format!("{base}/api/mcp")
}

/// Where the protected resource metadata is (named in the 401's `WWW-Authenticate`).
pub fn resource_metadata_url(base: &str) -> String {
    format!("{base}/.well-known/oauth-protected-resource/api/mcp")
}

/// A URL in the one form compared: scheme and host lower case, no default
/// port, no trailing slash. `None` for anything with a query or fragment.
pub fn canonical(url: &str) -> Option<String> {
    let u = url::Url::parse(url.trim()).ok()?;
    if u.query().is_some() || u.fragment().is_some() || !u.username().is_empty() || u.password().is_some() {
        return None;
    }
    let host = u.host_str()?;
    let port = u.port().map(|p| format!(":{p}")).unwrap_or_default();
    Some(format!("{}://{host}{port}{}", u.scheme(), u.path().trim_end_matches('/')))
}

/// Whether `resource` names the MCP URL `mcp`.
pub fn same_resource(resource: &str, mcp: &str) -> bool {
    matches!((canonical(resource), canonical(mcp)), (Some(a), Some(b)) if a == b)
}

fn random(prefix: &str) -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    format!("{prefix}{}", URL_SAFE_NO_PAD.encode(bytes))
}

fn no_store(mut resp: Response) -> Response {
    resp.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp.headers_mut().insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    resp
}

/// An OAuth error answer (`{error, error_description}`).
fn oauth_error(status: StatusCode, error: &str, description: &str) -> Response {
    no_store((status, axum::Json(json!({ "error": error, "error_description": description }))).into_response())
}

fn not_offered() -> Response {
    oauth_error(StatusCode::NOT_FOUND, "not_found", "OAuth for AI agents is turned off on this server")
}

fn db_failed(e: String) -> Response {
    tracing::warn!(error = %e, "OAuth: database error");
    oauth_error(StatusCode::INTERNAL_SERVER_ERROR, "server_error", "Database error")
}

// ---------------------------------------------------------------------------
// Metadata
// ---------------------------------------------------------------------------

/// `GET /.well-known/oauth-protected-resource[/api/mcp]` (RFC 9728).
pub async fn protected_resource(
    headers: HeaderMap,
    FromTrustedProxy(trusted): FromTrustedProxy,
    Extension(config): Extension<Arc<AppConfig>>,
) -> Response {
    if !enabled(&config) {
        return not_offered();
    }
    let base = public_base(&config, &headers, trusted);
    axum::Json(json!({
        "resource": mcp_url(&base),
        "authorization_servers": [base],
        "scopes_supported": app_tokens::MCP_SCOPES,
        "bearer_methods_supported": ["header"],
        "resource_name": "Rave",
    }))
    .into_response()
}

/// `GET /.well-known/oauth-authorization-server` and
/// `/.well-known/openid-configuration` (RFC 8414; the second for clients
/// that look there when the issuer has a path, BASE_PATH).
pub async fn authorization_server(
    headers: HeaderMap,
    FromTrustedProxy(trusted): FromTrustedProxy,
    Extension(config): Extension<Arc<AppConfig>>,
) -> Response {
    if !enabled(&config) {
        return not_offered();
    }
    let base = public_base(&config, &headers, trusted);
    let auth_methods = ["none", "client_secret_basic", "client_secret_post"];
    axum::Json(json!({
        "issuer": base,
        "authorization_endpoint": format!("{base}/api/oauth/authorize"),
        "token_endpoint": format!("{base}/api/oauth/token"),
        "registration_endpoint": format!("{base}/api/oauth/register"),
        "revocation_endpoint": format!("{base}/api/oauth/revoke"),
        "response_types_supported": ["code"],
        "response_modes_supported": ["query"],
        "grant_types_supported": ["authorization_code", "refresh_token"],
        "code_challenge_methods_supported": ["S256"],
        "token_endpoint_auth_methods_supported": auth_methods,
        "revocation_endpoint_auth_methods_supported": auth_methods,
        "scopes_supported": app_tokens::MCP_SCOPES,
        "authorization_response_iss_parameter_supported": true,
    }))
    .into_response()
}

// ---------------------------------------------------------------------------
// Registration (RFC 7591)
// ---------------------------------------------------------------------------

/// Whether `host` (of a parsed URL) is the loopback interface.
fn loopback(u: &url::Url) -> bool {
    match u.host() {
        Some(url::Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

/// A redirect URI a client may register: absolute https, or plain http to a
/// loopback address (a native app's local listener); no fragment, no user
/// name or password in it.
pub fn valid_redirect_uri(uri: &str) -> bool {
    if uri.len() > MAX_URI_LEN || uri.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    let Ok(u) = url::Url::parse(uri) else { return false };
    if u.fragment().is_some() || !u.username().is_empty() || u.password().is_some() || u.host_str().is_none_or(str::is_empty) {
        return false;
    }
    match u.scheme() {
        "https" => true,
        "http" => loopback(&u),
        _ => false,
    }
}

/// Whether `given` is the registered `registered`: the same string, or for
/// a loopback http one the same but for the port (RFC 8252 §7.3: a native
/// app gets its port from the system each time).
fn redirect_matches(registered: &str, given: &str) -> bool {
    if registered == given {
        return true;
    }
    let (Ok(r), Ok(g)) = (url::Url::parse(registered), url::Url::parse(given)) else { return false };
    r.scheme() == "http"
        && g.scheme() == "http"
        && loopback(&r)
        && r.host() == g.host()
        && r.path() == g.path()
        && r.query() == g.query()
        && g.fragment().is_none()
        && g.username().is_empty()
        && g.password().is_none()
}

/// A client's name as shown to users: no control characters, at most 100 characters.
fn clean_name(name: &str) -> String {
    let clean: String = name.chars().filter(|c| !c.is_control()).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ");
    clean.chars().take(MAX_CLIENT_NAME).collect()
}

fn registration_error(error: &str, description: &str) -> Response {
    oauth_error(StatusCode::BAD_REQUEST, error, description)
}

/// `POST /api/oauth/register` (RFC 7591): no authentication, limited per address.
pub async fn register(services: AppServices, body: Bytes) -> Response {
    if !enabled(&services.config) {
        return not_offered();
    }
    if body.len() > MAX_REGISTRATION_BODY {
        return registration_error("invalid_client_metadata", "Request too large");
    }
    let Ok(Value::Object(meta)) = serde_json::from_slice::<Value>(&body) else {
        return registration_error("invalid_client_metadata", "The body must be a JSON object");
    };
    let uris: Vec<String> = match meta.get("redirect_uris") {
        Some(Value::Array(a)) if !a.is_empty() && a.len() <= MAX_REDIRECT_URIS => {
            let uris: Vec<String> = a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect();
            if uris.len() != a.len() {
                return registration_error("invalid_redirect_uri", "redirect_uris must be strings");
            }
            uris
        }
        _ => return registration_error("invalid_redirect_uri", "Give 1 to 10 redirect_uris"),
    };
    if let Some(bad) = uris.iter().find(|u| !valid_redirect_uri(u)) {
        let _ = bad;
        return registration_error(
            "invalid_redirect_uri",
            "Redirect URIs must be https, or http to a loopback address (127.0.0.1, [::1], localhost), without a fragment",
        );
    }
    let str_list = |key: &str| -> Option<Result<Vec<String>, ()>> {
        meta.get(key).map(|v| match v {
            Value::Array(a) => a.iter().map(|x| x.as_str().map(str::to_string).ok_or(())).collect(),
            _ => Err(()),
        })
    };
    match str_list("grant_types") {
        None => {}
        Some(Ok(g)) if g.iter().all(|t| t == "authorization_code" || t == "refresh_token") => {}
        Some(_) => return registration_error("invalid_client_metadata", "Only the grant types authorization_code and refresh_token are offered"),
    }
    match str_list("response_types") {
        None => {}
        Some(Ok(r)) if r.iter().all(|t| t == "code") => {}
        Some(_) => return registration_error("invalid_client_metadata", "Only the response type code is offered"),
    }
    // RFC 7591's default is client_secret_basic.
    let method = match meta.get("token_endpoint_auth_method") {
        None => "client_secret_basic",
        Some(Value::String(m)) if matches!(m.as_str(), "none" | "client_secret_basic" | "client_secret_post") => m.as_str(),
        Some(_) => {
            return registration_error("invalid_client_metadata", "token_endpoint_auth_method must be none, client_secret_basic or client_secret_post");
        }
    };
    let name = meta.get("client_name").and_then(Value::as_str).map(clean_name).filter(|n| !n.is_empty()).unwrap_or_else(|| "Unnamed app".into());
    let secret = (method != "none").then(|| random(""));
    let now = chrono::Utc::now().timestamp();
    let client = store::Client {
        client_id: random(CLIENT_PREFIX),
        client_name: name,
        redirect_uris: uris,
        auth_method: method.to_string(),
        secret_sha256: secret.as_deref().map(hash_secret),
        created_at: now,
    };
    let row = client.clone();
    let stored = with_server_db(&services.server_db, move |c| {
        store::prune_clients(c, now)?;
        store::register_client(c, &row, MAX_CLIENTS)
    })
    .await;
    match stored {
        Ok(true) => {}
        Ok(false) => {
            tracing::warn!("OAuth: client registration refused, {MAX_CLIENTS} clients registered");
            return oauth_error(StatusCode::SERVICE_UNAVAILABLE, "temporarily_unavailable", "Too many registered clients; try again later");
        }
        Err(e) => return db_failed(e),
    }
    tracing::info!(client = %client.client_id, "OAuth client registered");
    let mut out = json!({
        "client_id": client.client_id,
        "client_id_issued_at": now,
        "client_name": client.client_name,
        "redirect_uris": client.redirect_uris,
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "token_endpoint_auth_method": method,
    });
    if let Some(secret) = secret {
        out["client_secret"] = json!(secret);
        out["client_secret_expires_at"] = json!(0);
    }
    no_store((StatusCode::CREATED, axum::Json(out)).into_response())
}

// ---------------------------------------------------------------------------
// Authorization
// ---------------------------------------------------------------------------

/// A checked authorization request.
pub struct AuthRequest {
    pub client: store::Client,
    /// Where the answer goes.
    pub redirect_uri: String,
    /// Whether the request named it (the token request must then too).
    pub redirect_given: bool,
    /// The MCP scopes asked for, in canonical order; every one when the
    /// request named none (or only scopes Rave does not have).
    pub offered: Vec<&'static str>,
    pub state: Option<String>,
    pub code_challenge: String,
    pub resource: String,
}

/// The parameters of a query, refusing one given twice (RFC 6749 §3.1).
fn params(raw: &str) -> Result<std::collections::HashMap<String, String>, String> {
    let mut map = std::collections::HashMap::new();
    for (k, v) in url::form_urlencoded::parse(raw.as_bytes()) {
        if map.insert(k.to_string(), v.to_string()).is_some() {
            return Err(format!("The parameter {} is given more than once", cut(&k, 40)));
        }
    }
    Ok(map)
}

fn cut(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

/// A PKCE S256 code challenge: 43 characters of base64url (a SHA-256).
fn valid_challenge(c: &str) -> bool {
    c.len() == 43 && c.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Check an authorization request (the query of `/api/oauth/authorize`).
/// Every refusal is shown to the user, never sent to the redirect URI.
pub async fn parse_request(server_db: &Arc<crate::db::server::ServerDb>, raw: &str, mcp: &str) -> Result<AuthRequest, String> {
    if raw.len() > 8 * 1024 {
        return Err("The request is too long".into());
    }
    let mut p = params(raw)?;
    let client_id = p.remove("client_id").filter(|c| !c.is_empty() && c.len() <= 128).ok_or("The request names no client (client_id)")?;
    let id = client_id.clone();
    let client = with_server_db(server_db, move |c| store::find_client(c, &id))
        .await
        .map_err(|e| {
            tracing::warn!(error = %e, "OAuth: database error");
            "Database error".to_string()
        })?
        .ok_or("This app is not registered with this Rave server (unknown client_id); remove it and add it again")?;
    let given = p.remove("redirect_uri");
    let redirect_uri = match &given {
        Some(r) => client.redirect_uris.iter().any(|reg| redirect_matches(reg, r)).then(|| r.clone()),
        None if client.redirect_uris.len() == 1 => client.redirect_uris.first().cloned(),
        None => None,
    }
    .ok_or("The redirect_uri is not one the app registered")?;
    // From here on the redirect URI is known; refusals are still shown here,
    // not sent there (see the module comment).
    if p.remove("response_type").as_deref() != Some("code") {
        return Err("Only response_type=code is offered".into());
    }
    if p.remove("code_challenge_method").as_deref() != Some("S256") {
        return Err("PKCE with code_challenge_method=S256 is required".into());
    }
    let code_challenge = p.remove("code_challenge").filter(|c| valid_challenge(c)).ok_or("A PKCE code_challenge (S256) is required")?;
    let state = p.remove("state");
    if state.as_ref().is_some_and(|s| s.len() > MAX_STATE_LEN) {
        return Err("The state is too long".into());
    }
    let resource = match p.remove("resource") {
        Some(r) if same_resource(&r, mcp) => r,
        Some(_) => return Err("The resource is not this server's MCP endpoint".into()),
        None => mcp.to_string(),
    };
    let asked: Vec<String> = p.remove("scope").map(|s| s.split_whitespace().take(64).map(str::to_string).collect()).unwrap_or_default();
    let mut offered: Vec<&'static str> = app_tokens::MCP_SCOPES.iter().copied().filter(|s| asked.iter().any(|a| a == s)).collect();
    if offered.is_empty() {
        offered = app_tokens::MCP_SCOPES.to_vec();
    }
    Ok(AuthRequest { client, redirect_uri, redirect_given: given.is_some(), offered, state, code_challenge, resource })
}

/// The MCP scopes the user may grant: chat's only where they have chat.
async fn offered_for(user_hash: &str, offered: &[&'static str]) -> Vec<&'static str> {
    #[cfg(feature = "matrix")]
    {
        if offered.iter().any(|s| s.starts_with("chat.")) && !crate::routes::chat::chat_available(user_hash).await {
            return offered.iter().copied().filter(|s| !s.starts_with("chat.")).collect();
        }
    }
    let _ = user_hash;
    offered.to_vec()
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

/// A refused authorization request, as a page (never a redirect).
fn error_page(message: &str) -> Response {
    let html = format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width\">\
         <title>Rave</title></head><body style=\"font-family:sans-serif;max-width:32rem;margin:3rem auto;padding:0 1rem\">\
         <h1 style=\"font-size:1.25rem\">This app cannot connect to Rave</h1><p>{}</p></body></html>",
        escape(message)
    );
    let mut resp = (StatusCode::BAD_REQUEST, axum::response::Html(html)).into_response();
    frame_and_cache_headers(resp.headers_mut());
    resp.headers_mut()
        .insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static("default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'none'"));
    resp
}

fn frame_and_cache_headers(h: &mut HeaderMap) {
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
}

/// `GET /api/oauth/authorize` (the authorization endpoint): check the
/// request, then send the browser to the web app, which asks the user
/// (signing in first if need be).
pub async fn authorize(
    headers: HeaderMap,
    FromTrustedProxy(trusted): FromTrustedProxy,
    services: AppServices,
    RawQuery(raw): RawQuery,
) -> Response {
    if !enabled(&services.config) {
        return error_page("Connecting apps with OAuth is turned off on this Rave server.");
    }
    let raw = raw.unwrap_or_default();
    let mcp = mcp_url(&public_base(&services.config, &headers, trusted));
    if let Err(message) = parse_request(&services.server_db, &raw, &mcp).await {
        return error_page(&message);
    }
    let base = services.config.base_path.as_deref().unwrap_or("").trim_end_matches('/');
    let target: String = url::form_urlencoded::Serializer::new(String::new()).append_pair("authorize", &raw).finish();
    let mut resp = (StatusCode::SEE_OTHER, [(header::LOCATION, format!("{base}/mail?{target}"))]).into_response();
    frame_and_cache_headers(resp.headers_mut());
    resp
}

#[derive(Deserialize)]
pub struct ConsentQuery {
    /// The query of the authorization request, as the web app got it.
    request: String,
}

fn consent_refused(message: String) -> AppError {
    AppError::BadRequest(message).with_code(codes::OAUTH_REQUEST_INVALID)
}

fn host_of(uri: &str) -> String {
    url::Url::parse(uri).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default()
}

/// `GET /api/oauth/consent?request=…` (session): what the consent dialog shows.
pub async fn consent_info(
    Extension(session): Extension<SessionState>,
    headers: HeaderMap,
    FromTrustedProxy(trusted): FromTrustedProxy,
    services: AppServices,
    Query(q): Query<ConsentQuery>,
) -> Result<Response, AppError> {
    if !enabled(&services.config) {
        return Err(AppError::NotFound("OAuth for AI agents is turned off on this server".into()).with_code(codes::OAUTH_DISABLED));
    }
    let mcp = mcp_url(&public_base(&services.config, &headers, trusted));
    let req = parse_request(&services.server_db, &q.request, &mcp).await.map_err(consent_refused)?;
    let offered = offered_for(&session.user_hash, &req.offered).await;
    let (user_hash, client_id) = (session.user_hash.clone(), req.client.client_id.clone());
    let reconnect = with_server_db(&services.server_db, move |c| store::has_grant(c, &user_hash, &client_id))
        .await
        .map_err(AppError::InternalError)?;
    let scopes: Vec<Value> = offered.iter().map(|s| json!({ "scope": s, "checked": DEFAULT_SCOPES.contains(s) })).collect();
    let mut resp = axum::Json(json!({
        "client_name": req.client.client_name,
        "client_id": req.client.client_id,
        "redirect_uri": req.redirect_uri,
        "redirect_host": host_of(&req.redirect_uri),
        "account": session.email,
        "scopes": scopes,
        "reconnect": reconnect,
    }))
    .into_response();
    frame_and_cache_headers(resp.headers_mut());
    Ok(resp)
}

#[derive(Deserialize)]
pub struct ConsentBody {
    request: String,
    approve: bool,
    #[serde(default)]
    scopes: Vec<String>,
}

/// The authorization answer's address: the redirect URI with `params` and `iss` added.
fn answer_url(redirect_uri: &str, params: &[(&str, &str)], issuer: &str, state: Option<&str>) -> Result<String, AppError> {
    let mut u = url::Url::parse(redirect_uri).map_err(|_| AppError::InternalError("Bad redirect URI".into()))?;
    {
        let mut q = u.query_pairs_mut();
        for (k, v) in params {
            q.append_pair(k, v);
        }
        if let Some(s) = state {
            q.append_pair("state", s);
        }
        q.append_pair("iss", issuer);
    }
    Ok(u.into())
}

/// `POST /api/oauth/consent` `{request, approve, scopes}` (session + CSRF):
/// the user's answer. Allow makes a single-use code for the scopes picked;
/// either way the answer is the address the web app sends the browser to.
pub async fn consent(
    Extension(session): Extension<SessionState>,
    headers: HeaderMap,
    FromTrustedProxy(trusted): FromTrustedProxy,
    services: AppServices,
    axum::Json(body): axum::Json<ConsentBody>,
) -> Result<Response, AppError> {
    if !enabled(&services.config) {
        return Err(AppError::NotFound("OAuth for AI agents is turned off on this server".into()).with_code(codes::OAUTH_DISABLED));
    }
    let issuer = public_base(&services.config, &headers, trusted);
    let req = parse_request(&services.server_db, &body.request, &mcp_url(&issuer)).await.map_err(consent_refused)?;
    let reply = |redirect: String| {
        let mut resp = axum::Json(json!({ "redirect": redirect })).into_response();
        frame_and_cache_headers(resp.headers_mut());
        resp
    };
    if !body.approve {
        tracing::info!(client = %req.client.client_id, "OAuth: the user denied an app");
        let url = answer_url(&req.redirect_uri, &[("error", "access_denied")], &issuer, req.state.as_deref())?;
        return Ok(reply(url));
    }
    let offered = offered_for(&session.user_hash, &req.offered).await;
    if let Some(bad) = body.scopes.iter().find(|s| !offered.contains(&s.as_str())) {
        return Err(consent_refused(format!("The app did not ask for {}", cut(bad, 40))));
    }
    let scope = app_tokens::mcp_scope_list(&body.scopes).map_err(AppError::BadRequest)?;
    let code = random(CODE_PREFIX);
    let now = chrono::Utc::now().timestamp();
    let row = store::Code {
        client_id: req.client.client_id.clone(),
        user_hash: session.user_hash.clone(),
        login: session.email.clone(),
        scope,
        redirect_uri: req.redirect_given.then(|| req.redirect_uri.clone()),
        code_challenge: req.code_challenge.clone(),
        resource: req.resource.clone(),
        expires_at: now + CODE_TTL,
    };
    let (hash, user_hash, client_id) = (hash_secret(&code), session.user_hash.clone(), req.client.client_id.clone());
    let made = with_server_db(&services.server_db, move |c| {
        // A connection takes a token's place: refuse here rather than at the
        // exchange, where the user would not see why.
        if store::tokens_without(c, &user_hash, &client_id)? >= i64::from(app_tokens::MAX_PER_USER) {
            return Ok(false);
        }
        store::create_code(c, &hash, &row, now)?;
        store::touch_client(c, &row.client_id, now)?;
        Ok(true)
    })
    .await
    .map_err(AppError::InternalError)?;
    if !made {
        return Err(AppError::BadRequest(format!("At most {} app tokens; revoke one first", app_tokens::MAX_PER_USER)).with_code(codes::TOKEN_LIMIT));
    }
    tracing::info!(client = %req.client.client_id, "OAuth: the user allowed an app");
    let url = answer_url(&req.redirect_uri, &[("code", &code)], &issuer, req.state.as_deref())?;
    Ok(reply(url))
}

// ---------------------------------------------------------------------------
// Token and revocation endpoints
// ---------------------------------------------------------------------------

/// A form body's parameters (each at most once).
fn form(body: &Bytes) -> Result<std::collections::HashMap<String, String>, Response> {
    if body.len() > MAX_FORM_BODY {
        return Err(oauth_error(StatusCode::BAD_REQUEST, "invalid_request", "Request too large"));
    }
    let raw = std::str::from_utf8(body).map_err(|_| oauth_error(StatusCode::BAD_REQUEST, "invalid_request", "The body is not UTF-8"))?;
    params(raw).map_err(|m| oauth_error(StatusCode::BAD_REQUEST, "invalid_request", &m))
}

fn invalid_client(basic: bool) -> Response {
    let mut resp = oauth_error(StatusCode::UNAUTHORIZED, "invalid_client", "Client authentication failed");
    if basic {
        resp.headers_mut().insert(header::WWW_AUTHENTICATE, HeaderValue::from_static(r#"Basic realm="rave""#));
    }
    resp
}

/// The client of a token or revocation request, authenticated: HTTP Basic
/// (`client_secret_basic`), `client_secret` in the body, or none for a
/// public client.
async fn authenticate(services: &AppServices, headers: &HeaderMap, p: &std::collections::HashMap<String, String>) -> Result<store::Client, Response> {
    let basic = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Basic "))
        .map(|b| -> Result<(String, String), Response> {
            let decoded = STANDARD.decode(b.trim()).ok().and_then(|d| String::from_utf8(d).ok()).ok_or_else(|| invalid_client(true))?;
            let (id, secret) = decoded.split_once(':').ok_or_else(|| invalid_client(true))?;
            let dec = |s: &str| url::form_urlencoded::parse(format!("x={s}").as_bytes()).next().map(|(_, v)| v.to_string()).unwrap_or_default();
            Ok((dec(id), dec(secret)))
        })
        .transpose()?;
    let body_id = p.get("client_id").cloned();
    let (client_id, secret, is_basic) = match basic {
        Some((id, secret)) => {
            if body_id.as_ref().is_some_and(|b| *b != id) || p.contains_key("client_secret") {
                return Err(oauth_error(StatusCode::BAD_REQUEST, "invalid_request", "Authenticate the client one way only"));
            }
            (id, Some(secret), true)
        }
        None => (body_id.ok_or_else(|| invalid_client(false))?, p.get("client_secret").cloned(), false),
    };
    if client_id.is_empty() || client_id.len() > 128 {
        return Err(invalid_client(is_basic));
    }
    let id = client_id.clone();
    let client = with_server_db(&services.server_db, move |c| store::find_client(c, &id)).await.map_err(db_failed)?;
    let Some(client) = client else { return Err(invalid_client(is_basic)) };
    if let Some(stored) = &client.secret_sha256 {
        let ok = secret.as_deref().is_some_and(|s| same_hash(&hash_secret(s), stored));
        if !ok {
            tracing::debug!(client = %client.client_id, "OAuth: client secret refused");
            return Err(invalid_client(is_basic));
        }
    }
    Ok(client)
}

/// Whether a PKCE code verifier matches its S256 challenge.
pub fn pkce_matches(verifier: &str, challenge: &str) -> bool {
    let well_formed = (43..=128).contains(&verifier.len())
        && verifier.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~'));
    well_formed && same_hash(&URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes())), challenge)
}

fn invalid_grant(description: &str) -> Response {
    oauth_error(StatusCode::BAD_REQUEST, "invalid_grant", description)
}

/// Whether the user behind a connection may still be read (as a bearer
/// token checks it): not shut down, disabled, or due a new password.
fn user_open(services: &AppServices, user_hash: &str, login: &str) -> bool {
    let pool = &services.db_pool_manager;
    !(pool.gate().is_closed(user_hash) || pool.flags().is_disabled(login) || pool.flags().must_change(login)) && pool.has_user_db(user_hash)
}

/// Revoke a connection whose code or refresh token was presented twice.
async fn revoke_on_replay(services: &AppServices, state: &AppTokenState, grant: Option<String>, what: &str) {
    let Some(grant) = grant else { return };
    let id = grant.clone();
    match with_server_db(&services.server_db, move |c| store::revoke_grant(c, &id)).await {
        Ok(_) => {
            state.announce_revoked(&grant);
            tracing::warn!(token = %grant, "OAuth: a used {what} was presented again; the connection is revoked");
        }
        Err(e) => tracing::warn!(error = %e, "OAuth: could not revoke a connection"),
    }
}

fn token_answer(access: &str, refresh: &str, scope: &str) -> Response {
    no_store(
        axum::Json(json!({
            "access_token": access,
            "token_type": "Bearer",
            "expires_in": ACCESS_TTL,
            "refresh_token": refresh,
            "scope": scope,
        }))
        .into_response(),
    )
}

/// `POST /api/oauth/token` (form): `authorization_code` and `refresh_token`.
pub async fn token(
    headers: HeaderMap,
    Extension(state): Extension<Arc<AppTokenState>>,
    services: AppServices,
    body: Bytes,
) -> Response {
    if !enabled(&services.config) {
        return not_offered();
    }
    let p = match form(&body) {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let client = match authenticate(&services, &headers, &p).await {
        Ok(c) => c,
        Err(resp) => return resp,
    };
    match p.get("grant_type").map(String::as_str) {
        Some("authorization_code") => exchange_code(&services, &state, &client, &p).await,
        Some("refresh_token") => refresh(&services, &state, &client, &p).await,
        Some(_) => oauth_error(StatusCode::BAD_REQUEST, "unsupported_grant_type", "Only authorization_code and refresh_token"),
        None => oauth_error(StatusCode::BAD_REQUEST, "invalid_request", "grant_type is missing"),
    }
}

async fn exchange_code(
    services: &AppServices,
    state: &AppTokenState,
    client: &store::Client,
    p: &std::collections::HashMap<String, String>,
) -> Response {
    let Some(code) = p.get("code").filter(|c| c.len() <= 256) else {
        return oauth_error(StatusCode::BAD_REQUEST, "invalid_request", "code is missing");
    };
    let now = chrono::Utc::now().timestamp();
    let hash = hash_secret(code);
    let taken = match with_server_db(&services.server_db, move |c| store::take_code(c, &hash, now)).await {
        Ok(t) => t,
        Err(e) => return db_failed(e),
    };
    let code_row = match taken {
        store::TakenCode::Fresh(row) => row,
        store::TakenCode::Replayed(grant) => {
            revoke_on_replay(services, state, grant, "authorization code").await;
            return invalid_grant("The code was used already");
        }
        store::TakenCode::Unknown => return invalid_grant("Unknown code"),
    };
    // The code is used up from here, whatever the outcome.
    if code_row.client_id != client.client_id {
        return invalid_grant("The code is another client's");
    }
    if code_row.expires_at <= now {
        return invalid_grant("The code expired");
    }
    let redirect_ok = match (&code_row.redirect_uri, p.get("redirect_uri")) {
        (Some(r), Some(given)) => r == given,
        (Some(_), None) => false,
        (None, Some(given)) => client.redirect_uris.iter().any(|reg| redirect_matches(reg, given)),
        (None, None) => true,
    };
    if !redirect_ok {
        return invalid_grant("The redirect_uri is not the one of the authorization request");
    }
    let Some(verifier) = p.get("code_verifier") else {
        return invalid_grant("code_verifier is missing (PKCE)");
    };
    if !pkce_matches(verifier, &code_row.code_challenge) {
        return invalid_grant("The code_verifier does not match the code_challenge");
    }
    if p.get("resource").is_some_and(|r| !same_resource(r, &code_row.resource)) {
        return oauth_error(StatusCode::BAD_REQUEST, "invalid_target", "The resource is not the one the code is for");
    }
    if !user_open(services, &code_row.user_hash, &code_row.login) {
        return invalid_grant("The user can no longer be signed in to");
    }
    let (access, refresh) = (random(ACCESS_PREFIX), random(REFRESH_PREFIX));
    let grant_id = app_tokens::mint().id;
    let name: String = client.client_name.chars().take(64).collect();
    let (gid, access_hash, refresh_hash, code_hash, client_id) =
        (grant_id.clone(), hash_secret(&access), hash_secret(&refresh), hash_secret(code), client.client_id.clone());
    let row = code_row.clone();
    let outcome = with_server_db(&services.server_db, move |c| {
        let g = store::NewGrant {
            grant_id: &gid,
            user_hash: &row.user_hash,
            login: &row.login,
            name: &name,
            scope: &row.scope,
            client_id: &client_id,
            resource: &row.resource,
            code_sha256: &code_hash,
            access_sha256: &access_hash,
            access_expires_at: now + ACCESS_TTL,
            refresh_sha256: &refresh_hash,
            refresh_expires_at: now + REFRESH_TTL,
            now,
        };
        let outcome = store::create_grant(c, &g, app_tokens::MAX_PER_USER)?;
        store::touch_client(c, &client_id, now)?;
        Ok(outcome)
    })
    .await;
    match outcome {
        Ok(store::GrantOutcome::Created(replaced)) => {
            for old in replaced {
                state.announce_revoked(&old);
            }
            tracing::info!(token = %grant_id, client = %client.client_id, "OAuth: app connected");
            token_answer(&access, &refresh, &code_row.scope)
        }
        Ok(store::GrantOutcome::AtLimit) => invalid_grant("The user has as many app tokens as allowed"),
        Err(e) => db_failed(e),
    }
}

async fn refresh(
    services: &AppServices,
    state: &AppTokenState,
    client: &store::Client,
    p: &std::collections::HashMap<String, String>,
) -> Response {
    let Some(presented) = p.get("refresh_token").filter(|t| t.len() <= 256) else {
        return oauth_error(StatusCode::BAD_REQUEST, "invalid_request", "refresh_token is missing");
    };
    let now = chrono::Utc::now().timestamp();
    let (hash, client_id) = (hash_secret(presented), client.client_id.clone());
    let taken = match with_server_db(&services.server_db, move |c| store::take_refresh(c, &hash, &client_id, now)).await {
        Ok(t) => t,
        Err(e) => return db_failed(e),
    };
    let (grant, resource) = match taken {
        store::TakenRefresh::Fresh { grant, resource } => (grant, resource),
        store::TakenRefresh::Reused(g) => {
            revoke_on_replay(services, state, Some(g), "refresh token").await;
            return invalid_grant("The refresh token was used already; connect the app again");
        }
        store::TakenRefresh::Invalid => return invalid_grant("Unknown or expired refresh token"),
    };
    if !user_open(services, &grant.user_hash, &grant.login) {
        return invalid_grant("The user can no longer be signed in to");
    }
    if app_tokens::idle_expired(&grant.scope, grant.created_at, grant.last_used_at, now) {
        return invalid_grant("The connection expired after 90 days without use; connect the app again");
    }
    if p.get("resource").is_some_and(|r| !same_resource(r, &resource)) {
        return oauth_error(StatusCode::BAD_REQUEST, "invalid_target", "The resource is not the one the connection is for");
    }
    if let Some(asked) = p.get("scope")
        && asked.split_whitespace().any(|s| !app_tokens::has_scope(&grant.scope, s))
    {
        return oauth_error(StatusCode::BAD_REQUEST, "invalid_scope", "More scopes than the user granted");
    }
    let (access, next) = (random(ACCESS_PREFIX), random(REFRESH_PREFIX));
    let (gid, cid, res, ah, rh) = (grant.id.clone(), client.client_id.clone(), resource.clone(), hash_secret(&access), hash_secret(&next));
    let stored = with_server_db(&services.server_db, move |c| {
        store::rotate(c, &gid, &cid, &res, (&ah, now + ACCESS_TTL), (&rh, now + REFRESH_TTL), now)?;
        store::touch_client(c, &cid, now)
    })
    .await;
    if let Err(e) = stored {
        return db_failed(e);
    }
    token_answer(&access, &next, &grant.scope)
}

/// `POST /api/oauth/revoke` (RFC 7009, form `token`): a refresh token
/// revokes its whole connection, an access token only itself. 200 whether
/// or not the token was known.
pub async fn revoke(
    headers: HeaderMap,
    Extension(state): Extension<Arc<AppTokenState>>,
    services: AppServices,
    body: Bytes,
) -> Response {
    if !enabled(&services.config) {
        return not_offered();
    }
    let p = match form(&body) {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let client = match authenticate(&services, &headers, &p).await {
        Ok(c) => c,
        Err(resp) => return resp,
    };
    let Some(token) = p.get("token").filter(|t| !t.is_empty() && t.len() <= 256) else {
        return oauth_error(StatusCode::BAD_REQUEST, "invalid_request", "token is missing");
    };
    let (hash, client_id) = (hash_secret(token), client.client_id.clone());
    match with_server_db(&services.server_db, move |c| store::revoke_token(c, &hash, &client_id)).await {
        Ok(store::Revoked::Grant(grant)) => {
            state.announce_revoked(&grant);
            tracing::info!(token = %grant, "OAuth: the app disconnected");
        }
        Ok(_) => {}
        Err(e) => return db_failed(e),
    }
    no_store(StatusCode::OK.into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirect_uris_are_https_or_loopback_http() {
        for good in [
            "https://claude.ai/api/mcp/auth_callback",
            "http://127.0.0.1:33418/callback",
            "http://localhost:8080/cb",
            "http://[::1]:5000/cb",
            "https://client.example.com/cb?x=1",
        ] {
            assert!(valid_redirect_uri(good), "{good}");
        }
        for bad in [
            "http://client.example.com/cb",
            "https://client.example.com/cb#frag",
            "https://user:pw@client.example.com/cb",
            "javascript:alert(1)",
            "data:text/html,hi",
            "com.example.app:/cb",
            "/relative",
            "http://127.0.0.1.evil.example/cb",
            "http://localhost.evil.example/cb",
            "https://client.example.com/c b",
            "",
        ] {
            assert!(!valid_redirect_uri(bad), "{bad}");
        }
    }

    #[test]
    fn loopback_redirects_may_change_port_only() {
        assert!(redirect_matches("http://127.0.0.1:1000/cb", "http://127.0.0.1:2000/cb"));
        assert!(!redirect_matches("http://127.0.0.1:1000/cb", "http://127.0.0.1:2000/other"));
        assert!(!redirect_matches("http://127.0.0.1:1000/cb", "http://localhost:2000/cb"));
        assert!(!redirect_matches("https://a.example.com/cb", "https://a.example.com:8443/cb"), "only loopback http");
        assert!(!redirect_matches("https://a.example.com/cb", "https://a.example.com/cb/"));
        assert!(redirect_matches("https://a.example.com/cb", "https://a.example.com/cb"));
    }

    #[test]
    fn resources_compare_in_canonical_form() {
        let mcp = "https://mail.example.com/api/mcp";
        assert!(same_resource("https://MAIL.example.com:443/api/mcp/", mcp));
        assert!(!same_resource("https://mail.example.com/api/mcp?x=1", mcp));
        assert!(!same_resource("https://evil.example/api/mcp", mcp));
        assert!(!same_resource("http://mail.example.com/api/mcp", mcp));
        assert!(!same_resource("https://mail.example.com/api", mcp));
    }

    #[test]
    fn pkce_is_s256_only() {
        // RFC 7636 appendix B.
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let challenge = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
        assert!(pkce_matches(verifier, challenge));
        assert!(!pkce_matches(challenge, challenge), "plain is not accepted");
        assert!(!pkce_matches("short", challenge));
        assert!(valid_challenge(challenge) && !valid_challenge("plain-challenge"));
    }

    #[test]
    fn repeated_parameters_are_refused() {
        assert!(params("a=1&b=2").is_ok());
        assert!(params("a=1&a=2").is_err());
    }

    #[test]
    fn client_names_are_cleaned() {
        assert_eq!(clean_name("  Claude\u{0}\n  app "), "Claude app");
        assert_eq!(clean_name(&"x".repeat(300)).chars().count(), MAX_CLIENT_NAME);
    }

    #[test]
    fn the_public_base_comes_from_the_configured_origin_or_the_request() {
        let mut h = HeaderMap::new();
        h.insert(header::HOST, HeaderValue::from_static("Mail.Example.com"));
        assert_eq!(base_from(None, None, &h, false), "http://mail.example.com");
        h.insert("x-forwarded-proto", HeaderValue::from_static("https"));
        h.insert("x-forwarded-host", HeaderValue::from_static("other.example"));
        assert_eq!(base_from(None, None, &h, false), "https://mail.example.com", "X-Forwarded-Host only from a trusted proxy");
        assert_eq!(base_from(None, None, &h, true), "https://other.example");
        assert_eq!(base_from(Some("https://rave.example.com/"), Some("/rave/"), &h, true), "https://rave.example.com/rave");
        let mut bad = HeaderMap::new();
        bad.insert(header::HOST, HeaderValue::from_static("evil.example/x?"));
        assert_eq!(base_from(None, None, &bad, false), "http://localhost", "not a host name");
    }
}
