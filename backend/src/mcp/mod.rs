//! The MCP (Model Context Protocol) server: AI agents (Claude Desktop, Claude
//! Code, local models) help a user with their mail and calendar through
//! `POST /api/mcp`, with an app token that has MCP scopes (docs/mcp.md).
//!
//! - Streamable HTTP, stateless: every POST carries one JSON-RPC message and
//!   its bearer token; the answer is one JSON response (202 for
//!   notifications). `GET`/`DELETE` are 405: no server-initiated stream.
//!   Methods: `initialize`, `ping`, `tools/list`, `tools/call` and
//!   notifications. Implemented here rather than with the `rmcp` SDK, whose
//!   Host allow list, macros and fast-moving protocol default did not fit
//!   Rave's own auth, audit and rate limits (see docs/mcp.md).
//! - Auth: an app token (`crate::auth::app_tokens`) with at least one MCP
//!   scope. Badge tokens (`unread:read`) are refused. `tools/list` shows the
//!   tools the token's scopes allow; calling another is a tool error.
//! - The tools run the web app's own route handlers (`tools.rs`) as a
//!   session made for the request: the token's login with the password the
//!   background watch keeps (`BackgroundWatch::creds`), and only when that
//!   login is for the configured mail server. Without one, tools that need
//!   the mail server say so; index and calendar tools still work. When the
//!   mail server rejected the kept login, every tool is refused until the
//!   user signs in to Rave again ([`suspend_user`]).
//! - Every tool call is written to the user's audit log (`db::mcp_audit`),
//!   limited per token (calls per minute, taken before anything else; sends
//!   per hour; requests in flight), and mail content in results and in
//!   handler errors is wrapped as untrusted data.
//! - Off with `MCP_ENABLED=false` (404) and always in DEMO_MODE (403).
//! - Clients may also sign in with OAuth 2.1 ([`oauth`]): the user approves
//!   them in the web app, and the connection is an app token like the
//!   others. A 401 then names where to sign in (`resource_metadata`).

pub mod free_time;
pub mod reply_identity;
pub mod oauth;
mod tools;

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Extension;
use axum::body::Bytes;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use rand::RngCore;
use serde_json::{Value, json};

use crate::auth::app_tokens::{self, AppTokenState, BearerRefusal, VerifiedToken};
use crate::auth::session::SessionState;
use crate::imap::client::ImapCredentials;
use crate::routes::auth::json_error;
use crate::routes::{AppServices, ClientIp, FromTrustedProxy};

/// The protocol version answered unless the client asks for another one we know.
pub const PROTOCOL_VERSION: &str = "2025-06-18";
/// Versions whose subset used here (tools, no sessions) is the same.
const SUPPORTED_VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26"];
/// Largest request body.
const MAX_BODY: usize = 1024 * 1024;

/// Where the mail login of a user comes from (the background watch; tests
/// give their own).
pub type CredsSource = Arc<dyn Fn(&str) -> Option<ImapCredentials> + Send + Sync>;

/// Per-token limits.
#[derive(Debug, Clone, Copy)]
pub struct McpLimits {
    pub calls_per_minute: usize,
    /// Sends: `send_draft`, invitation answers that go by mail, and event
    /// changes whose guests a calendar mails (Google, Outlook, CalDAV).
    pub sends_per_hour: usize,
    /// Requests of one token being handled at the same time.
    pub concurrent: usize,
    /// Chat messages sent (and direct chats opened) per minute.
    #[cfg(feature = "matrix")]
    pub chat_sends_per_minute: usize,
    /// The same per day.
    #[cfg(feature = "matrix")]
    pub chat_sends_per_day: usize,
}

impl Default for McpLimits {
    fn default() -> Self {
        Self {
            calls_per_minute: 60,
            sends_per_hour: 10,
            concurrent: 4,
            #[cfg(feature = "matrix")]
            chat_sends_per_minute: 10,
            #[cfg(feature = "matrix")]
            chat_sends_per_day: 100,
        }
    }
}

/// The window of the call limit.
const CALL_WINDOW: Duration = Duration::from_secs(60);
/// The window of the send limit.
const SEND_WINDOW: Duration = Duration::from_secs(3600);
/// The window of the daily chat send limit.
#[cfg(feature = "matrix")]
const DAY_WINDOW: Duration = Duration::from_secs(24 * 3600);

/// Shared by the MCP routes (an `Extension`, in `AppServices`).
pub struct McpState {
    creds: CredsSource,
    pub limits: McpLimits,
    windows: Mutex<HashMap<(String, &'static str), VecDeque<Instant>>>,
    /// When a token's last "limited" audit row was written: one per window.
    limited_logged: Mutex<HashMap<String, Instant>>,
    /// Requests of each token in flight.
    in_flight: Mutex<HashMap<String, usize>>,
}

/// A request in flight for a token (see [`McpState::enter`]).
pub struct InFlight {
    state: Arc<McpState>,
    token: String,
}

impl Drop for InFlight {
    fn drop(&mut self) {
        let mut map = self.state.in_flight.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = map.get_mut(&self.token) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                map.remove(&self.token);
            }
        }
    }
}

impl Default for McpState {
    fn default() -> Self {
        Self::new(Arc::new(|user_hash: &str| crate::realtime::background::global().and_then(|w| w.creds(user_hash))))
    }
}

impl McpState {
    pub fn new(creds: CredsSource) -> Self {
        Self {
            creds,
            limits: McpLimits::default(),
            windows: Mutex::new(HashMap::new()),
            limited_logged: Mutex::new(HashMap::new()),
            in_flight: Mutex::new(HashMap::new()),
        }
    }

    /// Start a request for `token`: None when `limits.concurrent` of its
    /// requests are being handled already. The slot is freed when the guard
    /// is dropped.
    pub fn enter(self: &Arc<Self>, token: &str) -> Option<InFlight> {
        let mut map = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
        let n = map.entry(token.to_string()).or_insert(0);
        if *n >= self.limits.concurrent.max(1) {
            return None;
        }
        *n += 1;
        Some(InFlight { state: Arc::clone(self), token: token.to_string() })
    }

    /// Whether a rate-limited call of `token` gets an audit row: the first
    /// one in each call window, so a flood writes one row a minute.
    fn log_limited(&self, token: &str) -> bool {
        let now = Instant::now();
        let mut map = self.limited_logged.lock().unwrap_or_else(|e| e.into_inner());
        if map.len() > 10_000 {
            map.retain(|_, t| now.duration_since(*t) < CALL_WINDOW);
        }
        match map.get(token) {
            Some(t) if now.duration_since(*t) < CALL_WINDOW => false,
            _ => {
                map.insert(token.to_string(), now);
                true
            }
        }
    }

    /// Count a send of `token` (`send_draft`, an invitation answered by mail,
    /// an event change a calendar mails to its guests).
    pub(crate) fn take_send(&self, token: &str) -> Result<(), String> {
        self.take(token, "send", self.limits.sends_per_hour, SEND_WINDOW)
            .map_err(|wait| format!("Send limit for this token reached; try again in {} s.", wait.as_secs().max(1)))
    }

    /// Count a chat message sent by `token` (`chat_send_message`,
    /// `chat_open_direct`) against both the minute and the day limit; a
    /// refused send counts against neither.
    #[cfg(feature = "matrix")]
    pub(crate) fn take_chat_send(&self, token: &str) -> Result<(), String> {
        let limits = [
            ("chat_minute", self.limits.chat_sends_per_minute, CALL_WINDOW),
            ("chat_day", self.limits.chat_sends_per_day, DAY_WINDOW),
        ];
        self.take_all(token, &limits).map_err(|wait| {
            format!("Chat send limit for this token reached; try again in {} s.", wait.as_secs().max(1))
        })
    }

    #[cfg(test)]
    pub fn with_limits(mut self, limits: McpLimits) -> Self {
        self.limits = limits;
        self
    }

    /// Count a use of `bucket` by a token: Err(wait) when `max` uses fall
    /// within `window` already (sliding window).
    fn take(&self, token: &str, bucket: &'static str, max: usize, window: Duration) -> Result<(), Duration> {
        self.take_all(token, &[(bucket, max, window)])
    }

    /// Count a use against several buckets at once: Err(longest wait) when
    /// any of them is full, and then none is counted.
    fn take_all(&self, token: &str, limits: &[(&'static str, usize, Duration)]) -> Result<(), Duration> {
        let now = Instant::now();
        let mut map = self.windows.lock().unwrap();
        if map.len() > 10_000 {
            let longest = limits.iter().map(|l| l.2).max().unwrap_or_default().max(Duration::from_secs(3600));
            map.retain(|_, q| q.back().is_some_and(|t| now.duration_since(*t) < longest));
        }
        let mut wait = None;
        for &(bucket, max, window) in limits {
            let q = map.entry((token.to_string(), bucket)).or_default();
            while q.front().is_some_and(|t| now.duration_since(*t) >= window) {
                q.pop_front();
            }
            if q.len() >= max {
                let w = q.front().map_or(window, |oldest| window.saturating_sub(now.duration_since(*oldest)));
                wait = Some(wait.map_or(w, |x: Duration| x.max(w)));
            }
        }
        if let Some(w) = wait {
            return Err(w);
        }
        for &(bucket, _, _) in limits {
            map.entry((token.to_string(), bucket)).or_default().push_back(now);
        }
        Ok(())
    }
}

fn unauthorized(scope_error: bool, metadata: Option<&str>) -> Response {
    let (status, code, msg) = if scope_error {
        (StatusCode::FORBIDDEN, "INSUFFICIENT_SCOPE", "This token is not an MCP token; create one under Settings → AI agents")
    } else {
        (StatusCode::UNAUTHORIZED, "UNAUTHORIZED", "Invalid or revoked token")
    };
    let www = if scope_error { r#"Bearer realm="rave", error="insufficient_scope""# } else { r#"Bearer realm="rave""# };
    let mut resp = json_error(status, code, msg);
    insert_www_authenticate(&mut resp, www, metadata);
    resp
}

/// `WWW-Authenticate`, naming the protected resource metadata (RFC 9728)
/// when OAuth is on, so MCP clients find where to sign in.
fn insert_www_authenticate(resp: &mut Response, value: &str, metadata: Option<&str>) {
    let value = match metadata {
        // The URL comes from the configured public origin (`oauth::issuer`).
        Some(url) if !url.contains('"') => format!(r#"{value}, resource_metadata="{url}""#),
        _ => value.to_string(),
    };
    if let Ok(v) = HeaderValue::from_str(&value) {
        resp.headers_mut().insert(header::WWW_AUTHENTICATE, v);
    }
}

/// Refusals before any token is looked at: DEMO_MODE, MCP_ENABLED.
fn closed(services: &AppServices) -> Option<Response> {
    if services.config.demo.mode {
        return Some(json_error(StatusCode::FORBIDDEN, crate::demo::DEMO_MODE, "AI agents (MCP) are not available in the demo"));
    }
    if !services.config.mcp_enabled {
        return Some(json_error(StatusCode::NOT_FOUND, crate::error::codes::MCP_DISABLED, "AI agents (MCP) are turned off on this server"));
    }
    None
}

/// A web page of another site must not drive the endpoint from a browser:
/// a request whose `Origin` is not this server is refused (MCP clients send
/// no Origin). This is a second line only: the endpoint takes nothing but a
/// bearer token (no cookies), and that is what keeps other sites out. The
/// server's own scheme, host and port come from `Host`, or from
/// `X-Forwarded-Host` / `X-Forwarded-Proto` when `forwarded_trusted` (the
/// peer is in `TRUSTED_PROXIES`); a missing port is the scheme's default.
fn foreign_origin(headers: &HeaderMap, forwarded_trusted: bool) -> bool {
    let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) else { return false };
    let Ok(origin) = url::Url::parse(origin.trim()) else { return true };
    let Some(origin_host) = origin.host_str() else { return true };
    let first = |name: &str| {
        headers.get(name).and_then(|v| v.to_str().ok()).and_then(|v| v.split(',').next()).map(str::trim).filter(|v| !v.is_empty())
    };
    let forwarded = |name: &str| if forwarded_trusted { first(name) } else { None };
    let Some(host) = forwarded("x-forwarded-host").or_else(|| first(header::HOST.as_str())) else { return true };
    // Without a forwarded scheme, the request's own is not known here: take
    // the Origin's, so only host and port decide.
    let scheme = forwarded("x-forwarded-proto").map(str::to_ascii_lowercase).unwrap_or_else(|| origin.scheme().to_string());
    if !matches!(scheme.as_str(), "http" | "https") || host.contains(['/', '@', '?', '#']) {
        return true;
    }
    let Ok(server) = url::Url::parse(&format!("{scheme}://{host}")) else { return true };
    let same = origin.scheme() == server.scheme()
        && server.host_str().is_some_and(|h| h.eq_ignore_ascii_case(origin_host))
        && origin.port_or_known_default() == server.port_or_known_default();
    !same
}

/// `GET` / `DELETE /api/mcp`: no server-initiated stream, no sessions.
pub async fn other_method(services: AppServices) -> Response {
    if let Some(resp) = closed(&services) {
        return resp;
    }
    let mut resp = StatusCode::METHOD_NOT_ALLOWED.into_response();
    resp.headers_mut().insert(header::ALLOW, HeaderValue::from_static("POST"));
    resp
}

fn rpc_result(id: &Value, result: Value) -> Response {
    axum::Json(json!({ "jsonrpc": "2.0", "id": id, "result": result })).into_response()
}

fn rpc_error(status: StatusCode, id: &Value, code: i64, message: &str) -> Response {
    (status, axum::Json(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }))).into_response()
}

/// `POST /api/mcp`
pub async fn post(
    headers: HeaderMap,
    ClientIp(ip): ClientIp,
    FromTrustedProxy(forwarded_trusted): FromTrustedProxy,
    Extension(token_state): Extension<Arc<AppTokenState>>,
    services: AppServices,
    body: Bytes,
) -> Response {
    if let Some(resp) = closed(&services) {
        return resp;
    }
    if foreign_origin(&headers, forwarded_trusted) {
        return json_error(StatusCode::FORBIDDEN, "FORBIDDEN", "Requests from web pages on other sites are refused");
    }
    if let Some(v) = headers.get("mcp-protocol-version").and_then(|v| v.to_str().ok())
        && !SUPPORTED_VERSIONS.contains(&v.trim())
    {
        return json_error(StatusCode::BAD_REQUEST, "BAD_REQUEST", "Unsupported MCP-Protocol-Version");
    }
    let oauth = oauth::enabled(&services.config);
    let base = oauth.then(|| oauth::issuer(&services.config)).flatten();
    let metadata = base.as_deref().map(oauth::resource_metadata_url);
    let metadata = metadata.as_deref();
    let invalid_token = |code: &str, msg: &str| {
        let mut resp = json_error(StatusCode::UNAUTHORIZED, code, msg);
        insert_www_authenticate(&mut resp, r#"Bearer realm="rave", error="invalid_token""#, metadata);
        resp
    };
    let token = match app_tokens::verify_bearer(&headers, ip, &token_state, &services.server_db, &services.db_pool_manager).await {
        Ok(t) => t,
        Err(BearerRefusal::RateLimited) => {
            return json_error(StatusCode::TOO_MANY_REQUESTS, "RATE_LIMITED", "Too many failed attempts; wait a few minutes");
        }
        Err(BearerRefusal::Invalid) => return unauthorized(false, metadata),
        Err(BearerRefusal::Expired) => {
            return invalid_token(
                "TOKEN_EXPIRED",
                "This agent token expired after 90 days without use; the user can create a new one in Rave under Settings → AI agents",
            );
        }
        Err(BearerRefusal::AccessExpired) => return invalid_token("TOKEN_EXPIRED", "The access token expired; refresh it"),
    };
    // An OAuth access token: only while OAuth is on, and only here, at the
    // MCP URL it was issued for (RFC 8707).
    if let Some(resource) = &token.resource {
        let here = base.as_deref().map(oauth::mcp_url);
        if !here.is_some_and(|mcp| oauth::same_resource(resource, &mcp)) {
            return invalid_token("UNAUTHORIZED", "This access token is not for this server's MCP endpoint");
        }
    }
    // A badge token is genuine but does not reach MCP (not a guess: not counted).
    if !app_tokens::is_mcp(&token.scope) {
        return unauthorized(true, metadata);
    }
    // Never create a database for a user directory that is not there (a
    // token outliving its user's data): opening one would make an empty one.
    if !services.db_pool_manager.has_user_db(&token.user_hash) {
        return json_error(StatusCode::FORBIDDEN, "NO_USER_DATA", "Rave has no data for this user; ask the user to sign in to Rave once");
    }
    let Some(_in_flight) = services.mcp.enter(&token.id) else {
        return json_error(StatusCode::TOO_MANY_REQUESTS, "RATE_LIMITED", "Too many requests at once for this token; wait for the others to finish");
    };
    crate::routes::badge::touch(&services.server_db, &token.id).await;
    if body.len() > MAX_BODY {
        return rpc_error(StatusCode::PAYLOAD_TOO_LARGE, &Value::Null, -32600, "Request too large");
    }
    let msg: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => return rpc_error(StatusCode::BAD_REQUEST, &Value::Null, -32700, "Parse error"),
    };
    let Some(obj) = msg.as_object() else {
        return rpc_error(StatusCode::BAD_REQUEST, &Value::Null, -32600, "One JSON-RPC message per request (no batches)");
    };
    let id = obj.get("id").cloned();
    let Some(method) = obj.get("method").and_then(Value::as_str) else {
        // A response or something else from the client: nothing to answer.
        return StatusCode::ACCEPTED.into_response();
    };
    let Some(id) = id else {
        // A notification (notifications/initialized, cancelled, ...).
        return StatusCode::ACCEPTED.into_response();
    };
    let params = obj.get("params").cloned().unwrap_or(Value::Null);

    match method {
        "initialize" => {
            let asked = params.get("protocolVersion").and_then(Value::as_str).unwrap_or(PROTOCOL_VERSION);
            let version = if SUPPORTED_VERSIONS.contains(&asked) { asked } else { PROTOCOL_VERSION };
            rpc_result(
                &id,
                json!({
                    "protocolVersion": version,
                    "capabilities": { "tools": { "listChanged": false } },
                    "serverInfo": { "name": "rave", "title": "Rave webmail", "version": env!("CARGO_PKG_VERSION") },
                    "instructions": tools::instructions(),
                }),
            )
        }
        "ping" => rpc_result(&id, json!({})),
        "tools/list" => rpc_result(&id, json!({ "tools": tools::list(&token.scope, &services.config) })),
        "tools/call" => {
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                return rpc_error(StatusCode::OK, &id, -32602, "Missing tool name");
            };
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            match call(&services, &token, name, args).await {
                Some(result) => rpc_result(&id, result),
                None => rpc_error(StatusCode::OK, &id, -32602, &format!("Unknown tool: {}", cut(name, 64))),
            }
        }
        _ => rpc_error(StatusCode::OK, &id, -32601, "Method not found"),
    }
}

/// The mail server rejected the user's kept login (`BackgroundWatch::login_rejected`):
/// AI agents are refused every tool until the user signs in to Rave again
/// (`routes::sessions::record_sign_in` lifts it). Their tokens stay.
pub async fn suspend_user(pool: &crate::db::pool::DbPoolManager, user_hash: &str) {
    if !pool.has_user_db(user_hash) {
        return;
    }
    let now = chrono::Utc::now().timestamp();
    if let Err(e) = crate::db::pool::with_user_db(pool, user_hash, move |c| crate::db::mcp_audit::suspend(c, now)).await {
        tracing::warn!(error = %e, "MCP: could not suspend the user's agents");
    }
}

#[cfg(test)]
pub fn tool_count() -> usize {
    tools::TOOLS.len()
}

#[cfg(test)]
pub fn tool_scope(name: &str) -> Option<&'static str> {
    tools::find(name).map(|t| t.scope)
}

#[cfg(test)]
pub fn send_delay_secs() -> i64 {
    tools::SEND_DELAY_SECS
}

/// What a tool hands back.
#[derive(Default)]
pub struct ToolOutput {
    pub text: String,
    /// Rows or messages it returned or acted on, for the audit log.
    pub count: Option<i64>,
    /// For the audit log: what a send or an invitation answer went to.
    pub detail: Option<Value>,
}

/// A tool's refusal or failure, shown to the agent (`isError`): `message`
/// is Rave's own text; `data`, when there is some, may hold what mail
/// content or a handler said, and is shown wrapped as untrusted data.
#[derive(Debug)]
pub struct ToolError {
    pub message: String,
    pub data: Option<Value>,
}

impl ToolError {
    /// An error that quotes something not written by Rave (a handler's
    /// message, a name from mail).
    pub fn quoting(message: impl Into<String>, data: Value) -> Self {
        ToolError { message: message.into(), data: Some(data) }
    }

    /// The text the agent gets.
    pub fn text(&self) -> String {
        match &self.data {
            Some(d) => tools::untrusted(&self.message, d),
            None => self.message.clone(),
        }
    }

    /// The text for the audit log.
    fn audit_text(&self) -> String {
        match &self.data {
            Some(d) => format!("{} {}", self.message, d),
            None => self.message.clone(),
        }
    }
}

impl<T: Into<String>> From<T> for ToolError {
    fn from(s: T) -> Self {
        ToolError { message: s.into(), data: None }
    }
}

/// The session a tool call runs as: the token's user, with the kept login.
pub struct ToolCtx {
    pub services: AppServices,
    pub session: SessionState,
    pub token: VerifiedToken,
}

/// The kept mail login, as far as agents may use it.
enum KeptLogin {
    Usable(ImapCredentials),
    None,
    /// A login for another mail server than the configured one (custom mail
    /// servers, `ALLOW_CUSTOM_MAIL_SERVERS`): the route handlers agents run
    /// talk to the configured server, so its password must not go there.
    OtherServer,
}

/// The kept login `creds`, given the configured IMAP server (host, port, TLS).
fn kept_login(creds: Option<ImapCredentials>, server: (Option<&str>, u16, bool)) -> KeptLogin {
    let (host, port, tls) = server;
    match creds {
        None => KeptLogin::None,
        Some(c) if host.is_some_and(|h| h.trim().eq_ignore_ascii_case(c.host.trim())) && c.port == port && c.tls == tls =>
        {
            KeptLogin::Usable(c)
        }
        Some(_) => KeptLogin::OtherServer,
    }
}

fn session_for(token: &VerifiedToken, creds: Option<&ImapCredentials>, config: &crate::config::AppConfig) -> SessionState {
    let mut folder_key = [0u8; 32];
    rand::rng().fill_bytes(&mut folder_key);
    SessionState {
        account_id: format!("{}{}", crate::auth::session::AGENT_ACCOUNT_PREFIX, token.id),
        email: creds.map_or_else(|| token.login.clone(), |c| c.email.clone()),
        password: creds.map(|c| c.password.clone()).unwrap_or_default(),
        user_hash: token.user_hash.clone(),
        // The configured server: a kept login is only used when it is for it
        // (`kept_login`), and the handlers connect there anyway.
        imap_host: config.imap_host.clone().unwrap_or_default(),
        imap_port: config.imap_port,
        imap_tls: config.tls_enabled,
        smtp_host: config.smtp_host.clone().unwrap_or_default(),
        smtp_port: config.smtp_port,
        smtp_tls: config.tls_enabled,
        last_accessed: Instant::now(),
        timeout_override: None,
        folder_key,
        // An app token is not a sign-in: never counts as two-step verified.
        auth_method: crate::auth::session::AuthMethod::Password,
    }
}

fn cut(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max).collect();
    out.push('…');
    out
}

/// Arguments the audit log keeps only as their length: a mail's text
/// (`body`, `html`), an inline file's `base64`, a text file's, comment's or
/// note's `text`, `content`, an event's or task's `description`, and what an
/// agent adds to a note (`append`).
const LENGTH_ONLY: &[&str] = &["body", "html", "base64", "text", "content", "description", "append"];

/// The arguments for the audit log: strings cut short, texts
/// ([`LENGTH_ONLY`]) only as their length, nothing nested deeper than two
/// levels.
pub fn summarize_args(args: &Value) -> String {
    fn walk(v: &Value, key: Option<&str>, depth: u8) -> Value {
        match v {
            Value::String(s) if key.is_some_and(|k| LENGTH_ONLY.contains(&k)) => json!(format!("[{} chars]", s.chars().count())),
            Value::String(s) => json!(cut(s, 80)),
            Value::Array(a) if depth < 2 => {
                let mut out: Vec<Value> = a.iter().take(20).map(|x| walk(x, None, depth + 1)).collect();
                if a.len() > 20 {
                    out.push(json!(format!("… {} more", a.len() - 20)));
                }
                Value::Array(out)
            }
            Value::Object(o) if depth < 2 => {
                Value::Object(o.iter().take(20).map(|(k, x)| (cut(k, 40), walk(x, Some(k), depth + 1))).collect())
            }
            Value::Array(_) | Value::Object(_) => json!("…"),
            other => other.clone(),
        }
    }
    cut(&walk(args, None, 0).to_string(), 1000)
}

struct AuditRow<'a> {
    tool: &'a str,
    args: &'a Value,
    outcome: &'static str,
    count: Option<i64>,
    error: Option<String>,
    detail: Option<String>,
}

async fn audit(services: &AppServices, token: &VerifiedToken, row: AuditRow<'_>, started: Instant) {
    let entry = (
        chrono::Utc::now().timestamp(),
        token.id.clone(),
        token.name.clone(),
        cut(row.tool, 64),
        summarize_args(row.args),
        row.outcome,
        row.count,
        row.error.map(|e| cut(&e, 300)),
        i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX),
        row.detail.map(|d| cut(&d, 2000)),
    );
    let result = crate::db::pool::with_user_db(&services.db_pool_manager, &token.user_hash, move |conn| {
        let (at, token_id, token_name, tool, args_summary, outcome, result_count, error, duration_ms, detail) = entry;
        crate::db::mcp_audit::record(
            conn,
            &crate::db::mcp_audit::NewEntry {
                at,
                token_id: &token_id,
                token_name: &token_name,
                tool: &tool,
                args_summary: &args_summary,
                outcome,
                result_count,
                error: error.as_deref(),
                duration_ms,
                detail: detail.as_deref(),
            },
        )
    })
    .await;
    if let Err(e) = result {
        tracing::warn!(error = %e, "MCP: could not write the audit log");
    }
}

/// Whether agents are suspended for the user (see [`suspend_user`]).
async fn suspended(services: &AppServices, user_hash: &str) -> bool {
    crate::db::pool::with_user_db(&services.db_pool_manager, user_hash, crate::db::mcp_audit::suspended_since)
        .await
        .unwrap_or_else(|e| {
            tracing::warn!(error = %e, "MCP: could not read the suspension");
            None
        })
        .is_some()
}

const SUSPENDED: &str = "The mail server rejected the mail login Rave kept for this user (their password was probably changed \
elsewhere), so AI agents are suspended. Ask the user to sign in to Rave in a browser with their current password; the agent \
token then works again.";

const NO_LOGIN: &str = "Rave holds no mail login for this user right now (they have not had Rave open recently, or the server \
does not keep logins). Ask the user to sign in to Rave in a browser once, then try again.";

const OTHER_SERVER: &str = "The user signs in to Rave with a mail server of their own, not this Rave server's configured one; \
AI agents can only use the configured mail server, so this tool is not available.";

/// Run a tool for the token: the call limit (before anything else, so
/// unknown tools and missing scopes count too), the tool's scope, the
/// suspension, the send limit, the mail login; and the audit log. `None`
/// for an unknown tool.
async fn call(services: &AppServices, token: &VerifiedToken, name: &str, args: Value) -> Option<Value> {
    let started = Instant::now();
    let state = &services.mcp;
    if let Err(wait) = state.take(&token.id, "call", state.limits.calls_per_minute, CALL_WINDOW) {
        let message = format!("Rate limit for this token reached; try again in {} s.", wait.as_secs().max(1));
        // One row per window, however many calls are refused in it.
        if state.log_limited(&token.id) {
            let error = Some(format!("{message} Further refused calls in this minute are not logged."));
            audit(services, token, AuditRow { tool: name, args: &args, outcome: "limited", count: None, error, detail: None }, started).await;
        }
        return Some(json!({ "content": [{ "type": "text", "text": message }], "isError": true }));
    }
    let def = tools::find(name);
    let outcome = match def {
        None => Err(ToolError::from(format!("Unknown tool: {}", cut(name, 64)))),
        Some(def) => run_checked(services, token, def, &args).await,
    };
    let row = match &outcome {
        Ok(out) => AuditRow { tool: name, args: &args, outcome: "ok", count: out.count, error: None, detail: out.detail.as_ref().map(Value::to_string) },
        Err(e) => AuditRow { tool: name, args: &args, outcome: "error", count: None, error: Some(e.audit_text()), detail: None },
    };
    audit(services, token, row, started).await;
    def?;
    Some(match outcome {
        Ok(out) => json!({ "content": [{ "type": "text", "text": tools::cap_text(out.text) }], "isError": false }),
        Err(e) => json!({ "content": [{ "type": "text", "text": tools::cap_text(e.text()) }], "isError": true }),
    })
}

async fn run_checked(services: &AppServices, token: &VerifiedToken, def: &'static tools::ToolDef, args: &Value) -> Result<ToolOutput, ToolError> {
    if !app_tokens::has_scope(&token.scope, def.scope) {
        return Err(format!(
            "This token does not have the scope {}. The user can create a token with it in Rave under Settings → AI agents.",
            def.scope
        )
        .into());
    }
    if !tools::offered(def, &services.config) {
        return Err(if def.scope.starts_with("notes.") { tools::NOT_OFFERED_NOTES } else { tools::NOT_OFFERED_FILES }.into());
    }
    if suspended(services, &token.user_hash).await {
        return Err(SUSPENDED.into());
    }
    let state = &services.mcp;
    if def.name == "send_draft" {
        state.take_send(&token.id)?;
    }
    #[cfg(feature = "matrix")]
    if tools::is_chat_send(def.name) {
        state.take_chat_send(&token.id)?;
    }
    let config = &services.config;
    let login = match kept_login((state.creds)(&token.user_hash), (config.imap_host.as_deref(), config.imap_port, config.tls_enabled)) {
        KeptLogin::Usable(c) => Some(c),
        KeptLogin::None if def.needs_login => return Err(NO_LOGIN.into()),
        KeptLogin::OtherServer if def.needs_login => return Err(OTHER_SERVER.into()),
        KeptLogin::None | KeptLogin::OtherServer => None,
    };
    let ctx = ToolCtx { services: services.clone(), session: session_for(token, login.as_ref(), &services.config), token: token.clone() };
    // Card changes on shared boards are marked as an agent's (`db::pool::as_agent`).
    let outcome = crate::db::pool::as_agent(tools::run(def, &ctx, args)).await;
    // The agent counts as a client while it uses the mail login: the kept
    // login is not dropped as unused. Pings and index-only tools do not
    // keep the password alive.
    if outcome.is_ok()
        && def.needs_login
        && let Some(watch) = crate::realtime::background::global()
    {
        watch.touch(&token.user_hash).await;
    }
    outcome
}

/// `GET /api/mcp/audit?limit=N` (session): the latest tool calls, for Settings → AI agents.
pub async fn audit_log(
    Extension(session): Extension<SessionState>,
    services: AppServices,
    axum::extract::Query(q): axum::extract::Query<AuditQuery>,
) -> Result<Response, crate::error::AppError> {
    if let Some(resp) = closed(&services) {
        return Ok(resp);
    }
    let limit = q.limit.unwrap_or(100).clamp(1, 500);
    let entries = crate::db::pool::with_user_db(&services.db_pool_manager, &session.user_hash, move |conn| {
        crate::db::mcp_audit::recent(conn, limit)
    })
    .await
    .map_err(crate::error::AppError::InternalError)?;
    Ok(axum::Json(json!({ "entries": entries })).into_response())
}

#[derive(serde::Deserialize)]
pub struct AuditQuery {
    limit: Option<u32>,
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn the_rate_window_slides() {
        let s = McpState::new(Arc::new(|_: &str| None));
        for _ in 0..3 {
            assert!(s.take("t", "call", 3, Duration::from_secs(60)).is_ok());
        }
        assert!(s.take("t", "call", 3, Duration::from_secs(60)).is_err());
        assert!(s.take("u", "call", 3, Duration::from_secs(60)).is_ok(), "per token");
        assert!(s.take("t", "send", 3, Duration::from_secs(60)).is_ok(), "per bucket");
        assert!(s.take("v", "call", 1, Duration::from_millis(1)).is_ok());
        std::thread::sleep(Duration::from_millis(5));
        assert!(s.take("v", "call", 1, Duration::from_millis(1)).is_ok(), "the window passed");
    }

    #[test]
    fn a_full_bucket_counts_none_of_the_others() {
        let s = McpState::new(Arc::new(|_: &str| None));
        let both = [("a", 5, Duration::from_secs(60)), ("b", 1, Duration::from_secs(60))];
        assert!(s.take_all("t", &both).is_ok());
        assert!(s.take_all("t", &both).is_err(), "b is full");
        for _ in 0..4 {
            assert!(s.take("t", "a", 5, Duration::from_secs(60)).is_ok(), "the refused call did not count against a");
        }
        assert!(s.take("t", "a", 5, Duration::from_secs(60)).is_err());
    }

    #[cfg(feature = "matrix")]
    #[test]
    fn chat_sends_are_limited_per_minute_and_per_day() {
        let limits = McpLimits { chat_sends_per_minute: 2, chat_sends_per_day: 3, ..McpLimits::default() };
        let s = McpState::new(Arc::new(|_: &str| None)).with_limits(limits);
        assert!(s.take_chat_send("t").is_ok());
        assert!(s.take_chat_send("t").is_ok());
        assert!(s.take_chat_send("t").unwrap_err().contains("Chat send limit"), "two a minute");
        assert!(s.take_chat_send("u").is_ok(), "per token");
        // The day's limit: one more fits once the minute has passed.
        let mut map = s.windows.lock().unwrap();
        map.get_mut(&("t".to_string(), "chat_minute")).unwrap().clear();
        drop(map);
        assert!(s.take_chat_send("t").is_ok());
        let mut map = s.windows.lock().unwrap();
        map.get_mut(&("t".to_string(), "chat_minute")).unwrap().clear();
        drop(map);
        assert!(s.take_chat_send("t").is_err(), "three a day");
        let d = McpLimits::default();
        assert_eq!((d.chat_sends_per_minute, d.chat_sends_per_day), (10, 100));
    }

    #[test]
    fn audit_summaries_hold_no_bodies() {
        let long = "x".repeat(500);
        let s = summarize_args(&json!({ "body": "Dear Bob, secret plans", "query": long, "uids": [1, 2, 3] }));
        assert!(!s.contains("secret"), "{s}");
        assert!(s.contains("[22 chars]"));
        assert!(s.len() < 200, "{s}");
        assert!(s.contains("[1,2,3]"));
        // A text file's or comment's text, and a description, likewise.
        let s = summarize_args(&json!({ "name": "notes.md", "text": "Private notes", "description": "Doctor at 9", "content": "x" }));
        assert!(!s.contains("Private") && !s.contains("Doctor"), "{s}");
        assert!(s.contains("[13 chars]") && s.contains("[11 chars]") && s.contains("notes.md"), "{s}");
        // What an agent adds to a note.
        let s = summarize_args(&json!({ "note_id": "abc123DEF456", "append": "Private diary entry" }));
        assert!(!s.contains("diary") && s.contains("[19 chars]") && s.contains("abc123DEF456"), "{s}");
    }

    #[test]
    fn origins_of_other_sites_are_refused() {
        let mut h = HeaderMap::new();
        assert!(!foreign_origin(&h, false), "no Origin: an MCP client");
        h.insert(header::HOST, HeaderValue::from_static("mail.example.com"));
        h.insert(header::ORIGIN, HeaderValue::from_static("https://mail.example.com"));
        assert!(!foreign_origin(&h, false));
        h.insert(header::ORIGIN, HeaderValue::from_static("https://evil.example"));
        assert!(foreign_origin(&h, false));
        h.insert(header::ORIGIN, HeaderValue::from_static("null"));
        assert!(foreign_origin(&h, false));
        // A prefix of the host is not the host.
        h.insert(header::ORIGIN, HeaderValue::from_static("https://mail.example.com.evil.example"));
        assert!(foreign_origin(&h, false));
    }

    #[test]
    fn origin_ports_compare_with_their_defaults() {
        let check = |origin: &'static str, host: &'static str| {
            let mut h = HeaderMap::new();
            h.insert(header::HOST, HeaderValue::from_static(host));
            h.insert(header::ORIGIN, HeaderValue::from_static(origin));
            !foreign_origin(&h, false)
        };
        assert!(check("https://mail.example.com", "mail.example.com:443"), "443 is https's default");
        assert!(check("https://mail.example.com:443", "mail.example.com"));
        assert!(check("http://mail.example.com:8080", "mail.example.com:8080"));
        assert!(check("https://MAIL.example.com", "mail.example.com"));
        assert!(!check("https://mail.example.com", "mail.example.com:8443"));
        assert!(!check("https://mail.example.com:8443", "mail.example.com"));
        assert!(!check("http://mail.example.com", "mail.example.com:443"), "the scheme's default port");
    }

    #[test]
    fn forwarded_host_counts_only_from_a_trusted_proxy() {
        let mut h = HeaderMap::new();
        h.insert(header::HOST, HeaderValue::from_static("rave:8080"));
        h.insert("x-forwarded-host", HeaderValue::from_static("mail.example.com, internal.example"));
        h.insert("x-forwarded-proto", HeaderValue::from_static("https"));
        h.insert(header::ORIGIN, HeaderValue::from_static("https://mail.example.com"));
        assert!(!foreign_origin(&h, true), "the first forwarded host, from a trusted proxy");
        assert!(foreign_origin(&h, false), "anyone can send X-Forwarded-Host");
        h.insert(header::ORIGIN, HeaderValue::from_static("https://internal.example"));
        assert!(foreign_origin(&h, true), "only the first value of a list");
        h.insert(header::ORIGIN, HeaderValue::from_static("http://mail.example.com"));
        assert!(foreign_origin(&h, true), "the forwarded scheme is https");
        // A client faking the header directly: it is not believed.
        let mut h = HeaderMap::new();
        h.insert(header::HOST, HeaderValue::from_static("mail.example.com"));
        h.insert("x-forwarded-host", HeaderValue::from_static("evil.example"));
        h.insert(header::ORIGIN, HeaderValue::from_static("https://evil.example"));
        assert!(foreign_origin(&h, false));
    }

    #[test]
    fn requests_in_flight_are_capped_per_token() {
        let s = Arc::new(McpState::new(Arc::new(|_: &str| None)));
        let held: Vec<InFlight> = (0..4).map(|_| s.enter("t").expect("under the cap")).collect();
        assert!(s.enter("t").is_none(), "the fifth waits");
        assert!(s.enter("u").is_some(), "per token");
        drop(held);
        assert!(s.enter("t").is_some(), "freed when done");
        assert!(s.in_flight.lock().unwrap().is_empty(), "nothing left behind");
    }

    #[test]
    fn limited_calls_are_logged_once_a_window() {
        let s = McpState::new(Arc::new(|_: &str| None));
        assert!(s.log_limited("t"));
        assert!(!s.log_limited("t"));
        assert!(s.log_limited("u"));
    }

    #[test]
    fn only_a_login_for_the_configured_server_is_used() {
        let config = (Some("imap.example.com"), 993, true);
        let login = |host: &str, port: u16| ImapCredentials { host: host.into(), port, tls: true, email: "a@example.com".into(), password: "p".into() };
        assert!(matches!(kept_login(Some(login("IMAP.example.com", 993)), config), KeptLogin::Usable(_)));
        assert!(matches!(kept_login(Some(login("imap.other.example", 993)), config), KeptLogin::OtherServer));
        assert!(matches!(kept_login(Some(login("imap.example.com", 143)), config), KeptLogin::OtherServer));
        assert!(matches!(kept_login(None, config), KeptLogin::None));
        assert!(matches!(kept_login(Some(login("imap.example.com", 993)), (None, 993, true)), KeptLogin::OtherServer));
    }
}
