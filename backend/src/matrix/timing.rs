//! Why a chat request was slow (#101). The chat routes a client hits when it
//! opens a room run in a request scope ([`slow_requests`]); the calls that
//! wait on the homeserver ([`homeserver`]) and the larger steps in Rave
//! ([`phase`]) add their time to it. A request that took longer than
//! `CHAT_SLOW_MS` (default 2000; 0 logs every one) is logged at INFO with
//! the breakdown, without message content:
//!
//! ```text
//! Chat: slow request route=/api/chat/rooms/{id}/timeline room=!abc:example.com
//!   account=external homeserver_host=matrix.example.com total_ms=31250
//!   homeserver_ms=30910 rave_ms=340 calls="messages=29800ms/2 event=1110ms/3"
//!   phases="timeline_open=12ms/1 history=8ms/1 render=290ms/1"
//! ```
//!
//! `homeserver_ms` is the wall time with at least one homeserver call in
//! flight (calls running side by side count once); `rave_ms` is the rest.
//! Per-call and per-phase times are sums, and a phase includes the
//! homeserver calls made inside it.
//!
//! A room rendered in the background (the timeline answered from its cached
//! page, or warmed after a start) runs in a scope of its own
//! ([`background`]), logged as `Chat: slow background load`. Outside a scope
//! (sync, other background tasks) the wrappers only run the future.

use std::future::IntoFuture;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{MatchedPath, Request};
use axum::middleware::Next;
use axum::response::Response;

/// Logged when slower than this (`CHAT_SLOW_MS`, milliseconds).
static THRESHOLD: LazyLock<Duration> = LazyLock::new(|| threshold_from(std::env::var("CHAT_SLOW_MS").ok().as_deref()));

const DEFAULT_THRESHOLD_MS: u64 = 2000;

fn threshold_from(value: Option<&str>) -> Duration {
    Duration::from_millis(value.and_then(|v| v.trim().parse().ok()).unwrap_or(DEFAULT_THRESHOLD_MS))
}

pub fn threshold() -> Duration {
    *THRESHOLD
}

/// Whether `elapsed` is worth a log line (0 logs everything).
pub fn is_slow(elapsed: Duration, threshold: Duration) -> bool {
    elapsed >= threshold
}

/// The routes opening a room hits (after `/api`).
const TRACKED: &[&str] = &[
    "/chat/state",
    "/chat/rooms",
    "/chat/rooms/{id}/timeline",
    "/chat/rooms/{id}/read",
    "/chat/rooms/{id}/members",
    "/chat/viewing",
    "/chat/search",
];

fn tracked(route: &str) -> bool {
    TRACKED.iter().any(|t| route.strip_prefix("/api").unwrap_or(route) == *t)
}

tokio::task_local! {
    static SCOPE: Arc<Scope>;
}

#[derive(Default)]
struct Scope(Mutex<Inner>);

#[derive(Default)]
struct Inner {
    room: Option<String>,
    /// `main` or `external`, and the homeserver's host.
    account: Option<(&'static str, String)>,
    calls: Vec<(&'static str, Duration, u32)>,
    phases: Vec<(&'static str, Duration, u32)>,
    /// Homeserver calls in flight, since when one has been, and the wall time
    /// with any in flight.
    in_flight: u32,
    since: Option<Instant>,
    waited: Duration,
}

fn add(list: &mut Vec<(&'static str, Duration, u32)>, what: &'static str, d: Duration) {
    match list.iter_mut().find(|(w, _, _)| *w == what) {
        Some(e) => {
            e.1 += d;
            e.2 += 1;
        }
        None => list.push((what, d, 1)),
    }
}

fn with_scope(f: impl FnOnce(&mut Inner)) {
    let _ = SCOPE.try_with(|s| f(&mut s.0.lock().unwrap_or_else(|e| e.into_inner())));
}

/// Runs `f`, a call that waits on the homeserver (`what`: `messages`,
/// `members`, `event`, ...), counting its time in the request's scope.
pub async fn homeserver<F: IntoFuture>(what: &'static str, f: F) -> F::Output {
    if SCOPE.try_with(|_| ()).is_err() {
        return f.await;
    }
    let start = Instant::now();
    with_scope(|i| {
        if i.in_flight == 0 {
            i.since = Some(start);
        }
        i.in_flight += 1;
    });
    // Counted also when the request is dropped while waiting.
    struct Done(&'static str, Instant);
    impl Drop for Done {
        fn drop(&mut self) {
            let (what, start) = (self.0, self.1);
            with_scope(|i| {
                add(&mut i.calls, what, start.elapsed());
                i.in_flight = i.in_flight.saturating_sub(1);
                if i.in_flight == 0
                    && let Some(since) = i.since.take()
                {
                    i.waited += since.elapsed();
                }
            });
        }
    }
    let _done = Done(what, start);
    f.await
}

/// Runs `f`, a step in Rave (`history`, `render`, ...), counting its time.
pub async fn phase<F: IntoFuture>(what: &'static str, f: F) -> F::Output {
    if SCOPE.try_with(|_| ()).is_err() {
        return f.await;
    }
    let start = Instant::now();
    let out = f.await;
    record(what, start.elapsed());
    out
}

/// Counts `d` spent in a step in Rave that is not one future (a loop).
pub fn record(what: &'static str, d: Duration) {
    with_scope(|i| add(&mut i.phases, what, d));
}

/// The room and the account a request works on.
pub fn note(client: &matrix_sdk::Client, account: super::Account, room: Option<&str>) {
    with_scope(|i| {
        if let Some(r) = room {
            i.room = Some(r.to_string());
        }
        i.account = Some((account.as_str(), host(client)));
    });
}

fn host(client: &matrix_sdk::Client) -> String {
    client.homeserver().host_str().unwrap_or_default().to_string()
}

/// What a slow request's log line says.
#[derive(Debug, PartialEq)]
struct Summary {
    total_ms: u128,
    homeserver_ms: u128,
    rave_ms: u128,
    calls: String,
    phases: String,
}

fn list(items: &[(&'static str, Duration, u32)]) -> String {
    items.iter().map(|(w, d, n)| format!("{w}={}ms/{n}", d.as_millis())).collect::<Vec<_>>().join(" ")
}

fn summary(total: Duration, i: &Inner, now: Instant) -> Summary {
    // A call still in flight (the handler returned without it) counts until now.
    let waited = i.waited + i.since.map(|s| now.saturating_duration_since(s)).unwrap_or_default();
    let waited = waited.min(total);
    Summary {
        total_ms: total.as_millis(),
        homeserver_ms: waited.as_millis(),
        rave_ms: (total - waited).as_millis(),
        calls: list(&i.calls),
        phases: list(&i.phases),
    }
}

/// Middleware on the chat routes: runs the tracked ones in a scope and logs
/// those slower than [`threshold`].
pub async fn slow_requests(matched: Option<MatchedPath>, req: Request, next: Next) -> Response {
    let route = matched.map(|m| m.as_str().to_string()).unwrap_or_else(|| req.uri().path().to_string());
    if !tracked(&route) {
        return next.run(req).await;
    }
    let method = req.method().clone();
    let scope = Arc::new(Scope::default());
    let start = Instant::now();
    let response = SCOPE.scope(scope.clone(), next.run(req)).await;
    let total = start.elapsed();
    if is_slow(total, threshold()) {
        let i = scope.0.lock().unwrap_or_else(|e| e.into_inner());
        let s = summary(total, &i, Instant::now());
        let (account, homeserver_host) = i.account.clone().unwrap_or(("", String::new()));
        tracing::info!(
            route = %route,
            method = %method,
            status = response.status().as_u16(),
            room = i.room.as_deref().unwrap_or(""),
            account,
            homeserver_host = %homeserver_host,
            total_ms = s.total_ms as u64,
            homeserver_ms = s.homeserver_ms as u64,
            rave_ms = s.rave_ms as u64,
            calls = %s.calls,
            phases = %s.phases,
            "Chat: slow request"
        );
    }
    response
}

/// Runs `f`, work for a route done after (or without) a request (`what`:
/// `timeline`, a room rendered in the background, #101), in a scope of its
/// own: logged as `Chat: slow background load` when slower than
/// [`threshold`], with the same breakdown as a request.
pub async fn background<F: IntoFuture>(what: &'static str, f: F) -> F::Output {
    let scope = Arc::new(Scope::default());
    let start = Instant::now();
    let out = SCOPE.scope(scope.clone(), f.into_future()).await;
    let total = start.elapsed();
    if is_slow(total, threshold()) {
        let i = scope.0.lock().unwrap_or_else(|e| e.into_inner());
        let s = summary(total, &i, Instant::now());
        let (account, homeserver_host) = i.account.clone().unwrap_or(("", String::new()));
        tracing::info!(
            what,
            room = i.room.as_deref().unwrap_or(""),
            account,
            homeserver_host = %homeserver_host,
            total_ms = s.total_ms as u64,
            homeserver_ms = s.homeserver_ms as u64,
            rave_ms = s.rave_ms as u64,
            calls = %s.calls,
            phases = %s.phases,
            "Chat: slow background load"
        );
    }
    out
}

/// A client's first sync after it started: logged when slower than
/// [`threshold`]. `restore_ms`: the session's restore before the sync;
/// `running_ms`: until the sync service ran; `all_rooms_ms`: until the room
/// list had every room (the first sync complete).
pub fn first_sync(user: &str, account: super::Account, client: &matrix_sdk::Client, restore_ms: u64, running_ms: Option<u64>, all_rooms_ms: u64, rooms: usize) {
    if !is_slow(Duration::from_millis(all_rooms_ms), threshold()) {
        return;
    }
    tracing::info!(
        user = %super::short(user),
        account = account.as_str(),
        homeserver_host = %host(client),
        restore_ms,
        running_ms,
        all_rooms_ms,
        rooms,
        "Chat: slow first sync"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn threshold_parses_and_defaults() {
        assert_eq!(threshold_from(None), Duration::from_millis(2000));
        assert_eq!(threshold_from(Some("500")), Duration::from_millis(500));
        assert_eq!(threshold_from(Some(" 0 ")), Duration::ZERO);
        assert_eq!(threshold_from(Some("slow")), Duration::from_millis(2000));
        assert!(is_slow(Duration::from_millis(2000), Duration::from_millis(2000)));
        assert!(!is_slow(Duration::from_millis(1999), Duration::from_millis(2000)));
        assert!(is_slow(Duration::ZERO, Duration::ZERO));
    }

    #[test]
    fn only_room_opening_routes_are_tracked() {
        assert!(tracked("/api/chat/rooms/{id}/timeline"));
        assert!(tracked("/chat/rooms"));
        assert!(!tracked("/api/chat/rooms/{id}/media/{event_id}"));
        assert!(!tracked("/api/chat/connect/device-code"));
    }

    #[test]
    fn summary_splits_homeserver_and_rave_time() {
        let now = Instant::now();
        let mut i = Inner::default();
        add(&mut i.calls, "messages", Duration::from_millis(1200));
        add(&mut i.calls, "messages", Duration::from_millis(800));
        add(&mut i.calls, "event", Duration::from_millis(300));
        add(&mut i.phases, "render", Duration::from_millis(150));
        // Two event calls overlapped a message page: 2100 ms of wall time.
        i.waited = Duration::from_millis(2100);
        let s = summary(Duration::from_millis(2500), &i, now);
        assert_eq!(
            s,
            Summary {
                total_ms: 2500,
                homeserver_ms: 2100,
                rave_ms: 400,
                calls: "messages=2000ms/2 event=300ms/1".into(),
                phases: "render=150ms/1".into(),
            }
        );
        // Never more homeserver time than the request took.
        i.waited = Duration::from_millis(9000);
        assert_eq!(summary(Duration::from_millis(2500), &i, now).rave_ms, 0);
    }

    #[tokio::test]
    async fn calls_side_by_side_count_once() {
        let scope = Arc::new(Scope::default());
        SCOPE
            .scope(scope.clone(), async {
                let wait = || homeserver("members", tokio::time::sleep(Duration::from_millis(60)));
                futures::future::join(wait(), wait()).await;
                phase("render", async {}).await;
            })
            .await;
        let i = scope.0.lock().unwrap();
        assert_eq!(i.in_flight, 0);
        assert!(i.waited >= Duration::from_millis(60) && i.waited < Duration::from_millis(115), "{:?}", i.waited);
        assert_eq!(i.calls[0].2, 2);
        assert_eq!(i.phases[0].0, "render");
    }

    /// The layer sees the route as registered under `/api` and runs a
    /// tracked route's handler in a scope, the others outside one.
    #[tokio::test]
    async fn layer_scopes_tracked_routes_only() {
        use axum::{body::Body, routing::get, Router};
        use tower::ServiceExt;
        let in_scope = || async { if SCOPE.try_with(|_| ()).is_ok() { "scoped" } else { "plain" } };
        let app = Router::new().nest(
            "/api",
            Router::new()
                .route("/chat/rooms/{id}/timeline", get(in_scope))
                .route("/chat/rooms/{id}/media/{event_id}", get(in_scope))
                .layer(axum::middleware::from_fn(slow_requests)),
        );
        for (uri, want) in [("/api/chat/rooms/!a:example.com/timeline", "scoped"), ("/api/chat/rooms/!a:example.com/media/$e", "plain")] {
            let res = app.clone().oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap()).await.unwrap();
            let body = axum::body::to_bytes(res.into_body(), 1024).await.unwrap();
            assert_eq!(&body[..], want.as_bytes(), "{uri}");
        }
    }

    #[tokio::test]
    async fn background_work_has_a_scope_of_its_own() {
        let inner = background("timeline", async {
            homeserver("messages", async {}).await;
            SCOPE.with(|s| s.0.lock().unwrap().calls.len())
        })
        .await;
        assert_eq!(inner, 1);
        assert!(SCOPE.try_with(|_| ()).is_err(), "nothing left behind");
    }

    #[tokio::test]
    async fn outside_a_scope_the_wrappers_only_run() {
        assert_eq!(homeserver("messages", async { 7 }).await, 7);
        assert_eq!(phase("render", async { 8 }).await, 8);
    }
}
