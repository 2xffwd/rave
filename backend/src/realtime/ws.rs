use std::sync::Arc;

use axum::extract::ws::{Message, WebSocket};
use axum::extract::WebSocketUpgrade;
use axum::response::{IntoResponse, Response};
use futures::{SinkExt, StreamExt};
use tokio::sync::{broadcast, mpsc};

use crate::auth::session::AccountSession;
use crate::imap::client::ImapCredentials;
use crate::mail_transport::MailTransport;
use crate::realtime::events::EventBus;
use crate::realtime::idle::IdleManager;

/// Largest message or frame a client may send over the WebSocket.
const WS_MAX_INBOUND: usize = 4 * 1024;

fn extract_browser_id(cookie_header: &str) -> Option<String> {
    for segment in cookie_header.split(';') {
        let trimmed = segment.trim();
        if let Some(id) = trimmed.strip_prefix("rav_browser=") {
            let id = id.trim();
            if crate::auth::session::SessionStore::valid_browser_id(id) {
                return Some(id.to_string());
            }
        }
    }
    None
}

fn unix_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Whether the user's last sync cycle finished within one sync round, so a
/// client connecting now may have missed its events.
fn synced_recently(state: &super::worker::SyncState, now: i64) -> bool {
    state.last_ok.is_some_and(|t| now - t <= super::sync::SYNC_INTERVAL_SECS as i64)
}

/// `host[:port]` of an origin or `Host` value, lower case, without the
/// scheme's default port.
fn authority(scheme: &str, host_port: &str) -> String {
    let a = host_port.trim().to_ascii_lowercase();
    match (scheme, a.rsplit_once(':')) {
        ("https", Some((h, "443"))) | ("http", Some((h, "80"))) => h.to_string(),
        _ => a,
    }
}

/// Whether a WebSocket upgrade comes from this server's own pages: no
/// `Origin` (not a browser), or one naming the host the request was sent to
/// (`Host`, or `X-Forwarded-Host` behind a proxy) or the configured public
/// origin (`WEBAUTHN_RP_ORIGIN`). Another site's page must not open a socket
/// with the user's cookies (SameSite can be off in the demo).
fn origin_allowed(headers: &axum::http::HeaderMap, public_origin: Option<&str>) -> bool {
    let Some(origin) = headers.get(axum::http::header::ORIGIN) else { return true };
    let Ok(origin) = origin.to_str() else { return false };
    let Ok(url) = url::Url::parse(origin.trim()) else { return false };
    let Some(host) = url.host_str() else { return false };
    let scheme = url.scheme();
    let mine = authority(scheme, &match url.port() {
        Some(p) => format!("{host}:{p}"),
        None => host.to_string(),
    });
    if public_origin.and_then(|o| url::Url::parse(o.trim()).ok()).is_some_and(|p| p.origin() == url.origin()) {
        return true;
    }
    let header = |name: &str| headers.get(name).and_then(|v| v.to_str().ok()).map(|v| v.split(',').next().unwrap_or("").to_string());
    [header("x-forwarded-host"), header("host")].into_iter().flatten().any(|h| !h.is_empty() && authority(scheme, &h) == mine)
}

/// Whether the browser says the upgrade comes from another origin than the
/// page's own: `Sec-Fetch-Site` other than `same-origin` or `none` (typed
/// address, not a page). Unlike the Origin/Host comparison this does not
/// depend on how a proxy rewrites `Host`; browsers without the header (and
/// clients that are not browsers) are judged by `Origin` alone.
fn fetch_site_foreign(headers: &axum::http::HeaderMap) -> bool {
    headers
        .get("sec-fetch-site")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| !matches!(v.trim().to_ascii_lowercase().as_str(), "same-origin" | "none"))
}

/// Whether `Origin` is the editors' origin (`OFFICE_EDITOR_URL`). Their pages
/// run third-party code on untrusted documents and are usually on the same
/// site (a sibling subdomain or another port), so SameSite cookies go along;
/// they never get a socket, whatever the other checks say.
fn from_editors(headers: &axum::http::HeaderMap, editor_origin: Option<&str>) -> bool {
    let Some(editor) = editor_origin.and_then(|o| url::Url::parse(o).ok()) else { return false };
    headers
        .get(axum::http::header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .and_then(|o| url::Url::parse(o.trim()).ok())
        .is_some_and(|o| o.origin() == editor.origin())
}

/// The refusal for a WebSocket upgrade, if any. A page on another origin
/// must never get the live event stream with the user's cookies: WebSockets
/// have no CORS, and SameSite only keeps cookies to the *site*, so a page on
/// a sibling subdomain or another port (the editors') would get them.
fn refuse_upgrade(headers: &axum::http::HeaderMap, config: &crate::config::AppConfig) -> Option<&'static str> {
    if fetch_site_foreign(headers) {
        return Some("Not from this site");
    }
    let editor = config.office_editor();
    if from_editors(headers, editor.as_ref().map(|e| e.origin.as_str())) {
        return Some("Not from this site");
    }
    if !origin_allowed(headers, config.webauthn_rp_origin.as_deref()) {
        // Refused where session cookies go along cross-site (the demo with
        // DEMO_COOKIE_SAMESITE=none). Elsewhere a browser that sends Origin
        // but not Sec-Fetch-Site is an old one; SameSite keeps other sites'
        // pages signed out, and a proxy that rewrites Host without
        // X-Forwarded-Host must not cut the app off its live updates.
        let demo = &config.demo;
        if demo.mode && demo.cookie_samesite.trim().eq_ignore_ascii_case("none") {
            return Some("Not from this site");
        }
        tracing::debug!("WebSocket from another origin than the Host header names (SameSite cookies keep it signed out)");
    }
    None
}

pub async fn ws_handler(
    ws: WebSocketUpgrade,
    headers: axum::http::HeaderMap,
    services: crate::routes::AppServices,
) -> Response {
    if let Some(why) = refuse_upgrade(&headers, &services.config) {
        return (axum::http::StatusCode::FORBIDDEN, why).into_response();
    }
    let crate::routes::AppServices {
        store,
        transport,
        event_bus,
        idle_manager,
        sync_worker_manager,
        db_pool_manager,
        ..
    } = services;
    let browser_id = headers
        .get_all("cookie")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .find_map(extract_browser_id);

    let Some(browser_id) = browser_id else {
        return (
            axum::http::StatusCode::UNAUTHORIZED,
            "Missing browser session",
        )
            .into_response();
    };

    // Only accounts whose own (HttpOnly) session cookie is presented, as
    // auth_guard requires for every API call; the browser cookie alone is
    // readable by page script and must not be enough.
    let tokens = crate::auth::middleware::session_cookies(&headers);
    // Not for a user who must choose a new password or is disabled: nothing
    // is synced for them until then.
    let flags = db_pool_manager.flags();
    let accounts: Vec<AccountSession> = store
        .get_browser_accounts(&browser_id)
        .into_iter()
        .filter(|a| {
            tokens
                .iter()
                .any(|(id, token)| id == &a.account_id && store.get_account_session(&browser_id, id, token).is_some())
                && !flags.must_change(&a.email)
                && !flags.is_disabled(&a.email)
                && !db_pool_manager.gate().is_closed(&a.user_hash)
        })
        .collect();

    if accounts.is_empty() {
        return (
            axum::http::StatusCode::UNAUTHORIZED,
            "No active accounts",
        )
            .into_response();
    }

    // The server only pushes; what a client sends is read for Close and Pong
    // and otherwise ignored, so a few KB per frame is plenty (the default
    // allows 64 MB messages, buffered before they are dropped).
    ws.max_message_size(WS_MAX_INBOUND).max_frame_size(WS_MAX_INBOUND).on_upgrade(move |socket| {
        handle_socket_multi_account(
            socket,
            store,
            accounts,
            transport,
            event_bus,
            idle_manager,
            sync_worker_manager,
        )
    })
}

async fn handle_socket_multi_account(
    socket: WebSocket,
    store: Arc<crate::auth::session::SessionStore>,
    accounts: Vec<AccountSession>,
    transport: Arc<MailTransport>,
    event_bus: Arc<EventBus>,
    idle_manager: Arc<IdleManager>,
    sync_worker_manager: Arc<super::worker::SyncWorkerManager>,
) {
    tracing::info!(account_count = accounts.len(), "WebSocket connected");

    let mut sync_handles: Vec<tokio::task::JoinHandle<()>> = Vec::new();
    let mut forward_handles: Vec<tokio::task::JoinHandle<()>> = Vec::new();

    let (event_tx, mut event_rx) = mpsc::channel::<(String, crate::realtime::events::MailEvent)>(64);

    for session in &accounts {
        let user_hash = session.user_hash.clone();
        let account_id = session.account_id.clone();

        let mut rx = event_bus.subscribe(&user_hash).await;
        let tx = event_tx.clone();
        let aid = account_id.clone();
        // A sync that finished just before this socket subscribed (the one
        // sign-in starts, while the page loaded) sent its events to nobody:
        // have the client reload what it shows.
        if synced_recently(&super::worker::sync_state(&user_hash), unix_now()) {
            let _ = tx.try_send((aid.clone(), crate::realtime::events::MailEvent::FolderUpdated { folder: None }));
        }

        let forward_handle = tokio::spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(event) => {
                        if tx.send((aid.clone(), event)).await.is_err() {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                }
            }
        });
        forward_handles.push(forward_handle);

        let creds = ImapCredentials {
            host: session.imap_host.clone(),
            port: session.imap_port,
            tls: session.imap_tls,
            email: session.email.clone(),
            password: session.password.clone(),
        };

        if let Some(watch) = super::background::global() {
            watch.remember(&user_hash, creds.clone()).await;
        }

        idle_manager
            .start_idle(
                user_hash.clone(),
                "INBOX".to_string(),
                creds.clone(),
                transport.clone(),
                sync_worker_manager.clone(),
            )
            .await;

        let bell = sync_worker_manager.ensure_worker(user_hash, creds);

        // Keep poking the worker every SYNC_INTERVAL_SECS for as long as this
        // connection is open — the worker itself has no opinion on cadence,
        // it just reacts to wake-ups. Aborted on disconnect below; the worker
        // keeps running for other tabs/callers and self-terminates if nobody
        // rings its bell for a while.
        let keepalive_handle = tokio::spawn(async move {
            let mut interval = tokio::time::interval(
                std::time::Duration::from_secs(super::sync::SYNC_INTERVAL_SECS),
            );
            // The first tick is immediate: a sync at once, so a reconnect
            // (or a page opened after a while) does not wait a whole round.
            loop {
                interval.tick().await;
                bell.notify_one();
            }
        });
        sync_handles.push(keepalive_handle);
    }

    drop(event_tx);

    let (mut ws_tx, mut ws_rx) = socket.split();
    let mut ping_interval = tokio::time::interval(std::time::Duration::from_secs(30));
    // The server is stopping: close with "going away", so the client
    // reconnects (to the restarted server) instead of holding up the shutdown.
    let going_away = crate::shutdown::global().requested();
    tokio::pin!(going_away);

    loop {
        tokio::select! {
            _ = &mut going_away => {
                let frame = axum::extract::ws::CloseFrame { code: axum::extract::ws::close_code::AWAY, reason: "".into() };
                let _ = ws_tx.send(Message::Close(Some(frame))).await;
                break;
            }

            Some((account_id, mail_event)) = event_rx.recv() => {
                let msg = serde_json::json!({
                    "accountId": account_id,
                    "event": mail_event,
                });
                if let Ok(json) = serde_json::to_string(&msg)
                    && ws_tx.send(Message::Text(json.into())).await.is_err()
                {
                    break;
                }
            }

            msg = ws_rx.next() => {
                match msg {
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Ok(Message::Pong(_))) => {}
                    Some(Ok(_)) => {}
                    Some(Err(_)) => break,
                }
            }

            _ = ping_interval.tick() => {
                // An account signed out elsewhere (Settings → Security →
                // Sessions): stop sending its mail events; the client
                // reconnects with what is still signed in.
                if accounts.iter().any(|a| !store.account_signed_in(&a.account_id)) {
                    let _ = ws_tx.send(Message::Close(None)).await;
                    break;
                }
                if ws_tx.send(Message::Ping(vec![].into())).await.is_err() {
                    break;
                }
                if let Some(watch) = super::background::global() {
                    for session in &accounts {
                        watch.touch(&session.user_hash).await;
                    }
                }
            }
        }
    }

    tracing::info!("WebSocket disconnected");

    for handle in sync_handles {
        handle.abort();
    }

    for handle in forward_handles {
        handle.abort();
    }

    for session in &accounts {
        idle_manager.stop_idle(&session.user_hash, "INBOX").await;
        event_bus.cleanup(&session.user_hash).await;
    }
}

#[cfg(test)]
mod tests {
    use super::super::worker::SyncState;
    use super::{origin_allowed, refuse_upgrade, synced_recently};

    #[test]
    fn websocket_origins() {
        let h = |pairs: &[(&'static str, &str)]| {
            let mut m = axum::http::HeaderMap::new();
            for (k, v) in pairs {
                m.insert(*k, v.parse().unwrap());
            }
            m
        };
        assert!(origin_allowed(&h(&[("host", "mail.example.com")]), None), "no Origin: not a browser");
        assert!(origin_allowed(&h(&[("origin", "https://mail.example.com"), ("host", "mail.example.com")]), None));
        assert!(origin_allowed(&h(&[("origin", "https://mail.example.com"), ("host", "mail.example.com:443")]), None));
        assert!(origin_allowed(&h(&[("origin", "http://192.168.1.5:8080"), ("host", "192.168.1.5:8080")]), None));
        assert!(origin_allowed(&h(&[("origin", "https://mail.example.com"), ("host", "rave:3001"), ("x-forwarded-host", "mail.example.com")]), None), "behind a proxy");
        assert!(origin_allowed(&h(&[("origin", "https://mail.example.com"), ("host", "rave:3001")]), Some("https://mail.example.com")), "the configured origin");
        assert!(!origin_allowed(&h(&[("origin", "https://evil.example"), ("host", "mail.example.com")]), None));
        assert!(!origin_allowed(&h(&[("origin", "http://mail.example.com"), ("host", "mail.example.com:443")]), None), "another scheme's port");
        assert!(!origin_allowed(&h(&[("origin", "null"), ("host", "mail.example.com")]), None));
    }

    /// A page on another origin of the same site (the editors' on a sibling
    /// subdomain or another port) gets no socket, though SameSite cookies go
    /// along; Rave's own pages (browser, PWA, the Android app's WebView,
    /// which loads the server's URL, and the dev server's proxy, which the
    /// browser sees as the page's own origin) and non-browsers do.
    #[test]
    fn websocket_upgrades_from_other_origins_are_refused() {
        let h = |pairs: &[(&'static str, &str)]| {
            let mut m = axum::http::HeaderMap::new();
            for (k, v) in pairs {
                m.insert(*k, v.parse().unwrap());
            }
            m
        };
        let mut config: crate::config::AppConfig = figment::Figment::new().extract().unwrap();
        config.files_enabled = true;
        config.office_editor_url = Some("https://office.example.com".into());
        let ok = |pairs: &[(&'static str, &str)], config: &crate::config::AppConfig| refuse_upgrade(&h(pairs), config).is_none();
        // Rave's own page.
        assert!(ok(&[("origin", "https://mail.example.com"), ("host", "mail.example.com"), ("sec-fetch-site", "same-origin")], &config));
        // Not a browser.
        assert!(ok(&[("host", "mail.example.com")], &config));
        // The dev server's proxy: the browser's origin is the dev server's, Host is the backend's.
        assert!(ok(&[("origin", "http://localhost:3000"), ("host", "localhost:3001"), ("sec-fetch-site", "same-origin")], &config));
        // A proxy that rewrites Host, old browser without Sec-Fetch-Site: as before.
        assert!(ok(&[("origin", "https://mail.example.com"), ("host", "rave:3001")], &config));
        // The editors' page: same site, so its cookies would go along.
        assert!(!ok(&[("origin", "https://office.example.com"), ("host", "mail.example.com"), ("sec-fetch-site", "same-site")], &config));
        assert!(!ok(&[("origin", "https://office.example.com"), ("host", "mail.example.com")], &config), "by Origin when the browser sends no Sec-Fetch-Site");
        assert!(!ok(&[("origin", "https://office.example.com"), ("host", "office.example.com"), ("x-forwarded-host", "office.example.com")], &config), "even when a proxy names the editors' host");
        // Another port on the same host is same-site too.
        config.office_editor_url = Some("https://mail.example.com:8443".into());
        assert!(!ok(&[("origin", "https://mail.example.com:8443"), ("host", "mail.example.com:8443")], &config));
        assert!(!ok(&[("origin", "https://mail.example.com:8443"), ("host", "mail.example.com"), ("sec-fetch-site", "same-site")], &config));
        // Any other origin the browser calls same-site or cross-site.
        assert!(!ok(&[("origin", "https://blog.example.com"), ("host", "mail.example.com"), ("sec-fetch-site", "same-site")], &config));
        assert!(!ok(&[("origin", "https://evil.example"), ("host", "mail.example.com"), ("sec-fetch-site", "cross-site")], &config));
        // Typed address or bookmark (no initiating page).
        assert!(ok(&[("host", "mail.example.com"), ("sec-fetch-site", "none")], &config));
    }

    /// A client connecting right after a sync (the one sign-in starts) is told
    /// to reload; after a quiet round it is not.
    #[test]
    fn a_sync_within_one_round_counts_as_recent() {
        let now = 1_000_000;
        let at = |t: i64| SyncState { last_ok: Some(t), last_error: None };
        assert!(synced_recently(&at(now - 2), now));
        assert!(synced_recently(&at(now - 30), now));
        assert!(!synced_recently(&at(now - 31), now));
        assert!(!synced_recently(&SyncState::default(), now));
    }
}
