pub mod admin;
pub mod app_tokens;
pub mod asset_links;
pub mod attachments;
pub mod badge;
#[cfg(feature = "matrix")]
pub mod chat;
#[cfg(feature = "matrix")]
pub mod chat_actions;
#[cfg(feature = "matrix")]
pub mod chat_history;
#[cfg(feature = "matrix")]
pub mod chat_compose;
#[cfg(feature = "matrix")]
pub mod chat_direct;
#[cfg(feature = "matrix")]
pub mod chat_links;
#[cfg(feature = "matrix")]
pub mod chat_media;
#[cfg(feature = "matrix")]
pub mod chat_new;
#[cfg(feature = "matrix")]
pub mod chat_search;
#[cfg(feature = "matrix")]
pub mod chat_source;
#[cfg(feature = "matrix")]
pub mod chat_notify;
#[cfg(feature = "matrix")]
pub mod chat_profile;
#[cfg(feature = "matrix")]
pub mod chat_timeline;
#[cfg(feature = "matrix")]
pub mod chat_typing;
#[cfg(feature = "matrix")]
pub mod chat_kept;
pub mod auth;
pub mod avatars;
#[cfg(feature = "matrix")]
pub mod boards;
pub mod mfa;
pub mod calendar;
pub mod calendar_caldav;
pub mod calendar_graph;
pub mod calendar_subscriptions;
#[cfg(feature = "stickers")]
pub mod stickers;
pub mod contact_groups;
pub mod contact_merge;
pub mod contacts;
pub mod display_preferences;
pub mod recent_searches;
pub mod saved_searches;
pub mod templates;
pub(crate) mod draft_paths;
pub mod drafts;
pub mod export_notice;
pub mod fetch_accounts;
pub mod files;
pub mod files_chat;
pub mod files_immich;
pub mod files_import;
pub mod files_share;
pub mod filter_suggestions;
pub mod filters;
pub mod folder_mgmt;
pub mod folders;
pub mod health;
pub mod identities;
pub mod identity_smtp;
pub mod image_proxy;
pub mod link_proxy;
pub mod messages;
pub mod notification_preferences;
pub mod oauth_bounce;
pub mod outbox;
pub mod follow_up;
pub mod mute;
pub mod quota;
pub mod relay_senders;
pub mod remote_images;
pub mod search;
pub mod notebook;
pub mod notebook_capture;
pub mod search_all;
pub mod pgp;
pub mod push;
pub mod google_calendar;
pub mod task_comments;
pub mod task_seen;
pub mod tasks;
pub mod task_marks;
pub mod send;
pub mod share_target;
pub mod sessions;
pub mod setup;
pub mod status;
pub mod snooze;
pub mod spam;
pub mod bulk_jobs;
pub mod tag_admin;
pub mod tags;
pub(crate) mod untrusted;
pub mod vacation;
pub mod auto_empty;
pub mod webhooks;

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ConnectInfo;
use axum::http::{HeaderMap, Request, header};
use axum::routing::{delete, get, patch, post, put};
use axum::{Extension, Router, middleware};
use ipnet::IpNet;
use tower_governor::GovernorError;
use tower_governor::GovernorLayer;
use tower_governor::governor::GovernorConfigBuilder;
use tower_governor::key_extractor::KeyExtractor;
use tower_http::CompressionLevel;
use tower_http::compression::CompressionLayer;
use tower_http::compression::predicate::{DefaultPredicate, NotForContentType, Predicate};
use tower_http::cors::CorsLayer;
use tower_http::services::{ServeDir, ServeFile};
use tower_http::trace::TraceLayer;

use crate::auth::csrf::csrf_protection;
use crate::auth::middleware::{auth_guard, auth_guard_allow_password_change};
#[cfg(test)]
use crate::auth::session::ServerEndpoint;
use crate::auth::session::SessionStore;
use crate::config::AppConfig;
use crate::imap::client::ImapClient;
use crate::mail_transport::MailTransport;
use crate::link_proxy::LinkProxySecret;
use crate::mfa::crypto::MfaCrypto;
use crate::mfa::passkey::PasskeyService;
use crate::realtime::events::EventBus;
use crate::realtime::idle::IdleManager;
use crate::smtp::client::SmtpClient;

/// Parse a comma-separated list of CIDR strings into IpNet values.
///
/// Bare addresses without a prefix length (e.g. "127.0.0.1") are accepted and
/// normalized to host networks (/32 for IPv4, /128 for IPv6). Entries that are
/// neither valid CIDRs nor valid IP addresses are logged and skipped so a typo
/// degrades gracefully (falls back to socket IP) rather than crashing startup.
fn parse_trusted_proxies(raw: &str) -> Vec<IpNet> {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .filter_map(|s| {
            if let Ok(net) = s.parse::<IpNet>() {
                return Some(net);
            }
            if let Ok(addr) = s.parse::<IpAddr>() {
                return Some(IpNet::from(addr));
            }
            tracing::warn!(entry = s, "TRUSTED_PROXIES: unrecognised entry, skipping");
            None
        })
        .collect()
}

/// How the client's address is found behind a proxy: the proxies in
/// `TRUSTED_PROXIES`, and the header named by `CLIENT_IP_HEADER` (lower
/// case), if any.
#[derive(Debug, Clone, Default)]
pub(crate) struct ClientIpRule {
    trusted: Vec<IpNet>,
    header: Option<String>,
}

impl ClientIpRule {
    pub(crate) fn from_config(config: &AppConfig) -> Self {
        Self::new(&config.trusted_proxies, &config.client_ip_header)
    }

    fn new(trusted: &str, header: &str) -> Self {
        let header = header.trim().to_ascii_lowercase();
        let header = (!header.is_empty() && header != "x-forwarded-for").then_some(header);
        ClientIpRule { trusted: parse_trusted_proxies(trusted), header }
    }

    fn is_trusted(&self, ip: &IpAddr) -> bool {
        let ip = canonical(*ip);
        self.trusted.iter().any(|net| net.contains(&ip))
    }
}

/// An IPv4-mapped IPv6 address as the IPv4 address it is.
fn canonical(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(ip, IpAddr::V4),
        v4 => v4,
    }
}

/// The client's IP address for a request.
///
/// Forwarded headers are only read when the TCP connection came from a
/// proxy in `TRUSTED_PROXIES`; otherwise (or with none configured) the
/// socket peer address is used.
///
/// `X-Forwarded-For` is read from the right: each proxy appends the address
/// it saw, so the entries left of the last trusted proxy's are whatever the
/// client sent. The first address from the right that is not a trusted proxy
/// is the client. A header named by `CLIENT_IP_HEADER` (for example
/// `X-Real-IP`, set by the proxy) is read instead when configured: the proxy
/// must set it, replacing any the client sent. Without that setting
/// `X-Real-IP` is ignored (a proxy that passes it on unchanged would let the
/// client choose its address).
fn client_ip(rule: &ClientIpRule, socket_ip: Option<IpAddr>, headers: &HeaderMap) -> IpAddr {
    let Some(socket) = socket_ip else { return IpAddr::V4(Ipv4Addr::LOCALHOST) };
    if !rule.is_trusted(&socket) {
        return socket;
    }
    if let Some(name) = &rule.header {
        // One value, set by the proxy (several would be the client's too).
        let mut values = headers.get_all(name.as_str()).iter();
        if let (Some(v), None) = (values.next(), values.next())
            && let Some(ip) = v.to_str().ok().and_then(parse_forwarded_ip)
        {
            return ip;
        }
    }
    // Every X-Forwarded-For line, in order, read from the right.
    let hops: Vec<&str> = headers
        .get_all("x-forwarded-for")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(str::trim)
        .collect();
    let mut client = socket;
    let mut used = false;
    for hop in hops.iter().rev() {
        let Some(ip) = parse_forwarded_ip(hop) else {
            // Not an address (garbage, or `unknown`): nothing left of it can be believed.
            break;
        };
        used = true;
        if !rule.is_trusted(&ip) {
            return ip;
        }
        client = ip;
    }
    if real_ip_hint_due(rule, used, headers) {
        warn_real_ip_once();
    }
    client
}

/// One address of a forwarded header: a bare IPv4 or IPv6 address, or one
/// with a port (`192.0.2.1:5678`, `[2001:db8::1]:443`) or in brackets
/// (`[2001:db8::1]`), as some proxies write them. An IPv4-mapped IPv6
/// address is its IPv4 address.
fn parse_forwarded_ip(s: &str) -> Option<IpAddr> {
    let s = s.trim();
    let ip = s
        .parse::<IpAddr>()
        .ok()
        .or_else(|| s.parse::<SocketAddr>().ok().map(|a| a.ip()))
        .or_else(|| s.strip_prefix('[')?.strip_suffix(']')?.parse::<IpAddr>().ok())?;
    Some(canonical(ip))
}

/// Whether a request from a trusted proxy suggests `CLIENT_IP_HEADER` is
/// missing: no usable `X-Forwarded-For`, but an `X-Real-IP`, and no header
/// configured (so every client would look like the proxy).
fn real_ip_hint_due(rule: &ClientIpRule, used_forwarded_for: bool, headers: &HeaderMap) -> bool {
    rule.header.is_none() && !used_forwarded_for && headers.contains_key("x-real-ip")
}

/// Logged once per process: see [`real_ip_hint_due`].
fn warn_real_ip_once() {
    static WARNED: std::sync::Once = std::sync::Once::new();
    WARNED.call_once(|| {
        tracing::warn!(
            "a request from a trusted proxy has X-Real-IP but no usable X-Forwarded-For: every client \
             counts as the proxy's address. Have the proxy set X-Forwarded-For, or set \
             CLIENT_IP_HEADER=X-Real-IP (the proxy must then overwrite any X-Real-IP the client sent)"
        );
    });
}

/// Extractor for the client's IP address (see `client_ip`), trusting
/// forwarded headers per the configured `TRUSTED_PROXIES`.
pub(crate) struct ClientIp(pub IpAddr);

impl<S> axum::extract::FromRequestParts<S> for ClientIp
where
    S: Send + Sync,
{
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _state: &S,
    ) -> Result<Self, Self::Rejection> {
        let socket_ip = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|ci| ci.0.ip());
        let rule = parts.extensions.get::<Arc<AppConfig>>().map(|c| ClientIpRule::from_config(c)).unwrap_or_default();
        Ok(ClientIp(client_ip(&rule, socket_ip, &parts.headers)))
    }
}

/// Whether the connection came from a proxy in `TRUSTED_PROXIES`, so that
/// its forwarded headers (`X-Forwarded-Host`, ...) may be believed; the
/// same rule as `client_ip`.
pub(crate) struct FromTrustedProxy(pub bool);

impl<S> axum::extract::FromRequestParts<S> for FromTrustedProxy
where
    S: Send + Sync,
{
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _state: &S,
    ) -> Result<Self, Self::Rejection> {
        let socket_ip = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|ci| ci.0.ip());
        let rule = parts.extensions.get::<Arc<AppConfig>>().map(|c| ClientIpRule::from_config(c)).unwrap_or_default();
        Ok(FromTrustedProxy(socket_ip.is_some_and(|ip| rule.is_trusted(&ip))))
    }
}

/// Whether the cookies set in answer to this request get `Secure`
/// (COOKIE_SECURE, see [`secure_cookies`]).
#[derive(Debug, Clone, Copy)]
pub(crate) struct SecureCookies(pub bool);

impl<S> axum::extract::FromRequestParts<S> for SecureCookies
where
    S: Send + Sync,
{
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _state: &S,
    ) -> Result<Self, Self::Rejection> {
        // No config: the safe answer.
        let Some(config) = parts.extensions.get::<Arc<AppConfig>>() else { return Ok(SecureCookies(true)) };
        let socket_ip = parts.extensions.get::<ConnectInfo<SocketAddr>>().map(|ci| ci.0.ip());
        let trusted = socket_ip.is_some_and(|ip| ClientIpRule::from_config(config).is_trusted(&ip));
        Ok(SecureCookies(secure_cookies(config, trusted, &parts.headers)))
    }
}

/// Whether cookies set in answer to a request get `Secure`.
///
/// COOKIE_SECURE=true / false decide alone. With `auto` (the default) the
/// question is whether the browser reached Rave over https, and any sign of
/// that is enough: WEBAUTHN_RP_ORIGIN is https (the address people open Rave
/// on), the proxy says so in `X-Forwarded-Proto` or `Forwarded: proto=`, or
/// the page that sent the request is https (`Origin`, `Referer`). Only a
/// request with none of them (plain http straight to Rave, or through a
/// proxy that says http) gets cookies without `Secure`.
///
/// Headers only ever add `Secure`, never take it away, so a forged one
/// cannot weaken anyone's cookies: it changes only the answer to the
/// request that carries it (whose sender could read that answer anyway),
/// and a cookie wrongly marked `Secure` over http is merely not kept. That
/// is also why a forwarded https from a peer outside TRUSTED_PROXIES still
/// counts (a proxy missing from TRUSTED_PROXIES must not cost its users the
/// flag); it is logged once, as the proxy should be listed.
pub(crate) fn secure_cookies(config: &AppConfig, from_trusted_proxy: bool, headers: &HeaderMap) -> bool {
    match config.cookie_secure_mode() {
        crate::config::CookieSecure::Always => true,
        crate::config::CookieSecure::Never => false,
        crate::config::CookieSecure::Auto => {
            if config.public_origin_is_https() || page_is_https(headers) {
                return true;
            }
            if forwarded_https(headers) {
                if !from_trusted_proxy {
                    warn_untrusted_https_once();
                }
                return true;
            }
            false
        }
    }
}

/// A proxy's word that the browser's connection was https:
/// `X-Forwarded-Proto` (any entry, as a chain of proxies lists one each) or
/// `Forwarded: proto=https` (RFC 7239).
pub(crate) fn forwarded_https(headers: &HeaderMap) -> bool {
    let values = |name: &str| headers.get_all(name).iter().filter_map(|v| v.to_str().ok()).map(str::to_string).collect::<Vec<_>>();
    let xfp = values("x-forwarded-proto")
        .into_iter()
        .any(|v| v.split(',').any(|p| p.trim().eq_ignore_ascii_case("https")));
    let forwarded = values("forwarded").into_iter().any(|v| {
        v.split([',', ';']).any(|pair| {
            let mut kv = pair.splitn(2, '=');
            let (k, val) = (kv.next().unwrap_or("").trim(), kv.next().unwrap_or("").trim().trim_matches('"'));
            k.eq_ignore_ascii_case("proto") && val.eq_ignore_ascii_case("https")
        })
    });
    xfp || forwarded
}

/// The page that sent the request is https: its `Origin` (sent by browsers
/// on every POST, PUT, DELETE and cross-origin fetch) or `Referer`.
fn page_is_https(headers: &HeaderMap) -> bool {
    let https = |name: header::HeaderName| {
        headers.get(name).and_then(|v| v.to_str().ok()).is_some_and(|v| v.trim().get(..8).is_some_and(|p| p.eq_ignore_ascii_case("https://")))
    };
    https(header::ORIGIN) || https(header::REFERER)
}

/// Logged once per process: see [`secure_cookies`].
fn warn_untrusted_https_once() {
    static WARNED: std::sync::Once = std::sync::Once::new();
    WARNED.call_once(|| {
        tracing::warn!(
            "a request with X-Forwarded-Proto/Forwarded https came from an address outside TRUSTED_PROXIES: \
             its cookies are Secure all the same, but list the proxy in TRUSTED_PROXIES so Rave sees the \
             clients' addresses"
        );
    });
}

/// The cookie mode in effect, for the log at start.
pub fn log_cookie_mode(config: &AppConfig) {
    match config.cookie_secure_mode() {
        crate::config::CookieSecure::Always => tracing::info!("Cookies: always Secure (COOKIE_SECURE=true)"),
        crate::config::CookieSecure::Never => tracing::warn!(
            "Cookies: never Secure (COOKIE_SECURE=false); sessions can leak over plain http. \
             Use COOKIE_SECURE=auto unless something in front of Rave needs this"
        ),
        crate::config::CookieSecure::Auto if config.public_origin_is_https() => {
            tracing::info!("Cookies: Secure (COOKIE_SECURE=auto, WEBAUTHN_RP_ORIGIN is https)")
        }
        crate::config::CookieSecure::Auto => tracing::info!(
            "Cookies: COOKIE_SECURE=auto, Secure on requests that came over https (X-Forwarded-Proto, \
             Forwarded, or an https Origin/Referer), without Secure on plain http"
        ),
    }
}

/// Per-IP key extractor for rate limiting, keyed by `client_ip`; an IPv6
/// address by its /64 (one host usually has the whole prefix to pick from).
#[derive(Debug, Clone)]
struct RealIpKeyExtractor {
    rule: ClientIpRule,
}

/// The rate-limit key of `ip`: itself for IPv4, its /64 for IPv6.
pub(crate) fn rate_limit_key(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => IpAddr::V6(std::net::Ipv6Addr::from(u128::from(v6) & !((1u128 << 64) - 1))),
        },
        v4 => v4,
    }
}

impl KeyExtractor for RealIpKeyExtractor {
    type Key = IpAddr;

    fn extract<T>(&self, req: &Request<T>) -> Result<Self::Key, GovernorError> {
        let socket_ip = req
            .extensions()
            .get::<ConnectInfo<SocketAddr>>()
            .map(|ci: &ConnectInfo<SocketAddr>| ci.0.ip());

        Ok(rate_limit_key(client_ip(&self.rule, socket_ip, req.headers())))
    }
}

/// All application-level services passed into the router at startup.
///
/// Add new services here rather than adding more parameters to `create_router`.
/// Tests build an `AppServices` with `test_services(...)` and override only
/// the fields they care about using struct update syntax.
#[derive(Clone)]
pub struct AppServices {
    pub config: Arc<AppConfig>,
    pub transport: Arc<MailTransport>,
    pub store: Arc<SessionStore>,
    pub imap_client: Arc<dyn ImapClient>,
    pub smtp_client: Arc<dyn SmtpClient>,
    pub http_client: Arc<reqwest::Client>,
    pub search_engine: Arc<crate::search::engine::SearchEngine>,
    pub event_bus: Arc<EventBus>,
    pub idle_manager: Arc<IdleManager>,
    pub sync_worker_manager: Arc<crate::realtime::worker::SyncWorkerManager>,
    pub outbox_worker_manager: Arc<crate::realtime::outbox_worker::OutboxWorkerManager>,
    pub mfa_crypto: Arc<MfaCrypto>,
    pub passkey_service: Arc<PasskeyService>,
    pub link_proxy_secret: Option<Arc<LinkProxySecret>>,
    pub draft_locks: Arc<drafts::DraftLocks>,
    pub db_pool_manager: Arc<crate::db::pool::DbPoolManager>,
    /// DATA_DIR/server.sqlite: users and the administrators' log.
    pub server_db: Arc<crate::db::server::ServerDb>,
    /// Other accounts; `None` when FETCH_ACCOUNTS_ENABLED is off.
    pub fetch: Option<Arc<crate::fetch::FetchService>>,
    /// Administrators' re-authentications and rate limits.
    pub admin: Arc<admin::AdminState>,
    /// Office attachment previews; `None` without OFFICE_CONVERTER_URL.
    pub office_preview: Option<Arc<crate::office_preview::OfficePreview>>,
    /// AI agents (MCP): where the mail login comes from, per-token limits.
    pub mcp: Arc<crate::mcp::McpState>,
}

/// Lets handlers take a single `AppServices` param instead of one `Extension<Arc<X>>`
/// per service they need. All fields below are layered unconditionally on the
/// outer router in `create_router` except `link_proxy_secret`, which is optional.
impl<S> axum::extract::FromRequestParts<S> for AppServices
where
    S: Send + Sync,
{
    type Rejection = axum::response::Response;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &S,
    ) -> Result<Self, Self::Rejection> {
        use axum::response::IntoResponse;

        macro_rules! ext {
            ($ty:ty) => {
                Extension::<$ty>::from_request_parts(parts, state)
                    .await
                    .map(|Extension(v)| v)
                    .map_err(IntoResponse::into_response)?
            };
        }

        Ok(AppServices {
            config: ext!(Arc<AppConfig>),
            transport: ext!(Arc<MailTransport>),
            store: ext!(Arc<SessionStore>),
            imap_client: ext!(Arc<dyn ImapClient>),
            smtp_client: ext!(Arc<dyn SmtpClient>),
            http_client: ext!(Arc<reqwest::Client>),
            search_engine: ext!(Arc<crate::search::engine::SearchEngine>),
            event_bus: ext!(Arc<EventBus>),
            idle_manager: ext!(Arc<IdleManager>),
            sync_worker_manager: ext!(Arc<crate::realtime::worker::SyncWorkerManager>),
            outbox_worker_manager: ext!(Arc<crate::realtime::outbox_worker::OutboxWorkerManager>),
            mfa_crypto: ext!(Arc<MfaCrypto>),
            passkey_service: ext!(Arc<PasskeyService>),
            link_proxy_secret: Extension::<Arc<LinkProxySecret>>::from_request_parts(parts, state)
                .await
                .ok()
                .map(|Extension(v)| v),
            draft_locks: ext!(Arc<drafts::DraftLocks>),
            db_pool_manager: ext!(Arc<crate::db::pool::DbPoolManager>),
            server_db: ext!(Arc<crate::db::server::ServerDb>),
            fetch: ext!(Option<Arc<crate::fetch::FetchService>>),
            admin: ext!(Arc<admin::AdminState>),
            office_preview: ext!(Option<Arc<crate::office_preview::OfficePreview>>),
            mcp: ext!(Arc<crate::mcp::McpState>),
        })
    }
}

pub fn create_router(svc: AppServices) -> Router {
    let AppServices {
        config,
        transport,
        store,
        imap_client,
        smtp_client,
        http_client,
        search_engine,
        event_bus,
        idle_manager,
        sync_worker_manager,
        outbox_worker_manager,
        mfa_crypto,
        passkey_service,
        link_proxy_secret,
        draft_locks,
        db_pool_manager,
        server_db,
        fetch,
        admin,
        office_preview,
        mcp,
    } = svc;
    let key_extractor = RealIpKeyExtractor { rule: ClientIpRule::from_config(&config) };

    // Rate-limit login routes: replenish 1 token every 12 s, burst of 5.
    let passkey_governor = GovernorConfigBuilder::default()
        .key_extractor(key_extractor.clone())
        .period(Duration::from_secs(12))
        .burst_size(5)
        .finish()
        .expect("valid governor config");

    let login_governor = GovernorConfigBuilder::default()
        .key_extractor(key_extractor.clone())
        .period(Duration::from_secs(12))
        .burst_size(5)
        .finish()
        .expect("valid governor config");

    // Password change verifies the current password over IMAP, so it gets
    // the same per-IP limit as login against guessing with a stolen session.
    let password_governor = GovernorConfigBuilder::default()
        .key_extractor(key_extractor.clone())
        .period(Duration::from_secs(12))
        .burst_size(5)
        .finish()
        .expect("valid governor config");

    // OAuth for AI agents (crate::mcp::oauth): clients register themselves
    // without any authentication, so few registrations per address (a
    // burst of 5, then one every 10 minutes; an MCP client registers once
    // per connection); the authorization, token and revocation endpoints more.
    let oauth_register_governor = GovernorConfigBuilder::default()
        .key_extractor(key_extractor.clone())
        .period(Duration::from_secs(600))
        .burst_size(5)
        .finish()
        .expect("valid governor config");
    let oauth_governor = GovernorConfigBuilder::default()
        .key_extractor(key_extractor.clone())
        .period(Duration::from_secs(2))
        .burst_size(30)
        .finish()
        .expect("valid governor config");

    // Public passkey login routes (rate-limited + CSRF, no auth_guard).
    let public_passkey = Router::new()
        .route("/mfa/passkey/login/begin", post(mfa::passkey_login_begin))
        .route("/mfa/passkey/login/complete", post(mfa::passkey_login_complete))
        .layer(middleware::from_fn(csrf_protection))
        .layer(GovernorLayer::new(passkey_governor));

    // Public auth route: GovernorLayer (outermost) -> CSRF -> handler.
    let public_auth = Router::new()
        .route("/login", post(auth::login))
        // DEMO_MODE: sign in to the shared demo account (404 otherwise).
        .route("/demo", post(crate::demo::demo_login))
        .layer(middleware::from_fn(csrf_protection))
        .layer(GovernorLayer::new(login_governor));

    // First-run setup (routes/setup.rs): the status for the sign-in page,
    // and making the first administrator: GovernorLayer -> CSRF -> handler.
    let setup_governor = GovernorConfigBuilder::default()
        .key_extractor(key_extractor.clone())
        .period(Duration::from_secs(12))
        .burst_size(5)
        .finish()
        .expect("valid governor config");
    let setup_routes = Router::new().route(
        "/setup",
        get(setup::status).merge(
            post(setup::create_admin)
                .layer::<_, std::convert::Infallible>(middleware::from_fn(csrf_protection))
                .layer::<_, std::convert::Infallible>(GovernorLayer::new(setup_governor)),
        ),
    );

    // Browser-bound routes (no auth_guard, no rate limit).
    // These routes only need the browser cookie, not full auth.
    let browser_routes = Router::new()
        .route("/accounts", get(auth::list_accounts))
        .route("/accounts/{id}", delete(auth::remove_account).layer(middleware::from_fn(csrf_protection)));

    // What a user who must choose a new password may still use: the session
    // (the app shell asks for it) and signing out. The password route below.
    let password_change_allowed = Router::new()
        .route("/session", get(auth::get_session))
        .route("/logout", post(auth::logout))
        .layer(middleware::from_fn(auth_guard_allow_password_change))
        .layer(middleware::from_fn(csrf_protection));

    // Protected auth routes (auth_guard + CSRF).
    let protected_auth = Router::new()
        .route("/sessions", get(sessions::list_sessions))
        .route("/sessions/sign-out-others", post(sessions::revoke_other_sessions))
        .route("/sessions/{id}", delete(sessions::revoke_session))
        .layer(middleware::from_fn(auth_guard))
        .layer(middleware::from_fn(csrf_protection));

    // Password change: GovernorLayer (outermost) -> CSRF -> auth_guard -> handler.
    let password_auth = Router::new()
        .route("/password", post(auth::change_password))
        .layer(middleware::from_fn(auth_guard_allow_password_change))
        .layer(middleware::from_fn(csrf_protection))
        .layer(GovernorLayer::new(password_governor));

    let auth_router = Router::new()
        .merge(public_passkey)
        .merge(public_auth)
        .merge(browser_routes)
        .merge(password_change_allowed)
        .merge(protected_auth)
        .merge(password_auth);

    // Administration: CSRF -> auth_guard -> RAVE_ADMINS -> recent re-auth.
    // Re-authentication checks a password over IMAP: limited per IP as login.
    let reauth_governor = GovernorConfigBuilder::default()
        .key_extractor(key_extractor.clone())
        .period(Duration::from_secs(12))
        .burst_size(5)
        .finish()
        .expect("valid governor config");
    let admin_reauth = Router::new()
        .route("/reauth", post(admin::reauth))
        .layer(middleware::from_fn(admin::admin_guard))
        .layer(middleware::from_fn(auth_guard))
        .layer(middleware::from_fn(csrf_protection))
        .layer(GovernorLayer::new(reauth_governor));
    let admin_router = Router::new()
        .route("/users", get(admin::list_users).post(admin::add_user))
        .route("/users/{login}/reset-password", post(admin::reset_password))
        .route("/users/{login}/reset-two-step", post(admin::reset_two_step))
        .route("/users/{login}/disable", post(admin::disable_user))
        .route("/users/{login}/enable", post(admin::enable_user))
        .route("/users/{login}/files-quota", put(admin::set_files_quota))
        .route("/users/{login}/export", post(admin::start_export))
        .route("/users/{login}/delete", post(admin::delete_user))
        .route("/users/{login}/restore", post(admin::restore_user))
        .route("/users/{login}/purge", post(admin::purge_user))
        // A plain link (the download goes straight to disk), so no CSRF
        // header: the one-time ticket from `start_export` stands in for it.
        .route("/exports/{token}", get(admin::download_export))
        .route("/log", get(admin::admin_log))
        .layer(middleware::from_fn(admin::require_recent_auth))
        .layer(middleware::from_fn(admin::require_two_step_session))
        .layer(middleware::from_fn(admin::admin_guard))
        .layer(middleware::from_fn(auth_guard))
        .layer(middleware::from_fn(csrf_protection))
        .merge(admin_reauth);

    // Settings → Security. Changing how one signs in (a factor enrolled or
    // removed, passkey-only) needs a re-authentication within ten minutes
    // (`POST /api/mfa/reauth`, limited per IP as login: it checks the
    // password over IMAP). Starting a passkey ceremony is limited per IP too.
    let mfa_reauth_governor = GovernorConfigBuilder::default()
        .key_extractor(key_extractor.clone())
        .period(Duration::from_secs(12))
        .burst_size(5)
        .finish()
        .expect("valid governor config");
    let ceremony_governor = GovernorConfigBuilder::default()
        .key_extractor(key_extractor.clone())
        .period(Duration::from_secs(3))
        .burst_size(20)
        .finish()
        .expect("valid governor config");
    let mfa_reauth = Router::new()
        .route("/mfa/reauth", post(mfa::reauth))
        .layer(middleware::from_fn(auth_guard))
        .layer(middleware::from_fn(csrf_protection))
        .layer(GovernorLayer::new(mfa_reauth_governor));
    let mfa_changes = Router::new()
        .route("/mfa/totp/setup", post(mfa::totp_setup))
        .route("/mfa/totp/confirm", post(mfa::totp_confirm))
        .route("/mfa/totp", delete(mfa::totp_delete))
        .route("/mfa/passkey/register/complete", post(mfa::passkey_register_complete))
        .route("/mfa/passkeys/{id}", delete(mfa::passkey_delete))
        .route("/mfa/settings/passkey-only", put(mfa::passkey_only_set))
        .route("/mfa/second-factor/register/complete", post(mfa::second_factor_register_complete))
        .route("/mfa/second-factor/keys/{id}", delete(mfa::second_factor_delete))
        .layer(middleware::from_fn(admin::require_recent_auth))
        .layer(middleware::from_fn(auth_guard))
        .layer(middleware::from_fn(csrf_protection));
    let mfa_ceremonies = Router::new()
        .merge(
            Router::new()
                .route("/mfa/passkey/register/begin", post(mfa::passkey_register_begin))
                .route("/mfa/second-factor/register/begin", post(mfa::second_factor_register_begin))
                .layer(middleware::from_fn(admin::require_recent_auth)),
        )
        .route("/mfa/second-factor/challenge", post(mfa::second_factor_challenge))
        .layer(middleware::from_fn(auth_guard))
        .layer(middleware::from_fn(csrf_protection))
        .layer(GovernorLayer::new(ceremony_governor));

    // Protected data routes (auth_guard + CSRF).
    let protected_data = Router::new()
        .route(
            "/folders",
            get(folders::list_folders).post(folder_mgmt::create_folder),
        )
        .route(
            "/folders/{name}",
            patch(folder_mgmt::rename_folder).delete(folder_mgmt::delete_folder),
        )
        .route(
            "/folders/{name}/subscribe",
            patch(folder_mgmt::subscribe_folder),
        )
        .route("/folders/{folder}/messages", get(messages::list_messages))
        .route("/folders/{folder}/years", get(messages::list_folder_years))
        .route("/folders/{folder}/sources", get(messages::list_folder_sources))
        .route("/folders/mark-all-read", post(messages::mark_all_folders_read))
        .route("/folders/oldest-unread", post(messages::oldest_unread))
        .route("/folders/{folder}/mark-all-read", post(messages::mark_all_read))
        .route("/folders/{folder}/empty", post(messages::empty_folder))
        .route("/messages/by-message-id", post(messages::get_message_by_message_id))
        .route("/messages/{folder}/{uid}/report-spam", post(spam::report_spam_handler))
        .route("/messages/{folder}/{uid}/report-ham", post(spam::report_ham_handler))
        .route("/messages/{folder}/{uid}/unsubscribe", post(messages::unsubscribe::unsubscribe))
        .route(
            "/messages/{folder}/{uid}/sender-trust",
            post(messages::sender_trust::trust_server).delete(messages::sender_trust::untrust_server),
        )
        .route("/messages/{folder}/{uid}", get(messages::get_message))
        .route("/messages/{folder}/{uid}/raw", get(messages::raw::download_raw))
        // Export as mbox: prepared by the POST, downloaded by a plain link
        // (no CSRF header; the one-time ticket stands in for it).
        .route("/export/mbox", post(messages::mbox::start_mbox_export))
        .route("/export/mbox/{token}", get(messages::mbox::download_mbox_export))
        .route("/messages/{folder}/{uid}/thread", get(messages::get_thread))
        .route("/messages/{folder}/conversations", post(messages::conversation_uids))
        .route(
            "/messages/{folder}/{uid}/invite",
            get(messages::invite::get_invite).post(messages::invite::reply_invite),
        )
        .route(
            "/messages/{folder}/{uid}/flags",
            patch(messages::update_flags),
        )
        .route(
            "/messages/{folder}/flags/bulk",
            patch(messages::bulk_update_flags),
        )
        .route(
            "/messages/{folder}/{uid}/attachments/{attachment_id}",
            get(messages::download_attachment),
        )
        .route(
            "/messages/{folder}/{uid}/attachments/{attachment_id}/preview.pdf",
            get(messages::office_preview::preview_pdf),
        )
        // HEIC/HEIF pictures as JPEG (capability heic_preview).
        .route(
            "/messages/{folder}/{uid}/attachments/{attachment_id}/preview.jpg",
            get(messages::heic_preview::preview_jpg),
        )
        // A picture's, HEIC photo's or PDF's thumbnail (Files → Mail attachments, #115).
        .route(
            "/messages/{folder}/{uid}/attachments/{attachment_id}/thumb",
            get(messages::attachment_thumb::thumb),
        )
        // Files (#79): 404 FILES_DISABLED unless FILES_ENABLED (checked inside).
        .route(
            "/messages/{folder}/{uid}/attachments/{attachment_id}/save-to-files",
            post(files::save_attachment).layer(axum::extract::DefaultBodyLimit::max(crate::files::image_edit::REQUEST_LIMIT)),
        )
        // A picture in a message's text (image proxy or data: URI).
        .route(
            "/messages/{folder}/{uid}/images/save-to-files",
            post(files::save_body_image).layer(axum::extract::DefaultBodyLimit::max(files::BODY_IMAGE_REQUEST_LIMIT)),
        )
        .route(
            "/inline/{key}/{part}/{name}",
            get(messages::inline_image::inline_image),
        )
        .route("/messages/move", post(messages::move_message_handler))
        .route("/messages/move/bulk", post(messages::bulk_move_messages))
        .route("/snooze", get(snooze::list_snoozes).post(snooze::snooze_messages))
        .route("/snooze/unsnooze", post(snooze::unsnooze_messages))
        .route("/mute", get(mute::list_muted).post(mute::mute_conversations))
        .route("/mute/unmute", post(mute::unmute_conversations))
        .route("/follow-ups", get(follow_up::list_follow_ups).post(follow_up::add_follow_up))
        .route("/follow-ups/{id}", delete(follow_up::remove_follow_up))
        // A signed or encrypted message carries its attachments in the request.
        .route(
            "/messages/send",
            post(send::send_message_handler).layer(axum::extract::DefaultBodyLimit::max(send::PGP_REQUEST_LIMIT)),
        )
        .route("/messages/pgp-body", post(send::pgp_body_handler))
        .route(
            "/outbox",
            get(outbox::list_handler)
                .post(outbox::enqueue_handler)
                .layer(axum::extract::DefaultBodyLimit::max(send::PGP_REQUEST_LIMIT)),
        )
        .route("/outbox/{id}", delete(outbox::delete_handler))
        .route("/outbox/{id}/retry", post(outbox::retry_handler))
        .route("/outbox/{id}/send-now", post(outbox::send_now_handler))
        .route(
            "/messages/{folder}/{uid}",
            delete(messages::delete_message_handler),
        )
        .route(
            "/messages/{folder}/delete/bulk",
            post(messages::bulk_delete_messages),
        )
        .route("/drafts/reply-for", post(drafts::get_reply_draft_handler))
        .route("/drafts/{uuid}", post(drafts::save_draft_handler))
        .route("/drafts/{uuid}", delete(drafts::delete_draft_handler))
        .route(
            "/drafts/{uuid}/attachments",
            // axum takes 2 MB by default; one file up to MAX_ATTACHMENT_SIZE a request.
            post(attachments::upload_attachment)
                .layer(axum::extract::DefaultBodyLimit::max(attachments::MAX_UPLOAD_BODY))
                .get(attachments::list_attachments),
        )
        .route(
            "/drafts/{uuid}/attachments/{attachment_id}",
            delete(attachments::delete_attachment),
        )
        .route(
            "/drafts/{uuid}/attachments/{attachment_id}/content",
            get(attachments::get_attachment_content),
        )
        .route("/search", post(search::search_messages))
        .route("/search/all", get(search_all::search_all))
        .route(
            "/search/recent",
            get(recent_searches::get_recent).post(recent_searches::add_recent),
        )
        .route("/search/recent/remove", post(recent_searches::remove_recent))
        .route(
            "/search/saved",
            get(saved_searches::get_saved).post(saved_searches::create_saved),
        )
        .route(
            "/search/saved/{id}",
            put(saved_searches::update_saved).delete(saved_searches::delete_saved),
        )
        .route("/templates", get(templates::get_templates).post(templates::create_template))
        .route(
            "/templates/{id}",
            put(templates::update_template).delete(templates::delete_template),
        )
        .route(
            "/contact-groups",
            get(contact_groups::list_groups_handler).post(contact_groups::create_group_handler),
        )
        .route(
            "/contact-groups/{id}",
            put(contact_groups::update_group_handler).delete(contact_groups::delete_group_handler),
        )
        .route(
            "/contact-groups/{id}/members",
            get(contact_groups::list_members_handler).post(contact_groups::add_member_handler),
        )
        .route(
            "/contact-groups/{id}/members/{contact_id}",
            delete(contact_groups::remove_member_handler),
        )
        .route(
            "/tags",
            get(tags::list_tags_handler).post(tags::create_tag_handler),
        )
        .route("/tags/sidebar", put(tag_admin::sidebar_handler))
        .route(
            "/tags/{id}",
            put(tags::update_tag_handler).delete(tags::delete_tag_handler),
        )
        .route("/tags/{id}/merge", post(tag_admin::merge_handler))
        .route("/tags/{id}/restore", post(tag_admin::restore_handler))
        .route(
            "/folders/{folder}/archive-as-tags",
            get(tag_admin::archive_preview_handler).post(tag_admin::archive_start_handler),
        )
        .route("/tag-jobs", get(tag_admin::list_jobs_handler))
        .route("/tag-jobs/{id}", delete(tag_admin::delete_job_handler))
        .route("/tag-jobs/{id}/cancel", post(tag_admin::cancel_job_handler))
        .route("/tag-jobs/{id}/resume", post(tag_admin::resume_job_handler))
        .route("/tag-jobs/{id}/undo", post(bulk_jobs::undo_handler))
        .route("/bulk-jobs", post(bulk_jobs::start_handler))
        .route("/bulk-jobs/count", post(bulk_jobs::count_handler))
        .route(
            "/tags/{id}/messages",
            post(tags::tag_message_handler).get(tags::list_tag_messages_handler),
        )
        .route(
            "/tags/{id}/messages/bulk",
            post(tags::bulk_tag_handler),
        )
        .route(
            "/tags/{id}/messages/{folder}/{uid}",
            delete(tags::untag_message_handler),
        )
        .route(
            "/messages/{folder}/{uid}/tags",
            get(tags::get_message_tags_handler),
        )
        .route(
            "/contacts",
            get(contacts::list_contacts_handler).post(contacts::create_contact_handler),
        )
        .route("/contacts/export", get(contacts::export_contacts_handler))
        .route("/contacts/books", get(contacts::books_handler))
        .route("/contacts/google/{account}", put(contacts::set_google_handler))
        .route("/contacts/google/{account}/summary", delete(contacts::dismiss_google_summary_handler))
        .route("/contacts/photos", get(contacts::photos_handler))
        .route("/contacts/{id}/photo", get(contacts::photo_handler))
        .route("/contacts/{id}/favorite", put(contacts::favorite_handler))
        .route("/contacts/import", post(contacts::import_contacts_handler))
        .route("/contacts/import-cards", post(contacts::import_cards_handler))
        .route("/contacts/duplicates", get(contact_merge::duplicates_handler))
        .route("/contacts/duplicates/dismiss", post(contact_merge::dismiss_handler).delete(contact_merge::undismiss_handler))
        .route("/contacts/merge", post(contact_merge::merge_handler))
        .route("/contacts/merge/all", post(contact_merge::merge_all_handler))
        .route("/contacts/link", post(contact_merge::link_handler))
        .route("/contacts/people/{id}", delete(contact_merge::unlink_handler))
        .route("/contacts/people/{id}/primary", put(contact_merge::primary_handler))
        .route("/contacts/merge/preview", get(contact_merge::preview_handler))
        .route("/contacts/merges", get(contact_merge::merges_handler))
        .route("/contacts/merges/{id}/undo", post(contact_merge::undo_handler))
        .route("/contacts/settings", get(contact_merge::settings_handler).put(contact_merge::put_settings_handler))
        .route("/contacts/chat-suggestions", get(contact_merge::chat_suggestions_handler))
        .route("/contacts/chat-suggestions/link", post(contact_merge::chat_link_handler))
        .route(
            "/contacts/chat-suggestions/dismiss",
            post(contact_merge::chat_dismiss_handler).delete(contact_merge::chat_undismiss_handler),
        )
        .route("/contacts/chat-links/{id}/undo", post(contact_merge::chat_link_undo_handler))
        .route(
            "/contacts/autocomplete/all",
            get(contacts::autocomplete_all_handler),
        )
        .route(
            "/contacts/autocomplete",
            get(contacts::autocomplete_handler),
        )
        .route(
            "/contacts/{id}",
            get(contacts::get_contact_handler).delete(contacts::delete_contact_handler),
        )
        .route(
            "/contacts/{id}/export",
            get(contacts::export_single_contact_handler),
        )
        .route(
            "/identities",
            get(identities::list_identities_handler).post(identities::create_identity_handler),
        )
        .route(
            "/identities/smtp/test",
            post(identity_smtp::test),
        )
        .route("/identities/{id}/smtp", put(identity_smtp::save))
        .route(
            "/identities/{id}",
            get(identities::get_identity_handler)
                .put(identities::update_identity_handler)
                .delete(identities::delete_identity_handler),
        )
        .route("/avatars", get(avatars::lookup))
        .route("/avatars/img/{key}", get(avatars::image))
        .route("/relay-senders", get(relay_senders::list))
        .route(
            "/settings/display",
            get(display_preferences::get_display_preferences)
                .put(display_preferences::update_display_preferences),
        )
        .route(
            "/settings/remote-images",
            get(remote_images::get_settings).put(remote_images::update_settings),
        )
        .route("/settings/remote-images/senders", post(remote_images::add_sender))
        .route(
            "/settings/notifications",
            get(notification_preferences::get_notification_preferences)
                .put(notification_preferences::update_notification_preferences),
        )
        .route(
            "/calendar/events",
            get(calendar::list_events).post(calendar::create_event),
        )
        .route(
            "/calendar/events/import-ics",
            post(calendar::import_ics),
        )
        .route(
            "/calendar/events/{id}",
            get(calendar::get_event)
                .put(calendar::update_event)
                .delete(calendar::delete_event),
        )
        .route("/calendar/events/{id}/details", get(calendar::event_details))
        .route("/calendar/events/{id}/respond", post(calendar::respond))
        .route("/calendar/google", get(google_calendar::list))
        .route("/calendar/google/connect", get(google_calendar::connect))
        .route("/calendar/google/calendars", put(google_calendar::select))
        .route("/calendar/google/sync", post(google_calendar::sync_now))
        .route("/calendar/google/accounts/{id}", delete(google_calendar::disconnect))
        .route(
            "/calendar/subscriptions",
            get(calendar_subscriptions::list).post(calendar_subscriptions::create),
        )
        .route(
            "/calendar/subscriptions/{id}",
            put(calendar_subscriptions::update).delete(calendar_subscriptions::remove),
        )
        .route("/calendar/subscriptions/{id}/refresh", post(calendar_subscriptions::refresh))
        .route("/calendar/caldav", get(calendar_caldav::list).post(calendar_caldav::create))
        .route("/calendar/caldav/probe", post(calendar_caldav::probe))
        .route("/calendar/caldav/{id}", put(calendar_caldav::update).delete(calendar_caldav::remove))
        .route("/calendar/caldav/{id}/refresh", post(calendar_caldav::refresh))
        .route("/calendar/caldav/{id}/contacts", put(calendar_caldav::set_contacts))
        .route("/calendar/caldav/{id}/books/{book}", put(calendar_caldav::set_book))
        .route("/calendar/caldav/{id}/calendars", put(calendar_caldav::set_calendars))
        .route("/calendar/caldav/{id}/tasks", put(calendar_caldav::set_tasks))
        .route("/calendar/caldav/{id}/task-lists/{list}", put(calendar_caldav::set_task_list))
        .route("/tasks", get(tasks::list_tasks).post(tasks::create_task))
        .route("/tasks/lists", get(tasks::lists).post(tasks::create_list))
        .route("/tasks/lists/{id}", put(tasks::update_list).delete(tasks::delete_list))
        .route("/tasks/lists/{id}/board", get(tasks::get_board).put(tasks::put_board))
        .route("/tasks/lists/{id}/labels", put(task_marks::put_labels))
        .route("/tasks/lists/{id}/milestones", put(task_marks::put_milestones))
        .route("/tasks/lists/{id}/release", post(task_marks::release))
        .route("/tasks/google/{account}", put(tasks::set_google))
        .route("/tasks/google/{account}/lists/{list}", put(tasks::set_google_list))
        .route("/tasks/{id}", patch(tasks::update_task).delete(tasks::delete_task))
        .route("/tasks/{id}/mail", get(tasks::task_mail))
        .route("/tasks/{id}/place", put(tasks::place_task))
        .route("/tasks/{id}/comments", get(task_comments::list).post(task_comments::add))
        .route("/tasks/{id}/comments/thread", post(task_comments::thread))
        .route("/tasks/{id}/comments/{comment}", delete(task_comments::delete))
        .route("/tasks/{id}/history", get(task_comments::history))
        .route("/tasks/lists/{id}/notify", get(task_comments::get_notify).put(task_comments::set_notify))
        .route("/tasks/{id}/seen", post(task_seen::card_seen))
        .route("/tasks/lists/{id}/seen", post(task_seen::board_seen))
        .route("/tasks/lists/{id}/visit", post(task_seen::board_visit))
        .route("/tasks/lists/{id}/activity", get(task_comments::activity))
        .route("/calendar/caldav/{id}/calendars/{cal}", put(calendar_caldav::update_calendar))
        .route("/calendar/microsoft", get(calendar_graph::list))
        .route("/calendar/microsoft/{id}", delete(calendar_graph::remove))
        .route("/calendar/microsoft/{id}/refresh", post(calendar_graph::refresh))
        .route("/calendar/microsoft/{id}/calendars/{cal}", put(calendar_graph::update_calendar))
        .route(
            "/calendar/settings",
            get(calendar::get_calendar_settings)
                .put(calendar::update_calendar_settings),
        )
        .route(
            "/calendar/meeting-templates",
            get(calendar::list_meeting_templates)
                .post(calendar::create_meeting_template),
        )
        .route(
            "/calendar/meeting-templates/{id}",
            delete(calendar::delete_meeting_template),
        )
        .route("/filters", get(filters::list_filters_handler).post(filters::create_filter_handler))
        .route("/filters/reorder", put(filters::reorder_filters_handler))
        .route("/filters/apply", post(filters::apply_filters_handler))
        .route("/filters/junk-sender", post(filters::junk_sender_handler))
        .route(
            "/filters/suggestions",
            get(filter_suggestions::get_settings).put(filter_suggestions::set_settings),
        )
        .route("/filters/suggestions/dismissed", post(filter_suggestions::dismiss))
        .route("/filters/suggestions/dismissed/remove", post(filter_suggestions::undismiss))
        .route("/push/key", get(push::key_handler))
        .route("/push/subscribe", post(push::subscribe_handler))
        .route("/push/unsubscribe", post(push::unsubscribe_handler))
        .route("/push/test", post(push::test_handler))
        .route("/push/devices", get(sessions::list_push_devices))
        .route("/push/devices/{id}", delete(sessions::remove_push_device))
        .route("/push/native", post(push::native_register_handler))
        .route("/push/native/{device_id}", delete(push::native_remove_handler))
        .route("/status", get(status::get_status))
        .route("/search/rebuild", post(status::rebuild_search_index))
        .route("/status/reclaim", post(status::reclaim_space))
        .route("/filters/{id}", put(filters::update_filter_handler).delete(filters::delete_filter_handler))
        .route("/settings/vacation", get(vacation::get_vacation_handler).put(vacation::update_vacation_handler))
        .route("/settings/auto-empty", get(auto_empty::get_settings).put(auto_empty::update_settings))
        .route("/settings/auto-empty/preview", get(auto_empty::preview))
        .route("/fetch-accounts", get(fetch_accounts::list).post(fetch_accounts::create))
        .route("/fetch-accounts/test", post(fetch_accounts::test_connection))
        .route("/fetch-accounts/autoconfig", get(fetch_accounts::autoconfig))
        .route("/fetch-accounts/oauth/{provider}/start", post(fetch_accounts::oauth_start))
        .route("/fetch-accounts/{id}", put(fetch_accounts::update).delete(fetch_accounts::remove))
        .route("/fetch-accounts/{id}/send", put(fetch_accounts::send))
        .route("/fetch-accounts/{id}/fetch", post(fetch_accounts::fetch_now))
        .route("/fetch-accounts/{id}/cleanup", post(fetch_accounts::cleanup))
        .route("/fetch-accounts/{id}/trash-folders", get(fetch_accounts::trash_folders))
        .route("/fetch-accounts/{id}/trash-folder", put(fetch_accounts::set_trash_folder))
        .route("/fetch-accounts/{id}/colour", put(fetch_accounts::set_colour))
        .route("/fetch-accounts/{id}/import", get(fetch_accounts::import_status))
        .route("/fetch-accounts/{id}/import/estimate", post(fetch_accounts::import_estimate))
        .route("/fetch-accounts/{id}/import/start", post(fetch_accounts::import_start))
        .route("/fetch-accounts/{id}/import/stop", post(fetch_accounts::import_stop))
        .route("/fetch-accounts/{id}/import/source-cleanup", get(fetch_accounts::source_cleanup_view))
        .route("/fetch-accounts/{id}/import/source-cleanup/start", post(fetch_accounts::source_cleanup_start))
        .route("/fetch-accounts/{id}/import/source-cleanup/stop", post(fetch_accounts::source_cleanup_stop))
        .route("/quota", get(quota::get_quota))
        .route("/account/export-notice", get(export_notice::get_notice))
        .route("/account/export-notice/dismiss", post(export_notice::dismiss_notice))
        .route("/pgp/keys", get(pgp::list_keys).post(pgp::store_key))
        .route("/pgp/keys/{id}", get(pgp::get_key).delete(pgp::delete_key))
        .route("/pgp/keys/{id}/identity", put(pgp::assign_identity))
        .route("/pgp/wkd", get(pgp::wkd_lookup))
        .route("/mfa/status", get(mfa::status))
        .route("/mfa/passkeys", get(mfa::passkey_list))
        .route("/mfa/second-factor/keys", get(mfa::second_factor_list))
        .route("/tokens", get(app_tokens::list_tokens).post(app_tokens::create_token))
        .route("/tokens/{id}", patch(app_tokens::update_token).delete(app_tokens::revoke_token))
        .route("/mcp/audit", get(crate::mcp::audit_log))
        // The consent dialog for an app connecting with OAuth (crate::mcp::oauth).
        .route("/oauth/consent", get(crate::mcp::oauth::consent_info).post(crate::mcp::oauth::consent))
        .route("/webhooks", get(webhooks::list).post(webhooks::create))
        .route("/webhooks/{id}", patch(webhooks::update).delete(webhooks::remove))
        .route("/webhooks/{id}/secret", post(webhooks::rotate_secret))
        .route("/webhooks/{id}/test", post(webhooks::test))
        .route("/webhooks/{id}/deliveries", get(webhooks::deliveries))
        .route("/webhooks/{id}/deliveries/{event_id}/redeliver", post(webhooks::redeliver))
        .layer(middleware::from_fn(auth_guard))
        .layer(middleware::from_fn(csrf_protection));

    // WebSocket route — auth is handled inside the handler via cookie,
    // so it bypasses CSRF and auth_guard middleware.
    let ws_route = Router::new()
        .route("/ws", get(crate::realtime::ws::ws_handler));

    // Files (#79): session and CSRF as the other data routes, and 404
    // FILES_DISABLED unless FILES_ENABLED. Uploads and saves stream to disk
    // and check FILES_MAX_UPLOAD_MB and the quota themselves, so the body
    // limit is off on those two.
    let files_routes = Router::new()
        .route("/files", get(files::list).post(files::upload).layer(axum::extract::DefaultBodyLimit::disable()))
        .route("/files/folders", post(files::create_folder))
        .route("/files/new", post(files::create_new))
        .route("/files/search", get(files::search))
        .route("/files/usage", get(files::usage))
        .route("/files/trash", get(files::trash_list))
        .route("/files/trash/empty", post(files::empty_trash))
        .route("/files/sources/mail-attachments", get(files::list_mail_attachments))
        .route("/files/sources/chat-files", get(files_chat::list))
        .route("/files/sources/chat-files/save", post(files::save_chat_file))
        .route("/files/sources/immich/account", get(files_immich::account).put(files_immich::connect).delete(files_immich::disconnect))
        .route("/files/sources/immich/assets", get(files_immich::assets))
        .route("/files/sources/immich/albums", get(files_immich::albums))
        .route("/files/sources/immich/assets/{id}/thumb", get(files_immich::thumb))
        .route("/files/sources/immich/assets/{id}/original", get(files_immich::original))
        .route("/files/sources/immich/save", post(files_immich::save))
        .route("/files/import", get(files_import::list))
        .route("/files/import/drive", post(files_import::start_drive))
        .route("/files/import/takeout", post(files_import::takeout).layer(axum::extract::DefaultBodyLimit::disable()))
        .route("/files/import/{id}", axum::routing::delete(files_import::delete))
        .route("/files/import/{id}/stop", post(files_import::stop))
        .route("/files/import/{id}/resume", post(files_import::resume))
        // Sharing (#118): public links, shares with users, Shared with me.
        .route("/files/sharing", get(files_share::shared_by_me))
        .route("/files/shared-with-me", get(files_share::shared_with_me))
        .route("/files/shared-with-me/{share}", get(files_share::shared_folder))
        .route("/files/shared-with-me/{share}/content", get(files_share::shared_content))
        .route("/files/links/{link}", axum::routing::delete(files_share::revoke_link))
        .route("/files/shares/{share}", axum::routing::delete(files_share::remove_share))
        .route("/files/{id}/sharing", get(files_share::item_sharing))
        .route("/files/{id}/links", post(files_share::create_link))
        .route("/files/{id}/shares", post(files_share::create_share))
        .route("/files/{id}", get(files::get).patch(files::patch).delete(files::delete))
        .route("/files/{id}/content", get(files::content).put(files::put_content).layer(axum::extract::DefaultBodyLimit::disable()))
        .route("/files/{id}/preview.pdf", get(files::preview_pdf))
        .route("/files/{id}/preview.jpg", get(files::preview_jpg))
        .route("/files/{id}/thumb", get(files::thumb))
        .route("/files/{id}/image-edit", post(files::image_edit).layer(axum::extract::DefaultBodyLimit::max(crate::files::image_edit::REQUEST_LIMIT)))
        .route("/files/{id}/restore", post(files::restore))
        .route("/files/{id}/versions", get(files::versions))
        .route("/files/{id}/versions/{v}/restore", post(files::restore_version))
        .route("/files/{id}/versions/{v}/pin", put(files::pin_version))
        .route("/files/{id}/tags/{tag_id}", put(files::add_tag).delete(files::remove_tag))
        .layer(middleware::from_fn(files::guard))
        .layer(middleware::from_fn(auth_guard))
        .layer(middleware::from_fn(csrf_protection));

    // Notes (crate::notebook): session and CSRF as the other data routes, and
    // 404 NOTEBOOK_DISABLED unless NOTES_ENABLED (never in the demo).
    // Attachment uploads and Trilium imports stream to disk and check
    // FILES_MAX_UPLOAD_MB themselves.
    let notebook_routes = Router::new()
        .route("/notebook/tree", get(notebook::tree))
        .route("/notebook/titles", get(notebook::titles))
        .route("/notebook/templates", get(notebook::templates))
        .route("/notebook/search", get(notebook::search))
        .route("/notebook/notes", post(notebook::create).layer(axum::extract::DefaultBodyLimit::max(notebook::NOTE_REQUEST_LIMIT)))
        .route(
            "/notebook/notes/{id}",
            get(notebook::get).patch(notebook::patch).delete(notebook::delete).layer(axum::extract::DefaultBodyLimit::max(notebook::NOTE_REQUEST_LIMIT)),
        )
        .route("/notebook/notes/{id}/clone", post(notebook::clone))
        .route("/notebook/notes/{id}/restore", post(notebook::restore))
        .route("/notebook/notes/{id}/backlinks", get(notebook::backlinks))
        .route("/notebook/notes/{id}/tags/{tag_id}", put(notebook::add_tag).delete(notebook::remove_tag))
        .route("/notebook/notes/{id}/revisions", get(notebook::revisions))
        .route("/notebook/notes/{id}/revisions/{rev}", get(notebook::revision))
        .route("/notebook/notes/{id}/revisions/{rev}/restore", post(notebook::restore_revision))
        .route("/notebook/notes/{id}/revisions/{rev}/pin", put(notebook::pin_revision))
        .route("/notebook/notes/{id}/attachments", post(notebook::upload_attachment).layer(axum::extract::DefaultBodyLimit::disable()))
        .route("/notebook/notes/{id}/attachments/from", post(notebook::attach_from))
        .route("/notebook/attachments/{id}", get(notebook::attachment).delete(notebook::delete_attachment))
        .route("/notebook/attachments/{id}/preview.pdf", get(notebook::attachment_preview_pdf))
        .route("/notebook/entries/{entry}", axum::routing::patch(notebook::patch_entry).delete(notebook::remove_entry))
        .route("/notebook/entries/{entry}/move", post(notebook::move_entry))
        .route("/notebook/trash", get(notebook::trash_list))
        .route("/notebook/trash/empty", post(notebook::empty_trash))
        .route("/notebook/day/{date}", get(notebook::day).post(notebook::day_or_create))
        .route("/notebook/days", get(notebook::days))
        .route("/notebook/export", get(notebook::export))
        .route("/notebook/inbox", post(notebook_capture::inbox))
        .route("/notebook/from-mail", post(notebook_capture::from_mail))
        .route("/notebook/mail-link", post(notebook_capture::mail_link))
        .route("/notebook/import", get(notebook::imports))
        .route("/notebook/import/trilium", post(notebook::import_trilium).layer(axum::extract::DefaultBodyLimit::disable()))
        .route("/notebook/import/{id}", get(notebook::import_job).delete(notebook::delete_import))
        .layer(middleware::from_fn(notebook::guard))
        .layer(middleware::from_fn(auth_guard))
        .layer(middleware::from_fn(csrf_protection));

    #[cfg(feature = "stickers")]
    let sticker_routes = Router::new()
        .route("/calendar/stickers", get(stickers::list_stickers))
        .route(
            "/calendar/stickers/{date}",
            put(stickers::put_sticker).delete(stickers::delete_sticker),
        )
        .layer(middleware::from_fn(auth_guard))
        .layer(middleware::from_fn(csrf_protection));

    // Public links to files (#118, routes/files_share.rs): no session, so
    // limited per address; the password more (as sign-in). The unlock is a
    // POST with the CSRF header. Every answer is no-store, no-referrer and
    // noindex.
    let public_files_governor = GovernorConfigBuilder::default()
        .key_extractor(key_extractor.clone())
        .period(Duration::from_millis(500))
        .burst_size(60)
        .finish()
        .expect("valid governor config");
    let public_unlock_governor = GovernorConfigBuilder::default()
        .key_extractor(key_extractor.clone())
        .period(Duration::from_secs(12))
        .burst_size(5)
        .finish()
        .expect("valid governor config");
    let public_files = Router::new()
        .route("/public/files/{token}", get(files_share::public_get))
        .route("/public/files/{token}/content", get(files_share::public_content))
        .route("/public/files/{token}/preview", get(files_share::public_preview))
        .layer(GovernorLayer::new(public_files_governor))
        .merge(
            Router::new()
                .route("/public/files/{token}/unlock", post(files_share::public_unlock))
                .layer(middleware::from_fn(csrf_protection))
                .layer(GovernorLayer::new(public_unlock_governor)),
        )
        .layer(middleware::from_fn(files_share::public_layer));

    let api_router = Router::new()
        .route("/health", get(health::health_check))
        .merge(public_files)
        .merge(setup_routes)
        // Signed, cookie-less (see routes/image_proxy.rs); 404 unless IMAGE_PROXY_ENABLED.
        .route("/img/{user}/{exp}/{sig}/{u}", get(image_proxy::serve))
        // Pictures in notifications: signed per user, picture and a few minutes, cookie-less (crate::push_images).
        .route("/push/img/{token}", get(crate::push_images::serve))
        // Signed the same way; 404 unless LINK_PROXY_ENABLED.
        .route("/link/{user}", get(link_proxy::redirect))
        // Google returns the browser here after login; the user comes from the signed state.
        .route("/calendar/google/callback", get(google_calendar::callback))
        // Microsoft returns the browser here after "Sign in with Microsoft" (Other accounts).
        .route("/fetch-accounts/oauth/microsoft/callback", get(fetch_accounts::oauth_callback))
        // App token (Bearer) instead of a session: no cookies, so no CSRF.
        .route("/badge", get(badge::get_badge))
        .route("/badge/stream", get(badge::badge_stream))
        // AI agents (MCP, Streamable HTTP): an app token with MCP scopes; no
        // cookies, so no CSRF. See crate::mcp.
        .route("/mcp", post(crate::mcp::post).get(crate::mcp::other_method).delete(crate::mcp::other_method))
        // OAuth for MCP clients (crate::mcp::oauth): no session and no
        // cookies (the authorization endpoint only checks the request and
        // sends the browser on to the web app), so no CSRF; limited per address.
        .merge(
            Router::new()
                .route("/oauth/register", post(crate::mcp::oauth::register))
                .layer(GovernorLayer::new(oauth_register_governor)),
        )
        .merge(
            Router::new()
                .route("/oauth/authorize", get(crate::mcp::oauth::authorize))
                .route("/oauth/token", post(crate::mcp::oauth::token))
                .route("/oauth/revoke", post(crate::mcp::oauth::revoke))
                .layer(GovernorLayer::new(oauth_governor)),
        )
        .nest("/auth", auth_router)
        .nest("/admin", admin_router)
        .merge(ws_route)
        .merge(protected_data)
        .merge(files_routes)
        .merge(notebook_routes)
        .merge(mfa_reauth)
        .merge(mfa_changes)
        .merge(mfa_ceremonies);

    #[cfg(feature = "stickers")]
    let api_router = api_router.merge(sticker_routes);

    // Matrix chat (spike): session and CSRF as the other data routes.
    #[cfg(feature = "matrix")]
    let api_router = api_router.merge(
        Router::new()
            .route("/chat/connect/password", post(chat::connect_password))
            .route("/chat/connect/internal", post(chat::connect_internal))
            .route("/chat/state", get(chat::state))
            .route("/chat/bridges", get(chat::bridges))
            .route("/chat/bridges/{id}/login", post(chat::bridge_login_start).get(chat::bridge_login_current))
            .route("/chat/bridges/{id}/login/{login_id}", delete(chat::bridge_login_cancel))
            .route("/chat/bridges/{id}/login/{login_id}/input", post(chat::bridge_login_input))
            .route("/chat/bridges/{id}/logins/{user_login_id}", delete(chat::bridge_logout))
            .route("/chat/bridges/{id}/logins/{user_login_id}/history", get(chat_history::preview))
            .route("/chat/connect", delete(chat::disconnect))
            .route("/chat/crypto/recover", post(chat::recover))
            .route("/chat/crypto/state", get(chat::crypto_state))
            .route("/chat/rooms", get(chat::rooms))
            .route("/chat/rooms/{id}/timeline", get(chat::timeline))
            .route("/chat/rooms/{id}/messages", post(chat::send))
            .route("/chat/rooms/{id}/read", post(chat::read))
            .route("/chat/rooms/{id}/typing", put(chat_typing::typing))
            .route("/chat/rooms/{id}/members", get(chat_compose::members))
            .route("/chat/rooms/{id}/members/{user}", get(chat_profile::profile))
            .route("/chat/rooms/{id}/media/{event_id}", get(chat_media::media))
            .route("/chat/rooms/{id}/media/{event_id}/preview.pdf", get(chat_media::preview_pdf))
            .route("/chat/avatar", get(chat_media::avatar))
            .route(
                "/chat/rooms/{id}/attachments",
                post(chat_media::send_attachment)
                    .layer(axum::extract::DefaultBodyLimit::max(crate::matrix::media::MAX_UPLOAD + crate::matrix::media::MAX_THUMBNAIL + 256 * 1024)),
            )
            .route("/chat/viewing", post(chat::viewing))
            .route("/chat/read-all", post(chat::read_all))
            .route("/chat/connect/discover", post(chat::connect_discover))
            .route("/chat/connect/oauth/start", post(chat::connect_oauth_start))
            .route(
                "/chat/connect/device-code",
                post(chat::connect_device_code_start).get(chat::connect_device_code_status).delete(chat::connect_device_code_cancel),
            )
            .route("/chat/connect/external", delete(chat::disconnect_external))
            .route("/chat/crypto/verify", get(chat::verify_state).post(chat::verify_action))
            .route("/chat/rooms/{id}/events/{event_id}", put(chat_actions::edit).delete(chat_actions::redact))
            .route("/chat/rooms/{id}/events/{event_id}/reactions", post(chat_actions::react).delete(chat_actions::unreact))
            .route("/chat/rooms/{id}/events/{event_id}/forward", post(chat_actions::forward))
            .route("/chat/rooms/{id}/events/{event_id}/follow", post(chat_actions::follow))
            .route("/chat/rooms/{id}/events/{event_id}/source", get(chat_source::source))
            .route("/chat/rooms/{id}/unread", post(chat_actions::unread))
            .route("/chat/messages/remove", post(chat_actions::remove_messages))
            .route("/chat/history", get(chat_history::list).post(chat_history::remove))
            .route("/chat/saved", get(chat_actions::saved).put(chat_actions::save).delete(chat_actions::unsave))
            .route("/chat/rooms/{id}/join", post(chat::join))
            .route("/chat/rooms/{id}/leave", post(chat::leave))
            .route("/chat/search", get(chat_search::search))
            .route("/chat/search/status", get(chat_search::status))
            .route("/chat/keep-deleted", get(chat_kept::get).put(chat_kept::set))
            .route("/chat/kept", delete(chat_kept::purge))
            .route("/chat/rooms/{id}/notify", put(chat_notify::set))
            .route("/chat/direct", post(chat_direct::direct))
            .route("/chat/links", get(chat_links::list).put(chat_links::set))
            .route("/chat/address", post(chat_new::address_preview))
            .route("/chat/address/join", post(chat_new::address_join))
            .route("/chat/people", post(chat_new::people))
            .route("/chat/new", post(chat_new::new_chat))
            .route("/chat/bridges/{id}/capabilities", get(chat_new::bridge_capabilities))
            .route("/chat/bridges/{id}/people", post(chat_new::bridge_people))
            .route("/chat/bridges/{id}/chats", post(chat_new::bridge_chat))
            // Shared task boards (rooms of their own type).
            .route("/tasks/boards", post(boards::create))
            .route("/tasks/boards/invites", get(boards::invites))
            .route("/tasks/boards/invites/{room}/join", post(boards::join))
            .route("/tasks/boards/invites/{room}/decline", post(boards::decline))
            .route("/tasks/lists/{id}/members", get(boards::members).post(boards::invite))
            .route("/tasks/lists/{id}/members/{user}", put(boards::set_role).delete(boards::remove))
            .route("/tasks/lists/{id}/sharing", put(boards::sharing))
            .route("/tasks/lists/{id}/leave", post(boards::leave))
            .route("/tasks/lists/{id}/share", post(boards::share))
            // Slow requests opening a room, with where the time went (#101).
            .layer(middleware::from_fn(crate::matrix::timing::slow_requests))
            .layer(middleware::from_fn(auth_guard))
            .layer(middleware::from_fn(csrf_protection)),
    );
    // The homeserver's redirect back from an external account's sign-in: no
    // session (SameSite=Strict) and no CSRF header; the state and the nonce
    // cookie find and check the sign-in.
    #[cfg(feature = "matrix")]
    let api_router = api_router.route("/chat/connect/oauth/callback", get(chat::connect_oauth_callback));

    // Outermost, after every merge (stickers and chat too): bring back
    // persisted sessions before any route looks them up. Merged after this
    // layer, the chat routes answered "session expired" to the first request
    // after a restart, and the web app then signed the account out.
    let api_router = api_router.layer(middleware::from_fn(crate::auth::middleware::restore_sessions));

    let index_path = Path::new(&config.static_dir).join("index.html");
    let static_service = ServeDir::new(&config.static_dir).fallback(ServeFile::new(index_path));

    // The mail app is exported as mail.html next to a mail/ directory, so ServeDir would
    // redirect /mail to /mail/ and then fall back to the start page, which redirects to
    // /mail again on the client; serve the page itself so a reload keeps the URL (and the
    // view in its hash) as it is.
    let mail_page = Path::new(&config.static_dir).join("mail.html");
    // A public link's page (#118): the web app's share page, which reads the
    // token from the address. no-store, no-referrer, noindex.
    let share_page = Path::new(&config.static_dir).join("share.html");
    let share_routes = Router::new()
        .route_service("/s/{token}", ServeFile::new(&share_page))
        .layer(middleware::from_fn(files_share::public_layer));
    let demo_state = crate::demo::DemoState::new(&config);
    let mut inner = Router::new()
        .nest("/api", api_router)
        .route_service("/mail", ServeFile::new(&mail_page))
        .route_service("/mail/", ServeFile::new(&mail_page))
        .merge(share_routes)
        // Android share sheet; normally answered by the service worker (sw.js).
        .route("/share-target", get(share_target::share_get).post(share_target::share_post))
        // OAuth discovery for MCP clients (crate::mcp::oauth; 404 when off).
        .route("/.well-known/oauth-protected-resource", get(crate::mcp::oauth::protected_resource))
        .route("/.well-known/oauth-protected-resource/api/mcp", get(crate::mcp::oauth::protected_resource))
        .route("/.well-known/oauth-authorization-server", get(crate::mcp::oauth::authorization_server))
        .route("/.well-known/openid-configuration", get(crate::mcp::oauth::authorization_server))
        // Files over WebDAV (crate::webdav): app passwords (Basic), no
        // cookies, so no CSRF; bodies stream to the store (no body limit).
        .route("/dav", axum::routing::any(crate::webdav::handle))
        .route("/dav/", axum::routing::any(crate::webdav::handle))
        .route("/dav/{*rest}", axum::routing::any(crate::webdav::handle).layer(axum::extract::DefaultBodyLimit::disable()))
        // Passkeys in the Android app (asset_links; 404 when passkeys are off).
        .route("/.well-known/assetlinks.json", get(asset_links::asset_links))
        .fallback_service(static_service)
        .layer(middleware::from_fn(static_cache_headers))
        .layer(middleware::from_fn({
            // Only the demo may be framed: its CSP says by whom (itself, and
            // the sites DEMO_FRAME_ANCESTORS names).
            let framing_allowed = demo_state.is_some();
            let csp_enabled = config.csp_enabled;
            move |req, next| deny_framing(framing_allowed, csp_enabled, req, next)
        }))
        .layer(middleware::from_fn({
            let csp = crate::csp::AppCsp::load(&config)
                .map(|c| {
                    let editor = config.office_editor();
                    Arc::new(
                        c.with_frame_ancestors(demo_state.as_ref().and_then(|d| d.frame_ancestors_directive()))
                            .with_frame_src(editor.as_ref().map(|e| e.origin.as_str())),
                    )
                });
            move |req, next| crate::csp::apply(csp.clone(), req, next)
        }));
    // DEMO_MODE: /demo opens the app (the start page signs in by itself), and
    // every request passes the demo's guard (outermost, before the CSP).
    if let Some(state) = demo_state {
        let base = config.base_path.clone().unwrap_or_default();
        inner = inner
            .route("/demo", get(move || async move { axum::response::Redirect::to(&format!("{base}/")) }))
            .layer(middleware::from_fn(move |req, next| crate::demo::guard(state.clone(), req, next)));
    }

    // If BASE_PATH is set (e.g. "/rav"), nest the entire app under that prefix.
    // OAuth discovery by path insertion (RFC 8414 §3.1, RFC 9728 §3.1) is
    // at the host's root, `/.well-known/<kind>/<base>`: routed here too, for
    // a proxy that sends those paths to Rave. So is assetlinks.json, which
    // Android looks for only at the root of the passkeys' domain.
    let router = match config.base_path.as_deref().map(|bp| bp.trim_end_matches('/')) {
        Some(bp) if !bp.is_empty() => Router::new()
            .route("/.well-known/assetlinks.json", get(asset_links::asset_links))
            .route(&format!("/.well-known/oauth-authorization-server{bp}"), get(crate::mcp::oauth::authorization_server))
            .route(&format!("/.well-known/openid-configuration{bp}"), get(crate::mcp::oauth::authorization_server))
            .route(&format!("/.well-known/oauth-protected-resource{bp}/api/mcp"), get(crate::mcp::oauth::protected_resource))
            .nest(bp, inner),
        _ => inner,
    };

    let mut router = router
        .layer(Extension(idle_manager))
        .layer(Extension(sync_worker_manager))
        .layer(Extension(outbox_worker_manager))
        .layer(Extension(event_bus))
        .layer(Extension(smtp_client))
        .layer(Extension(http_client))
        .layer(Extension(search_engine))
        .layer(Extension(imap_client))
        .layer(Extension(store))
        .layer(Extension(transport))
        .layer(Extension(mfa_crypto))
        .layer(Extension(passkey_service))
        .layer(Extension(draft_locks))
        .layer(Extension(db_pool_manager))
        .layer(Extension(server_db))
        .layer(Extension(fetch))
        .layer(Extension(admin))
        .layer(Extension(office_preview))
        .layer(Extension(mcp))
        .layer(Extension(Arc::new(crate::auth::app_tokens::AppTokenState::default())))
        .layer(Extension(config.clone()))
        .layer(compression_layer())
        .layer(TraceLayer::new_for_http());

    if let Some(secret) = link_proxy_secret {
        router = router.layer(Extension(secret));
    }

    if config.environment == "development" {
        router.layer(CorsLayer::permissive())
    } else {
        router
    }
}

#[cfg(test)]
mod tests;

/// gzip or Brotli for API JSON and the web app's files (a message list or a JS
/// chunk shrinks to a fifth or less), chosen by the browser's Accept-Encoding.
/// Not for the WebSocket handshake, images (incl. the image proxy), media,
/// fonts or archives, which are already compressed, nor bodies under 32 bytes.
/// Level 4: Brotli's default (11) costs far too much CPU per request.
fn compression_layer() -> CompressionLayer<impl Predicate> {
    let predicate = DefaultPredicate::new()
        .and(NotForContentType::const_new("video/"))
        .and(NotForContentType::const_new("audio/"))
        .and(NotForContentType::const_new("font/woff"))
        .and(NotForContentType::const_new("application/zip"))
        .and(NotForContentType::const_new("application/gzip"))
        .and(NotForContentType::const_new("application/x-gzip"))
        .and(
            |status: axum::http::StatusCode,
             _: axum::http::Version,
             _: &axum::http::HeaderMap,
             _: &axum::http::Extensions| status != axum::http::StatusCode::SWITCHING_PROTOCOLS,
        );
    CompressionLayer::new()
        .quality(CompressionLevel::Precise(4))
        .compress_when(predicate)
}

/// No page of the web app may be framed by another site: `X-Frame-Options:
/// DENY` on every answer outside the API, on top of the CSP's
/// `frame-ancestors`. With `CSP_ENABLED=false` (which operators use to show
/// Rave in a frame of their own, e.g. a Home Assistant panel) only a page
/// opened with an app's OAuth request (`authorize` in the query, any path
/// or spelling, see `crate::mcp::oauth`) gets it: a site could otherwise lay
/// the consent dialog under its own page and get the user to click Allow.
/// The demo (DEMO_MODE, framed where its CSP says) goes without. A page
/// opened with an authorization request never sends it on as a Referer.
async fn deny_framing(framing_allowed: bool, csp_enabled: bool, req: axum::extract::Request, next: middleware::Next) -> axum::response::Response {
    let consent = req
        .uri()
        .query()
        .is_some_and(|q| url::form_urlencoded::parse(q.as_bytes()).any(|(k, _)| k == "authorize"));
    // Everything but the API, as the CSP (crate::csp::apply): the pages,
    // whatever their content type is said to be.
    let page = !req.uri().path().contains("/api/");
    let mut resp = next.run(req).await;
    // With CSP_ENABLED=false the operator may frame Rave on purpose (a Home
    // Assistant iframe panel): then only the consent page is refused.
    if page && !framing_allowed && (csp_enabled || consent) {
        resp.headers_mut().insert(header::X_FRAME_OPTIONS, axum::http::HeaderValue::from_static("DENY"));
    }
    if consent {
        resp.headers_mut().insert(header::REFERRER_POLICY, axum::http::HeaderValue::from_static("no-referrer"));
    }
    resp
}

/// Cache rules for the web app's files. Hashed build output under `/_next/static/`
/// never changes, so browsers may keep it for good; everything else (the pages,
/// sw.js, the manifest, icons) must be revalidated, or a browser guesses a cache
/// lifetime from Last-Modified and keeps running an old version after a deploy.
async fn static_cache_headers(req: axum::extract::Request, next: middleware::Next) -> axum::response::Response {
    let path = req.uri().path().to_string();
    let mut resp = next.run(req).await;
    if path.contains("/api/") || resp.headers().contains_key(axum::http::header::CACHE_CONTROL) {
        return resp;
    }
    let value = if path.contains("/_next/static/") {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    resp.headers_mut()
        .insert(axum::http::header::CACHE_CONTROL, axum::http::HeaderValue::from_static(value));
    resp
}


#[cfg(test)]
mod extractor_tests {
    use super::*;
    use std::net::SocketAddr;

    fn make_req(socket: Option<&str>, headers: &[(&str, &str)]) -> axum::http::Request<()> {
        let mut builder = axum::http::Request::builder();
        for (name, val) in headers {
            builder = builder.header(*name, *val);
        }
        let mut req = builder.body(()).unwrap();
        if let Some(s) = socket {
            let addr: SocketAddr = s.parse().unwrap();
            req.extensions_mut().insert(ConnectInfo(addr));
        }
        req
    }

    fn trusted() -> RealIpKeyExtractor {
        RealIpKeyExtractor { rule: ClientIpRule::new("10.0.0.1/32,172.28.0.0/24", "") }
    }

    fn with_header(header: &str) -> RealIpKeyExtractor {
        RealIpKeyExtractor { rule: ClientIpRule::new("10.0.0.1/32,172.28.0.0/24", header) }
    }

    fn untrusted() -> RealIpKeyExtractor {
        RealIpKeyExtractor { rule: ClientIpRule::default() }
    }

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    // --- extractor behaviour ---

    #[test]
    fn untrusted_socket_ignores_x_real_ip() {
        let ip = trusted().extract(&make_req(Some("1.2.3.4:1234"), &[("x-real-ip", "9.9.9.9")])).unwrap();
        assert_eq!(ip, "1.2.3.4".parse::<IpAddr>().unwrap());
    }

    /// The client sends X-Real-IP itself and a proxy that neither sets nor
    /// strips it (Caddy's default) passes it on. Before: believed, so each
    /// request chose its own address (rate limits, lockouts per source).
    #[test]
    fn x_real_ip_is_ignored_unless_configured() {
        let req = make_req(Some("10.0.0.1:1234"), &[("x-real-ip", "203.0.113.5"), ("x-forwarded-for", "198.51.100.9")]);
        assert_eq!(trusted().extract(&req).unwrap(), ip("198.51.100.9"));
        assert_eq!(with_header("X-Real-IP").extract(&req).unwrap(), ip("203.0.113.5"), "CLIENT_IP_HEADER=X-Real-IP");
        // Configured but missing (or sent twice): X-Forwarded-For as usual.
        let req = make_req(Some("10.0.0.1:1234"), &[("x-forwarded-for", "198.51.100.9")]);
        assert_eq!(with_header("X-Real-IP").extract(&req).unwrap(), ip("198.51.100.9"));
        let req = make_req(Some("10.0.0.1:1234"), &[("x-real-ip", "1.1.1.1"), ("x-real-ip", "2.2.2.2")]);
        assert_eq!(with_header("x-real-ip").extract(&req).unwrap(), ip("10.0.0.1"));
    }

    /// The client sends `X-Forwarded-For: <anything>` and the proxy appends
    /// the address it saw. Before: the leftmost entry, chosen by the client.
    #[test]
    fn x_forwarded_for_is_read_from_the_right() {
        let req = make_req(Some("10.0.0.1:1234"), &[("x-forwarded-for", "1.2.3.4, 203.0.113.5")]);
        assert_eq!(trusted().extract(&req).unwrap(), ip("203.0.113.5"));
        // Two trusted proxies in a row are skipped.
        let req = make_req(Some("172.28.0.3:1234"), &[("x-forwarded-for", "9.9.9.9, 203.0.113.5, 10.0.0.1")]);
        assert_eq!(trusted().extract(&req).unwrap(), ip("203.0.113.5"));
        // Several header lines count as one list, in order.
        let mut req = make_req(Some("10.0.0.1:1234"), &[("x-forwarded-for", "9.9.9.9")]);
        req.headers_mut().append("x-forwarded-for", "203.0.113.6".parse().unwrap());
        assert_eq!(trusted().extract(&req).unwrap(), ip("203.0.113.6"));
        // Only trusted proxies: the leftmost of them.
        let req = make_req(Some("10.0.0.1:1234"), &[("x-forwarded-for", "172.28.0.9")]);
        assert_eq!(trusted().extract(&req).unwrap(), ip("172.28.0.9"));
        // Garbage stops the walk at the last address believed.
        let req = make_req(Some("10.0.0.1:1234"), &[("x-forwarded-for", "203.0.113.5, unknown, 172.28.0.9")]);
        assert_eq!(trusted().extract(&req).unwrap(), ip("172.28.0.9"));
        // An IPv4-mapped proxy address is the IPv4 one.
        let req = make_req(Some("[::ffff:10.0.0.1]:1234"), &[("x-forwarded-for", "203.0.113.5")]);
        assert_eq!(trusted().extract(&req).unwrap(), ip("203.0.113.5"));
    }

    /// Some proxies write the address they saw with its port, or an IPv6
    /// one in brackets. Before: not an address, so the walk stopped and every
    /// client counted as the proxy.
    #[test]
    fn forwarded_addresses_with_ports_or_brackets_are_read() {
        for (entry, want) in [
            ("203.0.113.5:5678", "203.0.113.5"),
            ("[2001:db8::1]:443", "2001:db8::1"),
            ("[2001:db8::1]", "2001:db8::1"),
            ("[::ffff:203.0.113.5]:80", "203.0.113.5"),
        ] {
            let req = make_req(Some("10.0.0.1:1234"), &[("x-forwarded-for", entry)]);
            assert_eq!(client_ip(&trusted().rule, Some(ip("10.0.0.1")), req.headers()), ip(want), "{entry}");
        }
        // A trusted proxy's own entry with a port is skipped like a bare one.
        let req = make_req(Some("10.0.0.1:1234"), &[("x-forwarded-for", "203.0.113.5, 172.28.0.9:4433")]);
        assert_eq!(trusted().extract(&req).unwrap(), ip("203.0.113.5"));
        // CLIENT_IP_HEADER values too.
        let req = make_req(Some("10.0.0.1:1234"), &[("x-real-ip", "[2001:db8::7]:443")]);
        assert_eq!(client_ip(&with_header("X-Real-IP").rule, Some(ip("10.0.0.1")), req.headers()), ip("2001:db8::7"));
        // Still not addresses.
        for bad in ["unknown", "[2001:db8::1", "203.0.113.5:", "_hidden"] {
            assert_eq!(parse_forwarded_ip(bad), None, "{bad}");
        }
    }

    /// A trusted proxy that sends only X-Real-IP (without CLIENT_IP_HEADER)
    /// makes every client the proxy: that is worth a warning (logged once).
    #[test]
    fn x_real_ip_without_forwarded_for_is_pointed_out() {
        let headers = |h: &[(&str, &str)]| make_req(None, h).headers().clone();
        let rule = ClientIpRule::new("10.0.0.1/32", "");
        assert!(real_ip_hint_due(&rule, false, &headers(&[("x-real-ip", "203.0.113.5")])));
        assert!(!real_ip_hint_due(&rule, true, &headers(&[("x-real-ip", "203.0.113.5")])), "X-Forwarded-For was used");
        assert!(!real_ip_hint_due(&rule, false, &headers(&[])), "no X-Real-IP");
        let configured = ClientIpRule::new("10.0.0.1/32", "X-Real-IP");
        assert!(!real_ip_hint_due(&configured, false, &headers(&[("x-real-ip", "203.0.113.5")])), "configured");
        // The request itself is answered as before: the proxy's address.
        let req = make_req(Some("10.0.0.1:1234"), &[("x-real-ip", "203.0.113.5")]);
        assert_eq!(trusted().extract(&req).unwrap(), ip("10.0.0.1"));
        let req = make_req(Some("10.0.0.1:1234"), &[("x-real-ip", "203.0.113.5"), ("x-forwarded-for", "unknown")]);
        assert_eq!(trusted().extract(&req).unwrap(), ip("10.0.0.1"));
    }

    #[test]
    fn trusted_socket_no_headers_uses_socket_ip() {
        let ip = trusted().extract(&make_req(Some("10.0.0.1:1234"), &[])).unwrap();
        assert_eq!(ip, "10.0.0.1".parse::<IpAddr>().unwrap());
    }

    #[test]
    fn no_connect_info_falls_back_to_loopback() {
        let ip = untrusted().extract(&make_req(None, &[("x-real-ip", "9.9.9.9")])).unwrap();
        assert_eq!(ip, IpAddr::V4(Ipv4Addr::LOCALHOST));
    }

    #[test]
    fn empty_trusted_list_always_uses_socket_ip() {
        let ip = untrusted().extract(&make_req(Some("5.6.7.8:1234"), &[("x-real-ip", "9.9.9.9")])).unwrap();
        assert_eq!(ip, "5.6.7.8".parse::<IpAddr>().unwrap());
    }

    // --- parse_trusted_proxies ---

    #[test]
    fn parse_valid_cidrs() {
        let nets = parse_trusted_proxies("127.0.0.1/32,172.28.0.0/24");
        assert_eq!(nets.len(), 2);
    }

    #[test]
    fn parse_bare_ipv4_normalises_to_host() {
        let nets = parse_trusted_proxies("127.0.0.1");
        assert_eq!(nets.len(), 1);
        assert!(nets[0].contains(&"127.0.0.1".parse::<IpAddr>().unwrap()));
        assert!(!nets[0].contains(&"127.0.0.2".parse::<IpAddr>().unwrap()));
    }

    #[test]
    fn parse_bare_ipv6_normalises_to_host() {
        let nets = parse_trusted_proxies("::1");
        assert_eq!(nets.len(), 1);
        assert!(nets[0].contains(&"::1".parse::<IpAddr>().unwrap()));
    }

    #[test]
    fn parse_invalid_entry_skipped_valid_kept() {
        let nets = parse_trusted_proxies("not-an-ip,127.0.0.1/32");
        assert_eq!(nets.len(), 1);
    }

    #[test]
    fn parse_empty_string_returns_empty() {
        assert!(parse_trusted_proxies("").is_empty());
    }

    #[test]
    fn parse_whitespace_entries_ignored() {
        assert!(parse_trusted_proxies("  ,  ,  ").is_empty());
    }
}

