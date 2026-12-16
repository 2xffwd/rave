//! The unread count for a program of the user's own, with an app token
//! (`Authorization: Bearer rave_…`, scope `unread:read`); no session, cookies
//! or CSRF header:
//!
//! - `GET /api/badge` → `{"unread": N, "mail": M, "chat": C}`.
//! - `GET /api/badge/stream` → Server-Sent Events: `event: unread` with the
//!   same JSON on connect and whenever the count changes, a comment as
//!   keep-alive every 30 s. It ends when the token is revoked or the user is
//!   shut down.
//!
//! N = M + C is counted as the web app counts its app icon badge
//! (`crate::unread_badge::unread`): unread mail from the user's cache plus
//! unread chat messages (without chat, or built without the `matrix` feature,
//! C is 0). The stream counts again at once after mail events and at most once
//! a second ([`CHAT_RECOUNT_DELAY`]) after chat events that may change the
//! chat count, as the web app's Chat icon follows them. The mail cache is kept fresh by the sync worker; without an open
//! browser that runs only while the background watch holds the user's mail,
//! so each badge request tells the watch a badge client is there (see
//! `BackgroundWatch::badge_client`). That needs the login the watch keeps
//! since the user last had Rave open; when it has none (signed out of every
//! session), the count is the last one cached until they sign in again.

use std::convert::Infallible;
use std::sync::Arc;

use axum::Extension;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::sse::{Event, Sse};
use axum::response::{IntoResponse, Response};
use futures::Stream;
use tokio::sync::broadcast::{self, error::RecvError, error::TryRecvError};

use crate::auth::app_tokens::{self, AppTokenState};
use crate::db;
use crate::db::pool::DbPoolManager;
use crate::db::server::{ServerDb, with_server_db};
use crate::realtime::events::{EventBus, MailEvent};
use crate::routes::ClientIp;
use crate::routes::auth::json_error;
use crate::unread_badge::Unread;

/// `last_used_at` is written at most this often (seconds).
const TOUCH_EVERY: i64 = 300;

/// After a chat event the stream counts again this much later, once for all
/// the events in between (a burst of messages is one count).
const CHAT_RECOUNT_DELAY: std::time::Duration = std::time::Duration::from_secs(1);

/// The user an app token reads for.
struct TokenUser {
    id: String,
    user_hash: String,
    login: String,
}

fn unauthorized() -> Response {
    let mut resp = json_error(StatusCode::UNAUTHORIZED, "UNAUTHORIZED", "Invalid or revoked token");
    resp.headers_mut().insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
    resp
}

/// Whether the user may still be read: not shut down, not disabled.
fn user_open(pool: &DbPoolManager, user: &TokenUser) -> bool {
    !pool.gate().is_closed(&user.user_hash) && !pool.flags().is_disabled(&user.login)
}

async fn authenticate(
    headers: &HeaderMap,
    ip: std::net::IpAddr,
    state: &AppTokenState,
    server_db: &Arc<ServerDb>,
    pool: &DbPoolManager,
) -> Result<TokenUser, Box<Response>> {
    let token = match app_tokens::verify_bearer(headers, ip, state, server_db, pool).await {
        Ok(t) => t,
        Err(app_tokens::BearerRefusal::RateLimited) => {
            return Err(Box::new(json_error(StatusCode::TOO_MANY_REQUESTS, "RATE_LIMITED", "Too many failed attempts; wait a few minutes")));
        }
        Err(app_tokens::BearerRefusal::Invalid | app_tokens::BearerRefusal::Expired | app_tokens::BearerRefusal::AccessExpired) => return Err(Box::new(unauthorized())),
    };
    // A genuine token, but not for this (an MCP token; not a guess, so not counted).
    if !app_tokens::has_scope(&token.scope, app_tokens::SCOPE_UNREAD) {
        return Err(Box::new(unauthorized()));
    }
    let user = TokenUser { id: token.id, user_hash: token.user_hash, login: token.login };
    touch(server_db, &user.id).await;
    Ok(user)
}

pub(crate) async fn touch(server_db: &Arc<ServerDb>, id: &str) {
    let (id, now) = (id.to_string(), chrono::Utc::now().timestamp());
    if let Err(e) = with_server_db(server_db, move |c| db::app_tokens::touch(c, &id, now, TOUCH_EVERY)).await {
        tracing::debug!(error = %e, "Could not note the app token's use");
    }
}

/// Tell the background watch a badge client is there, so the user's mail
/// is synced (and the count fresh) without a browser. Not awaited: starting
/// IDLE may take a while.
fn keep_fresh(user_hash: &str) {
    if let Some(watch) = crate::realtime::background::global() {
        let user_hash = user_hash.to_string();
        tokio::spawn(async move { watch.badge_client(&user_hash).await });
    }
}

async fn unread(pool: &DbPoolManager, user_hash: &str) -> Result<Unread, String> {
    crate::unread_badge::unread(pool, user_hash).await
}

fn count_json(n: Unread) -> serde_json::Value {
    serde_json::json!({ "unread": n.total(), "mail": n.mail, "chat": n.chat })
}

/// `GET /api/badge`
pub async fn get_badge(
    headers: HeaderMap,
    ClientIp(ip): ClientIp,
    Extension(state): Extension<Arc<AppTokenState>>,
    Extension(server_db): Extension<Arc<ServerDb>>,
    Extension(pool): Extension<Arc<DbPoolManager>>,
) -> Response {
    let user = match authenticate(&headers, ip, &state, &server_db, &pool).await {
        Ok(u) => u,
        Err(resp) => return *resp,
    };
    keep_fresh(&user.user_hash);
    match unread(&pool, &user.user_hash).await {
        Ok(n) => {
            let mut resp = axum::Json(count_json(n)).into_response();
            resp.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            resp
        }
        Err(e) => {
            tracing::warn!(error = %e, "Badge: could not count unread mail");
            json_error(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL_ERROR", "Could not count unread mail")
        }
    }
}

/// `GET /api/badge/stream`
pub async fn badge_stream(
    headers: HeaderMap,
    ClientIp(ip): ClientIp,
    Extension(state): Extension<Arc<AppTokenState>>,
    Extension(server_db): Extension<Arc<ServerDb>>,
    Extension(pool): Extension<Arc<DbPoolManager>>,
    Extension(bus): Extension<Arc<EventBus>>,
) -> Response {
    let user = match authenticate(&headers, ip, &state, &server_db, &pool).await {
        Ok(u) => u,
        Err(resp) => return *resp,
    };
    keep_fresh(&user.user_hash);
    // Subscribed before the first count, so no change falls in between.
    let events = bus.subscribe(&user.user_hash).await;
    let period = state.keepalive;
    let stream = BadgeStream {
        events: Some(events),
        revocations: state.revocations(),
        tick: tokio::time::interval_at(tokio::time::Instant::now() + period, period),
        last: None,
        chat_due: None,
        user,
        bus,
        pool,
        server_db,
    };
    let mut resp = Sse::new(into_stream(stream)).into_response();
    // Reverse proxies (nginx) must pass each event on at once.
    resp.headers_mut().insert("x-accel-buffering", HeaderValue::from_static("no"));
    resp
}

fn into_stream(s: BadgeStream) -> impl Stream<Item = Result<Event, Infallible>> {
    futures::stream::unfold(s, |mut s| async move { s.next().await.map(|e| (Ok(e), s)) })
}

struct BadgeStream {
    user: TokenUser,
    /// `None` once dropped (see `Drop`).
    events: Option<broadcast::Receiver<MailEvent>>,
    revocations: broadcast::Receiver<String>,
    tick: tokio::time::Interval,
    last: Option<Unread>,
    /// When to count again for chat events already seen.
    chat_due: Option<tokio::time::Instant>,
    bus: Arc<EventBus>,
    pool: Arc<DbPoolManager>,
    server_db: Arc<ServerDb>,
}

enum Wake {
    Event(Result<Affects, RecvError>),
    Revoked(Result<String, RecvError>),
    ChatDue,
    Tick,
}

/// What an event means for the count.
#[cfg_attr(not(feature = "matrix"), allow(dead_code))]
#[derive(Debug, PartialEq, Eq)]
enum Affects {
    /// Count again now (mail, or anything that is not chat).
    Mail,
    /// Count again after [`CHAT_RECOUNT_DELAY`]: a chat message, a room whose
    /// list row changed (unread, notification level) or a room left.
    Chat,
    /// Chat events that change no count (typing, reactions, receipts,
    /// timeline pages, bridge logins).
    Nothing,
}

#[cfg(not(feature = "matrix"))]
fn affects(_: &MailEvent) -> Affects {
    Affects::Mail
}

#[cfg(feature = "matrix")]
fn affects(event: &MailEvent) -> Affects {
    match event {
        MailEvent::ChatMessage { .. } | MailEvent::ChatRoomUpdate { .. } | MailEvent::ChatRoomGone { .. } => Affects::Chat,
        MailEvent::ChatTimelineChange { .. } | MailEvent::ChatTimelineFresh { .. } | MailEvent::ChatTyping { .. } | MailEvent::ChatBridgeLogin { .. } => {
            Affects::Nothing
        }
        _ => Affects::Mail,
    }
}

fn count_event(n: Unread) -> Event {
    Event::default().event("unread").data(count_json(n).to_string())
}

impl BadgeStream {
    /// The next event to send; `None` ends the stream.
    async fn next(&mut self) -> Option<Event> {
        if self.last.is_none() {
            let n = unread(&self.pool, &self.user.user_hash).await.ok()?;
            self.last = Some(n);
            return Some(count_event(n));
        }
        loop {
            let events = self.events.as_mut()?;
            let chat_due = self.chat_due;
            let wake = tokio::select! {
                e = events.recv() => Wake::Event(e.map(|e| affects(&e))),
                r = self.revocations.recv() => Wake::Revoked(r),
                _ = tokio::time::sleep_until(chat_due.unwrap_or_else(tokio::time::Instant::now)), if chat_due.is_some() => Wake::ChatDue,
                _ = self.tick.tick() => Wake::Tick,
            };
            match wake {
                // The user was shut down (`EventBus::drop_user`).
                Wake::Event(Err(RecvError::Closed)) => return None,
                Wake::Event(first) => {
                    // A sync cycle sends several events at once: count once.
                    // Missed events (lagged) may have been mail.
                    let mut mail = false;
                    let mut chat = false;
                    let mut note = |a: Affects| match a {
                        Affects::Mail => mail = true,
                        Affects::Chat => chat = true,
                        Affects::Nothing => {}
                    };
                    note(first.unwrap_or(Affects::Mail));
                    loop {
                        match events.try_recv() {
                            Ok(e) => note(affects(&e)),
                            Err(TryRecvError::Lagged(_)) => note(Affects::Mail),
                            Err(_) => break,
                        }
                    }
                    if chat && self.chat_due.is_none() {
                        self.chat_due = Some(tokio::time::Instant::now() + CHAT_RECOUNT_DELAY);
                    }
                    if mail && let Some(e) = self.recount().await {
                        return Some(e);
                    }
                }
                Wake::ChatDue => {
                    self.chat_due = None;
                    if let Some(e) = self.recount().await {
                        return Some(e);
                    }
                }
                Wake::Revoked(Ok(id)) if id == self.user.id => return None,
                Wake::Revoked(Ok(_)) => {}
                Wake::Revoked(Err(RecvError::Lagged(_))) => {
                    if !self.still_valid().await {
                        return None;
                    }
                }
                Wake::Revoked(Err(RecvError::Closed)) => return None,
                // Also catches what no event announces (a revocation by
                // another server process, mail read in the web app).
                Wake::Tick => {
                    if !self.still_valid().await {
                        return None;
                    }
                    touch(&self.server_db, &self.user.id).await;
                    keep_fresh(&self.user.user_hash);
                    return Some(self.recount().await.unwrap_or_else(|| Event::default().comment("keep-alive")));
                }
            }
        }
    }

    /// An event if the count changed.
    async fn recount(&mut self) -> Option<Event> {
        let n = unread(&self.pool, &self.user.user_hash).await.ok()?;
        (self.last != Some(n)).then(|| {
            self.last = Some(n);
            count_event(n)
        })
    }

    async fn still_valid(&self) -> bool {
        let id = self.user.id.clone();
        user_open(&self.pool, &self.user)
            && with_server_db(&self.server_db, move |c| db::app_tokens::exists(c, &id)).await.unwrap_or(true)
    }
}

impl Drop for BadgeStream {
    fn drop(&mut self) {
        // Remove the user's event channel if this was its last listener.
        drop(self.events.take());
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            let (bus, user_hash) = (self.bus.clone(), self.user.user_hash.clone());
            rt.spawn(async move { bus.cleanup(&user_hash).await });
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use axum::body::Body;
    use axum::http::Request;
    use axum::routing::{delete, get};
    use axum::{Router, middleware};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    use super::*;
    use crate::auth::session::ServerEndpoint;
    use crate::db::folders::{UpsertFolderParams, upsert_folder};
    use crate::users::shutdown::tests::{Env, env};

    const ANNA: &str = "anna@example.com";

    struct App {
        env: Env,
        router: Router,
        state: Arc<AppTokenState>,
        /// Cookie and active-account headers of Anna's session.
        session: Vec<(&'static str, String)>,
    }

    fn app() -> App {
        let env = env();
        let ctx = &env.ctx;
        let state = Arc::new(AppTokenState::default());
        let api = Router::new()
            .route("/tokens", get(super::super::app_tokens::list_tokens).post(super::super::app_tokens::create_token))
            .route("/tokens/{id}", delete(super::super::app_tokens::revoke_token))
            .layer(middleware::from_fn(crate::auth::middleware::auth_guard))
            .layer(middleware::from_fn(crate::auth::csrf::csrf_protection))
            .route("/badge", get(get_badge))
            .route("/badge/stream", get(badge_stream));
        let router = Router::new()
            .nest("/api", api)
            .layer(Extension(ctx.store.clone()))
            .layer(Extension(ctx.db_pool_manager.clone()))
            .layer(Extension(ctx.server_db.clone()))
            .layer(Extension(ctx.event_bus.clone()))
            .layer(Extension(Arc::new(figment::Figment::new().extract::<crate::config::AppConfig>().unwrap())))
            .layer(Extension(Arc::new(crate::routes::admin::AdminState::default())))
            .layer(Extension(state.clone()));

        let session = sign_in(&env);
        App { env, router, state, session }
    }

    fn sign_in(env: &Env) -> Vec<(&'static str, String)> {
        let store = &env.ctx.store;
        let browser = store.create_browser();
        let endpoint = || ServerEndpoint { host: "imap.example.com".into(), port: 993, tls: true };
        let (token, account) = store.add_account_to_browser(
            &browser,
            ANNA.into(),
            crate::test_support::FAKE_PASSWORD.into(),
            env.anna.clone(),
            endpoint(),
            endpoint(),
        );
        vec![
            ("cookie", format!("rav_browser={browser}; rav_session_{account}={token}")),
            ("x-active-account", account),
            ("x-requested-with", "XMLHttpRequest".into()),
        ]
    }

    impl App {
        async fn call(&self, method: &str, uri: &str, body: Option<serde_json::Value>, session: bool, bearer: Option<&str>) -> Response {
            let mut req = Request::builder().method(method).uri(uri).header("content-type", "application/json");
            if session {
                for (k, v) in &self.session {
                    req = req.header(*k, v);
                }
            }
            if let Some(t) = bearer {
                req = req.header("authorization", format!("Bearer {t}"));
            }
            let body = body.map(|b| Body::from(b.to_string())).unwrap_or_else(Body::empty);
            self.router.clone().oneshot(req.body(body).unwrap()).await.unwrap()
        }

        async fn json(&self, method: &str, uri: &str, body: Option<serde_json::Value>, session: bool, bearer: Option<&str>) -> (StatusCode, serde_json::Value) {
            let resp = self.call(method, uri, body, session, bearer).await;
            let status = resp.status();
            let bytes = resp.into_body().collect().await.unwrap().to_bytes();
            (status, serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null))
        }

        async fn create(&self, name: &str) -> (String, String) {
            let (status, json) = self.json("POST", "/api/tokens", Some(serde_json::json!({ "name": name })), true, None).await;
            assert_eq!(status, StatusCode::CREATED, "{json}");
            (json["id"].as_str().unwrap().to_string(), json["token"].as_str().unwrap().to_string())
        }

        async fn badge(&self, token: &str) -> (StatusCode, serde_json::Value) {
            self.json("GET", "/api/badge", None, false, Some(token)).await
        }

        /// Anna's folders: counted INBOX 3 and Work 1; junk, trash and an
        /// unsubscribed folder not. Their messages are not cached, so the
        /// stored counts are used as they are.
        async fn seed(&self) {
            self.set_count("INBOX", "", true, 3).await;
            self.set_count("Work", "\\HasNoChildren", true, 1).await;
            self.set_count("Junk", "\\Junk", true, 5).await;
            self.set_count("Trash", "", true, 2).await;
            self.set_count("Lists", "", false, 4).await;
        }

        async fn set_count(&self, name: &'static str, flags: &'static str, subscribed: bool, unread: u32) {
            db::pool::with_user_db(&self.env.ctx.db_pool_manager, &self.env.anna, move |c| {
                upsert_folder(
                    c,
                    UpsertFolderParams {
                        name,
                        delimiter: Some("/"),
                        parent: None,
                        flags_csv: flags,
                        is_subscribed: subscribed,
                        total_count: 10,
                        unread_count: unread,
                        uid_validity: 1,
                        highest_modseq: 0,
                    },
                )
            })
            .await
            .unwrap();
        }
    }

    #[tokio::test]
    async fn create_list_and_revoke_tokens() {
        let app = app();
        let resp = app.call("POST", "/api/tokens", Some(serde_json::json!({ "name": " Laptop " })), true, None).await;
        assert_eq!(resp.status(), StatusCode::CREATED);
        assert_eq!(resp.headers()[header::CACHE_CONTROL], "no-store");
        let json: serde_json::Value = serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
        let (id, token) = (json["id"].as_str().unwrap(), json["token"].as_str().unwrap());
        assert!(token.starts_with(&format!("rave_{id}_")));
        assert_eq!((json["name"].as_str(), json["scope"].as_str()), (Some("Laptop"), Some("unread:read")));

        // Only the hash is stored; the list never shows the token or the hash.
        let (_, secret) = app_tokens::parse(token).unwrap();
        let tid = id.to_string();
        let stored = with_server_db(&app.env.ctx.server_db, move |c| db::app_tokens::find(c, &tid)).await.unwrap().unwrap();
        assert_eq!(stored.secret_sha256, app_tokens::hash_secret(secret));
        assert_eq!((stored.login.as_str(), stored.user_hash.as_str()), (ANNA, app.env.anna.as_str()));
        let (status, list) = app.json("GET", "/api/tokens", None, true, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(list["tokens"].as_array().unwrap().len(), 1);
        assert_eq!(list["tokens"][0]["name"], "Laptop");
        assert!(list["tokens"][0]["last_used_at"].is_null());
        let listed = list.to_string();
        assert!(!listed.contains(secret) && !listed.contains(&stored.secret_sha256) && !listed.contains("\"token\""));

        // Not without a session.
        assert_eq!(app.json("GET", "/api/tokens", None, false, None).await.0, StatusCode::UNAUTHORIZED);
        assert_eq!(app.json("GET", "/api/tokens", None, false, Some(token)).await.0, StatusCode::UNAUTHORIZED);

        let (status, json) = app.json("DELETE", &format!("/api/tokens/{id}"), None, true, None).await;
        assert_eq!((status, json), (StatusCode::OK, serde_json::json!({ "revoked": true })));
        let (status, _) = app.json("DELETE", &format!("/api/tokens/{id}"), None, true, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert!(app.json("GET", "/api/tokens", None, true, None).await.1["tokens"].as_array().unwrap().is_empty());
    }

    #[tokio::test]
    async fn token_names_scopes_and_limit() {
        let app = app();
        let post = |body: serde_json::Value| app.json("POST", "/api/tokens", Some(body), true, None);
        let (status, json) = post(serde_json::json!({ "name": "  " })).await;
        assert_eq!((status, json["error"]["code"].as_str()), (StatusCode::BAD_REQUEST, Some("NAME_REQUIRED")));
        let (status, json) = post(serde_json::json!({ "name": "x".repeat(65) })).await;
        assert_eq!((status, json["error"]["code"].as_str()), (StatusCode::BAD_REQUEST, Some("NAME_TOO_LONG")));
        let (status, _) = post(serde_json::json!({ "name": "Mail", "scope": "mail:send" })).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        for i in 0..app_tokens::MAX_PER_USER {
            app.create(&format!("Desktop {i}")).await;
        }
        let (status, json) = post(serde_json::json!({ "name": "One more" })).await;
        assert_eq!((status, json["error"]["code"].as_str()), (StatusCode::BAD_REQUEST, Some("TOKEN_LIMIT")));
    }

    #[tokio::test]
    async fn badge_counts_like_the_web_app_with_a_valid_token_only() {
        let app = app();
        app.seed().await;
        let (id, token) = app.create("Laptop").await;

        let (status, json) = app.badge(&token).await;
        assert_eq!(
            (status, json),
            (StatusCode::OK, serde_json::json!({ "unread": 4, "mail": 4, "chat": 0 })),
            "junk, trash, unsubscribed left out; no chat"
        );
        let listed = app.json("GET", "/api/tokens", None, true, None).await.1;
        assert!(listed["tokens"][0]["last_used_at"].is_i64(), "use noted");

        let resp = app.call("GET", "/api/badge", None, false, None).await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(resp.headers()[header::WWW_AUTHENTICATE], "Bearer");
        let (tid, secret) = app_tokens::parse(&token).unwrap();
        let wrong = format!("rave_{tid}_{}x", &secret[..secret.len() - 1]);
        assert_eq!(app.badge(&wrong).await.0, StatusCode::UNAUTHORIZED);
        assert_eq!(app.badge("rave_00_nothing").await.0, StatusCode::UNAUTHORIZED);
        // A session cookie is no substitute.
        assert_eq!(app.json("GET", "/api/badge", None, true, None).await.0, StatusCode::UNAUTHORIZED);

        // A token with another scope (none is offered yet) is refused.
        let other = app_tokens::mint();
        let (oid, hash, user) = (other.id.clone(), other.secret_sha256.clone(), app.env.anna.clone());
        with_server_db(&app.env.ctx.server_db, move |c| {
            let row = db::app_tokens::NewToken {
                id: &oid,
                user_hash: &user,
                login: ANNA,
                name: "Other",
                scope: "contacts:read",
                secret_sha256: &hash,
                created_at: 1,
            };
            db::app_tokens::create(c, &row, 10)
        })
        .await
        .unwrap();
        assert_eq!(app.badge(&other.token).await.0, StatusCode::UNAUTHORIZED);

        app.json("DELETE", &format!("/api/tokens/{id}"), None, true, None).await;
        assert_eq!(app.badge(&token).await.0, StatusCode::UNAUTHORIZED, "revoked");
    }

    #[tokio::test]
    async fn failed_bearer_attempts_are_limited_per_address() {
        let app = app();
        let (_, token) = app.create("Laptop").await;
        for _ in 0..20 {
            assert_eq!(app.badge("rave_00_guess").await.0, StatusCode::UNAUTHORIZED);
        }
        assert_eq!(app.badge("rave_00_guess").await.0, StatusCode::TOO_MANY_REQUESTS);
        assert!(app.state.limiter.blocked("127.0.0.1".parse().unwrap()));
        // Only failures are throttled: a genuine token from the same address
        // still works (someone else's guesses cannot lock its owner out).
        assert_eq!(app.badge(&token).await.0, StatusCode::OK, "a valid token passes");
        assert_eq!(app.badge("rave_00_guess").await.0, StatusCode::TOO_MANY_REQUESTS, "guesses stay refused");
    }

    #[tokio::test]
    async fn tokens_of_a_shut_down_or_deleted_user_are_revoked() {
        let mut app = app();
        app.seed().await;
        let (_, token) = app.create("Laptop").await;
        let report = crate::users::shutdown::shutdown_user(&app.env.ctx, &app.env.anna).await;
        assert_eq!(report.app_tokens, 1);
        assert_eq!(app.badge(&token).await.0, StatusCode::UNAUTHORIZED);

        // Signed in again (gate open), a new token; deleting the data revokes it too.
        assert!(app.env.ctx.db_pool_manager.gate().reopen(&app.env.anna));
        app.session = sign_in(&app.env);
        let (_, token) = app.create("Laptop").await;
        let ctx = &app.env.ctx;
        assert_eq!(app.badge(&token).await.0, StatusCode::OK);
        crate::users::shutdown::delete_user_data(ctx, &app.env.anna).await.unwrap();
        assert_eq!(app.badge(&token).await.0, StatusCode::UNAUTHORIZED);
        let hash = app.env.anna.clone();
        let left = with_server_db(&ctx.server_db, move |c| db::app_tokens::list(c, &hash)).await.unwrap();
        assert!(left.is_empty());
    }

    /// The next SSE frame as text, `None` once the stream ended.
    async fn frame(body: &mut Body) -> Option<String> {
        let f = tokio::time::timeout(Duration::from_secs(5), body.frame()).await.expect("an SSE frame in time")?;
        Some(String::from_utf8(f.unwrap().into_data().unwrap().to_vec()).unwrap())
    }

    #[tokio::test]
    async fn stream_sends_the_count_then_changes_and_ends_on_revoke() {
        let app = app();
        app.seed().await;
        let (id, token) = app.create("Laptop").await;
        let resp = app.call("GET", "/api/badge/stream", None, false, Some(&token)).await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(resp.headers()[header::CONTENT_TYPE], "text/event-stream");
        let mut body = resp.into_body();
        assert_eq!(frame(&mut body).await.unwrap(), "event: unread\ndata: {\"chat\":0,\"mail\":4,\"unread\":4}\n\n");

        // New mail in INBOX, announced on the event bus as a sync announces it.
        app.set_count("INBOX", "", true, 6).await;
        let bus = &app.env.ctx.event_bus;
        bus.publish(&app.env.anna, MailEvent::FolderUpdated { folder: Some("INBOX".into()) }).await;
        bus.publish(&app.env.anna, MailEvent::FlagsChanged { folder: "INBOX".into() }).await;
        assert_eq!(frame(&mut body).await.unwrap(), "event: unread\ndata: {\"chat\":0,\"mail\":7,\"unread\":7}\n\n");

        // A change that leaves the count as it is sends nothing; the next one does.
        app.set_count("Junk", "\\Junk", true, 50).await;
        bus.publish(&app.env.anna, MailEvent::FolderUpdated { folder: None }).await;
        app.set_count("Work", "", true, 0).await;
        bus.publish(&app.env.anna, MailEvent::FolderUpdated { folder: None }).await;
        assert_eq!(frame(&mut body).await.unwrap(), "event: unread\ndata: {\"chat\":0,\"mail\":6,\"unread\":6}\n\n");

        let (status, _) = app.json("DELETE", &format!("/api/tokens/{id}"), None, true, None).await;
        assert_eq!(status, StatusCode::OK);
        assert!(frame(&mut body).await.is_none(), "revoking ends the stream");
    }

    #[tokio::test]
    async fn stream_ends_when_the_user_is_shut_down() {
        let app = app();
        app.seed().await;
        let (_, token) = app.create("Laptop").await;
        let mut body = app.call("GET", "/api/badge/stream", None, false, Some(&token)).await.into_body();
        assert!(frame(&mut body).await.unwrap().contains("\"unread\":4"));
        crate::users::shutdown::shutdown_user(&app.env.ctx, &app.env.anna).await;
        assert!(frame(&mut body).await.is_none());
    }

    /// The `data:` JSON of an `unread` event.
    #[cfg(feature = "matrix")]
    fn data(frame: &str) -> serde_json::Value {
        let line = frame.lines().find_map(|l| l.strip_prefix("data: ")).expect("a data line");
        serde_json::from_str(line).unwrap()
    }

    #[cfg(feature = "matrix")]
    #[tokio::test]
    async fn badge_adds_unread_chat_to_mail() {
        let app = app();
        app.seed().await;
        let (_, token) = app.create("Laptop").await;
        crate::unread_badge::chat_stub::set(&app.env.ctx.db_pool_manager, &app.env.anna, 3);
        let (status, json) = app.badge(&token).await;
        assert_eq!((status, json), (StatusCode::OK, serde_json::json!({ "unread": 7, "mail": 4, "chat": 3 })));
    }

    #[cfg(feature = "matrix")]
    #[tokio::test]
    async fn stream_follows_chat_once_a_burst_settles() {
        let app = app();
        app.seed().await;
        let pool = &app.env.ctx.db_pool_manager;
        crate::unread_badge::chat_stub::set(pool, &app.env.anna, 2);
        let (_, token) = app.create("Laptop").await;
        let mut body = app.call("GET", "/api/badge/stream", None, false, Some(&token)).await.into_body();
        assert_eq!(data(&frame(&mut body).await.unwrap()), serde_json::json!({ "unread": 6, "mail": 4, "chat": 2 }));

        // Typing changes no count: nothing is counted for it.
        let bus = &app.env.ctx.event_bus;
        crate::unread_badge::chat_stub::set(pool, &app.env.anna, 9);
        bus.publish(&app.env.anna, MailEvent::ChatTyping { room: "!r:example.com".into(), users: Vec::new() }).await;
        // A burst of chat events: one count, a second after the first.
        crate::unread_badge::chat_stub::set(pool, &app.env.anna, 5);
        let start = tokio::time::Instant::now();
        for _ in 0..5 {
            bus.publish(&app.env.anna, MailEvent::ChatRoomUpdate { room: serde_json::json!({ "id": "!r:example.com" }) }).await;
        }
        let f = frame(&mut body).await.unwrap();
        assert!(start.elapsed() >= CHAT_RECOUNT_DELAY - Duration::from_millis(100), "not before the delay");
        assert_eq!(data(&f), serde_json::json!({ "unread": 9, "mail": 4, "chat": 5 }));

        // A room read elsewhere: its update brings the count down.
        crate::unread_badge::chat_stub::set(pool, &app.env.anna, 0);
        bus.publish(&app.env.anna, MailEvent::ChatRoomGone { room: "!r:example.com".into() }).await;
        assert_eq!(data(&frame(&mut body).await.unwrap()), serde_json::json!({ "unread": 4, "mail": 4, "chat": 0 }));

        // Mail still counts at once, chat included.
        crate::unread_badge::chat_stub::set(pool, &app.env.anna, 1);
        app.set_count("INBOX", "", true, 4).await;
        let start = tokio::time::Instant::now();
        bus.publish(&app.env.anna, MailEvent::FolderUpdated { folder: Some("INBOX".into()) }).await;
        assert_eq!(data(&frame(&mut body).await.unwrap()), serde_json::json!({ "unread": 6, "mail": 5, "chat": 1 }));
        assert!(start.elapsed() < CHAT_RECOUNT_DELAY, "mail is not delayed");
    }

    #[test]
    fn chat_events_wait_and_others_count_at_once() {
        assert_eq!(affects(&MailEvent::FolderUpdated { folder: None }), Affects::Mail);
        assert_eq!(affects(&MailEvent::FlagsChanged { folder: "INBOX".into() }), Affects::Mail);
        #[cfg(feature = "matrix")]
        {
            assert_eq!(affects(&MailEvent::ChatRoomUpdate { room: serde_json::json!({}) }), Affects::Chat);
            assert_eq!(affects(&MailEvent::ChatRoomGone { room: "!r".into() }), Affects::Chat);
            assert_eq!(affects(&MailEvent::ChatTyping { room: "!r".into(), users: Vec::new() }), Affects::Nothing);
            assert_eq!(affects(&MailEvent::ChatTimelineChange { room: "!r".into(), kind: "reaction".into() }), Affects::Nothing);
        }
    }
}
