//! Google calendar accounts (see `crate::calendar::google`).
//!
//! - `GET  /api/calendar/google`                 accounts and their calendars
//! - `GET  /api/calendar/google/connect?hint=&tasks=&contacts=&drive=&return=` Google's login URL (`hint`: the address to
//!   sign in as; `tasks`, `contacts`, `drive`: also ask for those scopes, `drive` alone without the calendar's;
//!   `return`: where the browser goes afterwards, `settings` (default) or `files-import`)
//! - `GET  /api/calendar/google/callback`        where Google returns the browser (no session header)
//! - `PUT  /api/calendar/google/calendars`       show or hide a calendar
//! - `POST /api/calendar/google/sync`            sync now
//! - `DELETE /api/calendar/google/accounts/{id}?tasks=keep|remove&contacts=keep|remove` disconnect an account (its task
//!   lists and contacts kept in Rave by default)

use std::sync::Arc;

use axum::extract::{Path, Query};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::Deserialize;

use crate::auth::session::SessionState;
use crate::calendar::google;
use crate::db;
use crate::error::AppError;

fn service() -> Result<&'static Arc<google::GoogleCalendar>, AppError> {
    google::global().ok_or_else(|| AppError::ServiceUnavailable("Google calendars are not set up on this server".to_string()))
}

pub async fn list(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
) -> Result<Response, AppError> {
    let configured = google::global().is_some();
    let accounts = db::pool::with_user_db(&pool, &session.user_hash, google::list_accounts)
        .await
        .map_err(AppError::InternalError)?;
    Ok(Json(serde_json::json!({ "configured": configured, "accounts": accounts })).into_response())
}

const NONCE_COOKIE: &str = "rav_google_oauth";

#[derive(Deserialize)]
pub struct ConnectQuery {
    hint: Option<String>,
    /// `1`: started in the Android app (see `super::oauth_bounce`).
    app: Option<String>,
    /// `1`: also ask for Google Tasks (`crate::tasks::google`).
    tasks: Option<String>,
    /// `1`: also ask for Google Contacts (`crate::contacts::google`).
    contacts: Option<String>,
    /// `1`: also ask for Google Drive, read only (`crate::files_import::drive`).
    drive: Option<String>,
    /// Where to return to (`google::ReturnTo`, allow-listed): `settings`
    /// (default) or `files-import`. Anything else is refused.
    #[serde(rename = "return")]
    return_to: Option<String>,
}

/// The allow-listed return target of a connect (none: Settings).
pub(crate) fn return_target(v: Option<&str>) -> Result<google::ReturnTo, AppError> {
    match v {
        None | Some("") => Ok(google::ReturnTo::Settings),
        Some(t) => google::ReturnTo::parse(t).ok_or_else(|| AppError::BadRequest("Invalid return".to_string())),
    }
}

pub async fn connect(
    Extension(session): Extension<SessionState>,
    Extension(config): Extension<Arc<crate::config::AppConfig>>,
    crate::routes::SecureCookies(secure): crate::routes::SecureCookies,
    Query(q): Query<ConnectQuery>,
) -> Result<Response, AppError> {
    let nonce = crate::auth::session::SessionStore::generate_token();
    // PKCE (S256): the verifier stays in the HttpOnly cookie, next to the nonce.
    let (verifier, challenge) = crate::fetch::oauth::pkce_pair();
    let yes = |v: &Option<String>| matches!(v.as_deref(), Some("1" | "true"));
    let (app, tasks, contacts, drive) = (yes(&q.app), yes(&q.tasks), yes(&q.contacts), yes(&q.drive));
    let to = return_target(q.return_to.as_deref())?;
    let svc = service()?;
    let flow = google::Flow { app, to };
    let url = svc.auth_url_with(&session.user_hash, &nonce, &challenge, q.hint.as_deref(), flow, google::Extra { tasks, contacts, drive });
    // Lax, so it comes back with Google's top-level redirect to the callback.
    let secure = if secure { " Secure;" } else { "" };
    let base = config.base_path.clone().unwrap_or_default();
    let cookie = format!(
        "{NONCE_COOKIE}={}; HttpOnly;{secure} SameSite=Lax; Path={base}/api/calendar/google; Max-Age={}",
        crate::fetch::oauth::cookie_value(&nonce, &verifier),
        crate::calendar::google::STATE_TTL_SECS
    );
    let mut res = Json(serde_json::json!({ "url": url })).into_response();
    if let Ok(v) = axum::http::HeaderValue::from_str(&cookie) {
        res.headers_mut().insert(header::SET_COOKIE, v);
    }
    Ok(res)
}

fn nonce_cookie(headers: &axum::http::HeaderMap) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|kv| kv.trim().strip_prefix(&format!("{NONCE_COOKIE}=")).map(str::to_string))
}

#[derive(Deserialize)]
pub struct CallbackQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
    /// `1`: the app reloaded this callback in its WebView after a bounce;
    /// never bounced again (see `super::oauth_bounce`).
    from_app: Option<String>,
}

/// Where the callback sends the browser: Settings → Accounts, or Files with
/// its import dialog (`to`), the outcome in the query (`google=<status>`,
/// and when connected `account=<address>&connected=<features>`; Files also
/// gets `google_for=files-import`). Never a URL from the request.
pub(crate) fn return_location(base: &str, to: google::ReturnTo, status: &str, connected: Option<&google::Connected>) -> String {
    let mut q = url::form_urlencoded::Serializer::new(String::new());
    q.append_pair("google", status);
    if let Some(c) = connected {
        q.append_pair("account", &c.email).append_pair("connected", &c.features.names());
    }
    let hash = match to {
        google::ReturnTo::Settings => "#/settings/accounts",
        google::ReturnTo::FilesImport => {
            q.append_pair("google_for", to.as_str());
            "#/files"
        }
    };
    format!("{base}/mail?{}{hash}", q.finish())
}

/// The callback's outcome: `connected`, or `no_drive` when a connect for
/// Drive (from Files) came back without the Drive scope (the user unticked
/// it on Google's page).
pub(crate) fn connected_status(to: google::ReturnTo, asked: google::Features, c: &google::Connected) -> &'static str {
    if to == google::ReturnTo::FilesImport && asked.drive && !c.granted.drive { "no_drive" } else { "connected" }
}

/// Google sends the browser here after login. The user comes from the signed
/// `state` (this request carries no session header); the page then returns
/// to where the connect was started (`google::ReturnTo`: Settings → Accounts
/// → Connected accounts, or Files → Import) with the outcome in the query.
pub async fn callback(
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Extension(config): Extension<Arc<crate::config::AppConfig>>,
    Extension(fetch): Extension<Option<Arc<crate::fetch::FetchService>>>,
    crate::routes::SecureCookies(secure): crate::routes::SecureCookies,
    Query(q): Query<CallbackQuery>,
    headers: axum::http::HeaderMap,
) -> Response {
    // The same redirect URI serves "Sign in with Google" in Other accounts.
    if q.state.as_deref().is_some_and(|s| s.starts_with(crate::fetch::oauth::STATE_PREFIX)) {
        let q = crate::routes::fetch_accounts::OAuthCallback { code: q.code, state: q.state, error: q.error, from_app: q.from_app };
        return crate::routes::fetch_accounts::oauth_finish(fetch, &config, q, &headers, secure).await;
    }
    let base = config.base_path.clone().unwrap_or_default();
    let secure = if secure { " Secure;" } else { "" };
    // The nonce and PKCE verifier are single-use: the cookie goes on the way back.
    let clear = format!("{NONCE_COOKIE}=; HttpOnly;{secure} SameSite=Lax; Path={base}/api/calendar/google; Max-Age=0");
    let back = |to: google::ReturnTo, status: &str, connected: Option<&google::Connected>| {
        (
            axum::http::StatusCode::SEE_OTHER,
            [(header::LOCATION, return_location(&base, to, status, connected)), (header::SET_COOKIE, clear.clone())],
        )
            .into_response()
    };
    let Ok(svc) = service() else { return back(google::ReturnTo::Settings, "unavailable", None) };
    let cookie = nonce_cookie(&headers);
    // Where it was started (a state that does not open: Settings).
    let opened = q.state.as_deref().and_then(|s| svc.open_state(s));
    let to = opened.as_ref().map(|st| st.to).unwrap_or_default();
    // Started in the app and back in its Custom Tab (no cookie of this
    // sign-in here): hand it to the app, which loads it in its WebView.
    // Never when the app already reloaded it (`from_app=1`): no loop.
    if let Some(state) = q.state.as_deref()
        && !super::oauth_bounce::is_from_app(q.from_app.as_deref())
        && svc.verify_state(state, cookie.as_deref()).is_none()
        && opened.as_ref().is_some_and(|st| st.app)
    {
        return crate::routes::oauth_bounce::bounce(svc.redirect_uri(), q.code.as_deref(), q.error.as_deref(), state);
    }
    if q.error.is_some() {
        return back(to, "cancelled", None);
    }
    let (Some(code), Some(state)) = (q.code, q.state) else { return back(to, "failed", None) };
    let Some((st, verifier)) = svc.verify_state(&state, cookie.as_deref()) else { return back(to, "expired", None) };
    match svc.connect(&pool, &st.user_hash, &code, &verifier, st.asked).await {
        Ok(c) => {
            tracing::info!(account = %c.email, connected = %c.features.names(), "Google account connected");
            let svc = Arc::clone(svc);
            let user_hash = st.user_hash.clone();
            tokio::spawn(async move {
                if let Err(e) = svc.sync_user(&pool, &user_hash).await {
                    tracing::warn!(error = %e, "First Google calendar sync failed");
                }
            });
            back(st.to, connected_status(st.to, st.asked, &c), Some(&c))
        }
        Err(e) => {
            tracing::warn!(error = %e, "Connecting Google account failed");
            back(st.to, "failed", None)
        }
    }
}

#[derive(Deserialize)]
pub struct SelectBody {
    account_id: i64,
    calendar_id: String,
    selected: bool,
}

pub async fn select(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Json(b): Json<SelectBody>,
) -> Result<Response, AppError> {
    db::pool::with_user_db(&pool, &session.user_hash, move |conn| google::set_selected(conn, b.account_id, &b.calendar_id, b.selected))
        .await
        .map_err(AppError::InternalError)?;
    if b.selected {
        let svc = service()?;
        svc.sync_user(&pool, &session.user_hash).await.map_err(AppError::ServiceUnavailable)?;
    }
    Ok(Json(serde_json::json!({ "status": "ok" })).into_response())
}

pub async fn sync_now(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
) -> Result<Response, AppError> {
    service()?.sync_user(&pool, &session.user_hash).await.map_err(AppError::ServiceUnavailable)?;
    Ok(Json(serde_json::json!({ "status": "ok" })).into_response())
}

#[derive(Deserialize)]
pub struct DisconnectQuery {
    /// "keep" (default): its task lists stay in Rave as lists of its own;
    /// "remove": forgotten in Rave (they stay at Google).
    tasks: Option<String>,
    /// The same for its contacts.
    contacts: Option<String>,
}

/// `keep` (or nothing): true; `remove`: false.
pub(crate) fn keep_choice(v: Option<&str>, what: &str) -> Result<bool, AppError> {
    match v {
        None | Some("keep") => Ok(true),
        Some("remove") => Ok(false),
        Some(_) => Err(AppError::BadRequest(format!("Invalid {what}"))),
    }
}

pub async fn disconnect(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Path(id): Path<i64>,
    Query(q): Query<DisconnectQuery>,
) -> Result<Response, AppError> {
    let keep = google::Keep { tasks: keep_choice(q.tasks.as_deref(), "tasks")?, contacts: keep_choice(q.contacts.as_deref(), "contacts")? };
    service()?.disconnect_keeping(&pool, &session.user_hash, id, 0, keep).await.map_err(AppError::InternalError)?;
    Ok(Json(serde_json::json!({ "status": "ok" })).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use google::{Connected, Features, ReturnTo};

    #[test]
    fn a_connect_returns_only_to_an_allow_listed_target() {
        assert_eq!(return_target(None).unwrap(), ReturnTo::Settings);
        assert_eq!(return_target(Some("")).unwrap(), ReturnTo::Settings);
        assert_eq!(return_target(Some("settings")).unwrap(), ReturnTo::Settings);
        assert_eq!(return_target(Some("files-import")).unwrap(), ReturnTo::FilesImport);
        for bad in ["https://evil.example/", "//evil.example", "/mail#/files", "files", "Files-Import", "files-import "] {
            assert!(matches!(return_target(Some(bad)), Err(AppError::BadRequest(_))), "{bad}");
        }
    }

    #[test]
    fn the_callback_goes_back_where_the_connect_started_with_what_it_turned_on() {
        let c = Connected {
            email: "anna+x@example.com".into(),
            features: Features { drive: true, ..Default::default() },
            granted: Features { calendar: true, drive: true, ..Default::default() },
        };
        assert_eq!(
            return_location("/rave", ReturnTo::FilesImport, "connected", Some(&c)),
            "/rave/mail?google=connected&account=anna%2Bx%40example.com&connected=drive&google_for=files-import#/files"
        );
        assert_eq!(return_location("", ReturnTo::FilesImport, "cancelled", None), "/mail?google=cancelled&google_for=files-import#/files");
        // Settings as before, with what was connected.
        let c = Connected { features: Features { calendar: true, contacts: true, ..Default::default() }, ..c };
        assert_eq!(
            return_location("", ReturnTo::Settings, "connected", Some(&c)),
            "/mail?google=connected&account=anna%2Bx%40example.com&connected=calendar%2Ccontacts#/settings/accounts"
        );
        assert_eq!(return_location("", ReturnTo::Settings, "expired", None), "/mail?google=expired#/settings/accounts");
    }

    #[test]
    fn a_drive_connect_without_the_drive_grant_says_so() {
        let asked = Features { drive: true, ..Default::default() };
        let granted = Features { calendar: true, ..Default::default() };
        let c = Connected { email: "a@example.com".into(), features: Features::connected(asked, granted, Some(granted)), granted };
        assert_eq!(connected_status(ReturnTo::FilesImport, asked, &c), "no_drive");
        let c = Connected { granted: Features { drive: true, ..granted }, ..c };
        assert_eq!(connected_status(ReturnTo::FilesImport, asked, &c), "connected");
        // From Settings (no Drive asked): connected.
        let cal = Features { calendar: true, ..Default::default() };
        let c = Connected { granted: cal, features: cal, ..c };
        assert_eq!(connected_status(ReturnTo::Settings, cal, &c), "connected");
    }
}
