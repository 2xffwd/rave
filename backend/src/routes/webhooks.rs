//! Settings → Webhooks (session auth + CSRF; `crate::webhooks`, docs/webhooks.md):
//!
//! - `GET /api/webhooks`: the user's hooks (never the URL or a secret: only
//!   `scheme://host[:port]`), with what the page needs to explain itself.
//! - `POST /api/webhooks` `{name, url, events[], options?, token_id?}`: make
//!   one (needs a recent re-authentication); the secret is in this response only.
//! - `PATCH /api/webhooks/{id}` `{name?, url?, events?, options?, enabled?,
//!   token_id?}`: a new URL, more events, wider chat options, more mail
//!   folders (`options.mail_folders`, `mail_folder_list`) or turning it
//!   on need a recent re-authentication; narrowing does not.
//! - `POST /api/webhooks/{id}/secret` `{grace?}`: a new secret (shown once);
//!   with `grace` (default) the old one also signs for a day.
//! - `POST /api/webhooks/{id}/test`: send `webhook.test` now.
//! - `GET /api/webhooks/{id}/deliveries`: the delivery log and recent events.
//! - `POST /api/webhooks/{id}/deliveries/{event_id}/redeliver`: queue one again.
//! - `DELETE /api/webhooks/{id}`: delete it with its queue and log.
//!
//! Every change goes into the agents' activity log (`db::mcp_audit`, tool
//! `webhook_changed`), next to token changes.

use std::sync::Arc;

use axum::extract::{Path, Query};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::auth::session::SessionState;
use crate::db;
use crate::db::server::{ServerDb, with_server_db};
use crate::error::{AppError, codes};
use crate::routes::admin::AdminState;
use crate::routes::auth::json_error;
use crate::webhooks::{self as hooks, HookOptions, Webhooks};

fn db_error(e: String) -> AppError {
    AppError::InternalError(format!("Database error: {e}"))
}

fn service() -> Result<&'static Arc<Webhooks>, AppError> {
    hooks::global().ok_or_else(|| AppError::NotFound("Webhooks are turned off on this server".into()).with_code(codes::WEBHOOKS_DISABLED))
}

fn reauth() -> Response {
    json_error(StatusCode::UNAUTHORIZED, codes::REAUTH_REQUIRED, "Enter your password again to continue")
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// A hook as the page shows it.
#[derive(Debug, Serialize)]
pub struct HookView {
    pub id: String,
    pub name: String,
    /// `scheme://host[:port]`; the path may hold a secret and is never shown again.
    pub target: String,
    pub events: Vec<String>,
    pub scopes: Vec<String>,
    pub options: HookOptions,
    pub token_id: Option<String>,
    pub enabled: bool,
    pub disabled_reason: Option<String>,
    pub fail_streak: i64,
    pub last_success_at: Option<i64>,
    pub last_attempt_at: Option<i64>,
    pub last_error: Option<String>,
    /// Until when the previous secret also signs.
    pub previous_secret_until: Option<i64>,
    pub queued: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

fn view(h: &db::webhooks::Hook, queued: i64) -> HookView {
    HookView {
        id: h.id.clone(),
        name: h.name.clone(),
        target: h.url_display.clone(),
        events: h.events.split_whitespace().map(str::to_string).collect(),
        scopes: h.scopes.split_whitespace().map(str::to_string).collect(),
        options: HookOptions::parse(&h.options),
        token_id: h.token_id.clone(),
        enabled: h.enabled,
        disabled_reason: h.disabled_reason.clone(),
        fail_streak: h.fail_streak,
        last_success_at: h.last_success_at,
        last_attempt_at: h.last_attempt_at,
        last_error: h.last_error.clone(),
        previous_secret_until: h.prev_secret_until.filter(|t| *t > now()),
        queued,
        created_at: h.created_at,
        updated_at: h.updated_at,
    }
}

async fn chat_available(user: &str) -> bool {
    #[cfg(feature = "matrix")]
    {
        crate::routes::chat::chat_available(user).await
    }
    #[cfg(not(feature = "matrix"))]
    {
        let _ = user;
        false
    }
}

pub async fn list(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
) -> Result<Response, AppError> {
    let svc = service()?;
    let rows = db::pool::with_user_db(&pool, &session.user_hash, |c| {
        let hooks = db::webhooks::list(c)?;
        hooks.into_iter().map(|h| Ok((db::webhooks::queued_count(c, &h.id)?, h))).collect::<Result<Vec<_>, String>>()
    })
    .await
    .map_err(db_error)?;
    let login_kept = crate::realtime::background::global().and_then(|w| w.status(&session.user_hash)).is_some();
    Ok(Json(json!({
        "webhooks": rows.iter().map(|(q, h)| view(h, *q)).collect::<Vec<_>>(),
        "max": hooks::MAX_PER_USER,
        "private_hosts": svc.http().allows_private(),
        "chat_available": chat_available(&session.user_hash).await,
        "login_kept": login_kept,
        "replay_window_secs": hooks::REPLAY_WINDOW_SECS,
    }))
    .into_response())
}

fn check_name(name: &str) -> Result<String, AppError> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err(AppError::BadRequest("Enter a name".into()).with_code(codes::NAME_REQUIRED));
    }
    if name.chars().count() > hooks::MAX_NAME_CHARS || name.chars().any(char::is_control) {
        return Err(AppError::BadRequest("The name is too long".into()).with_code(codes::NAME_TOO_LONG));
    }
    Ok(name)
}

fn check_url(svc: &Webhooks, url: &str) -> Result<(String, String), AppError> {
    let parsed = svc.http().check_url(url).map_err(|r| {
        AppError::BadRequest("This address cannot be used for a webhook".into()).with_code(codes::WEBHOOK_URL_REFUSED).with_detail(r.code)
    })?;
    Ok((parsed.to_string(), hooks::url_display(&parsed)))
}

/// Events and scopes, refusing chat where the user has no chat.
async fn check_events(user: &str, events: &[String]) -> Result<(String, String), AppError> {
    let (events, scopes) = hooks::event_lists(events).map_err(AppError::BadRequest)?;
    if events.split(' ').any(|e| e == hooks::EVENT_CHAT) && !chat_available(user).await {
        return Err(AppError::BadRequest("Chat is not set up on this server".into()));
    }
    Ok((events, scopes))
}

/// An agent token the hook belongs to: the user's own, covering the hook's scopes.
async fn check_token(server_db: &Arc<ServerDb>, user: &str, token_id: &str, scopes: &str) -> Result<(), AppError> {
    let id = token_id.to_string();
    let stored = with_server_db(server_db, move |c| db::app_tokens::find(c, &id)).await.map_err(db_error)?;
    let Some(t) = stored.filter(|t| t.user_hash == user && crate::auth::app_tokens::is_mcp(&t.scope)) else {
        return Err(AppError::BadRequest("No such agent token".into()));
    };
    if let Some(missing) = scopes.split_whitespace().find(|s| !t.scope.split_whitespace().any(|x| x == *s)) {
        return Err(AppError::BadRequest(format!("The agent token lacks the {missing} permission")));
    }
    Ok(())
}

async fn audit(pool: &db::pool::DbPoolManager, user: &str, hook_id: &str, name: &str, summary: serde_json::Value) {
    let (hook_id, name, summary) = (hook_id.to_string(), name.to_string(), summary.to_string());
    let r = db::pool::with_user_db(pool, user, move |c| {
        db::mcp_audit::record(
            c,
            &db::mcp_audit::NewEntry {
                at: now(),
                token_id: &hook_id,
                token_name: &name,
                tool: WEBHOOK_CHANGED,
                args_summary: &summary,
                outcome: "ok",
                result_count: None,
                error: None,
                duration_ms: 0,
                detail: None,
            },
        )
    })
    .await;
    if let Err(e) = r {
        tracing::warn!(error = %e, "Could not log the webhook change");
    }
}

/// The activity log's name for a webhook change (not a tool).
pub const WEBHOOK_CHANGED: &str = "webhook_changed";

fn no_store(mut resp: Response) -> Response {
    resp.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

#[derive(Deserialize)]
pub struct CreateRequest {
    pub name: String,
    pub url: String,
    pub events: Vec<String>,
    #[serde(default)]
    pub options: Option<HookOptions>,
    #[serde(default)]
    pub token_id: Option<String>,
}

pub async fn create(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Extension(server_db): Extension<Arc<ServerDb>>,
    Extension(admin): Extension<Arc<AdminState>>,
    Json(req): Json<CreateRequest>,
) -> Result<Response, AppError> {
    let svc = service()?;
    let name = check_name(&req.name)?;
    let (url, display) = check_url(svc, &req.url)?;
    let (events, scopes) = check_events(&session.user_hash, &req.events).await?;
    let options = req.options.unwrap_or_default().normalized().map_err(AppError::BadRequest)?;
    let token_id = req.token_id.filter(|t| !t.is_empty());
    if let Some(t) = &token_id {
        check_token(&server_db, &session.user_hash, t, &scopes).await?;
    }
    // A stolen session must not set up a silent, lasting feed.
    if !admin.recently_authenticated(&session.account_id) {
        return Ok(reauth());
    }
    let id = hooks::new_hook_id();
    let secret = hooks::new_secret();
    let at = now();
    let hook = db::webhooks::Hook {
        id: id.clone(),
        name: name.clone(),
        url_sealed: svc.seal_url(&session.user_hash, &id, &url),
        url_display: display,
        secret_sealed: svc.seal_secret(&session.user_hash, &id, &secret),
        prev_secret_sealed: None,
        prev_secret_until: None,
        scopes,
        events,
        options: serde_json::to_string(&options).unwrap_or_else(|_| "{}".into()),
        token_id,
        enabled: true,
        disabled_reason: None,
        fail_streak: 0,
        first_fail_at: None,
        last_success_at: None,
        last_error: None,
        last_attempt_at: None,
        created_at: at,
        updated_at: at,
    };
    let row = hook.clone();
    let added = db::pool::with_user_db(&pool, &session.user_hash, move |c| {
        let added = db::webhooks::insert(c, &row, hooks::MAX_PER_USER)?;
        if added {
            // Only mail that arrives from now on (docs/webhooks.md, Events).
            db::webhooks::set_mail_baseline(c, &row.id, db::webhooks::inbox_baseline(c)?)?;
            db::webhooks::set_mail_since(c, &row.id, row.created_at)?;
        }
        Ok(added)
    })
    .await
    .map_err(db_error)?;
    if !added {
        return Err(AppError::BadRequest(format!("At most {} webhooks; delete one first", hooks::MAX_PER_USER)).with_code(codes::WEBHOOK_LIMIT));
    }
    svc.changed(&session.user_hash);
    tracing::info!(hook = %id, host = %hook.url_display, "Webhook created");
    audit(&pool, &session.user_hash, &id, &name, json!({ "action": "created", "events": hook.events, "target": hook.url_display })).await;
    let body = json!({ "webhook": view(&hook, 0), "secret": secret });
    Ok(no_store((StatusCode::CREATED, Json(body)).into_response()))
}

#[derive(Deserialize)]
pub struct UpdateRequest {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub events: Option<Vec<String>>,
    #[serde(default)]
    pub options: Option<HookOptions>,
    #[serde(default)]
    pub enabled: Option<bool>,
    /// `""` unlinks the agent token.
    #[serde(default)]
    pub token_id: Option<String>,
}

async fn load(pool: &db::pool::DbPoolManager, user: &str, id: &str) -> Result<db::webhooks::Hook, AppError> {
    let id = id.to_string();
    db::pool::with_user_db(pool, user, move |c| db::webhooks::get(c, &id))
        .await
        .map_err(db_error)?
        .ok_or_else(|| AppError::NotFound("No such webhook".into()))
}

pub async fn update(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Extension(server_db): Extension<Arc<ServerDb>>,
    Extension(admin): Extension<Arc<AdminState>>,
    Path(id): Path<String>,
    Json(req): Json<UpdateRequest>,
) -> Result<Response, AppError> {
    let svc = service()?;
    let user = session.user_hash.clone();
    let old = load(&pool, &user, &id).await?;
    let mut h = old.clone();
    let mut widens = false;
    let mut changes = serde_json::Map::new();
    if let Some(name) = &req.name {
        h.name = check_name(name)?;
    }
    if let Some(url) = &req.url {
        let (url, display) = check_url(svc, url)?;
        h.url_sealed = svc.seal_url(&user, &h.id, &url);
        h.url_display = display;
        widens = true;
        changes.insert("target".into(), json!(h.url_display));
    }
    if let Some(events) = &req.events {
        let (events, scopes) = check_events(&user, events).await?;
        if events.split(' ').any(|e| !old.has_event(e)) {
            widens = true;
        }
        h.events = events;
        h.scopes = scopes;
        changes.insert("events".into(), json!(h.events));
    }
    let mut more_folders = false;
    if let Some(options) = req.options.clone() {
        let options = options.normalized().map_err(AppError::BadRequest)?;
        let before = HookOptions::parse(&old.options);
        if before.widened_by(&options) {
            widens = true;
        }
        if options.mail_folders != before.mail_folders || options.mail_folder_list != before.mail_folder_list {
            // Which of the picked folders "All folders" leaves out, by their flags.
            let folders = db::pool::with_user_db(&pool, &user, db::folders::get_all_folders).await.map_err(db_error)?;
            let excluded = |name: &str| {
                let flags = folders.iter().find(|f| f.name == name).map_or("", |f| f.flags.as_str());
                hooks::folders::excluded_from_all(name, flags)
            };
            more_folders = before.folders_widened_by(&options, excluded);
            widens |= more_folders;
        }
        h.options = serde_json::to_string(&options).unwrap_or_else(|_| "{}".into());
        changes.insert("options".into(), json!(options));
    }
    if let Some(t) = &req.token_id {
        h.token_id = Some(t.clone()).filter(|t| !t.is_empty());
        changes.insert("token_id".into(), json!(h.token_id));
    }
    if let Some(t) = &h.token_id {
        check_token(&server_db, &user, t, &h.scopes).await?;
    }
    if let Some(enabled) = req.enabled {
        if enabled && !old.enabled {
            widens = true;
            h.fail_streak = 0;
            h.first_fail_at = None;
            h.disabled_reason = None;
        }
        if !enabled && old.enabled {
            h.disabled_reason = Some(hooks::reasons::USER.into());
        }
        h.enabled = enabled;
        changes.insert("enabled".into(), json!(enabled));
    }
    if widens && !admin.recently_authenticated(&session.account_id) {
        return Ok(reauth());
    }
    h.updated_at = now();
    let row = h.clone();
    // Turned on, or given new-mail events: mail from before does not count.
    let rebase = h.enabled
        && h.has_event(hooks::EVENT_MAIL)
        && (!old.enabled || !old.has_event(hooks::EVENT_MAIL));
    // Mail filed into folders the hook did not cover before is not news either.
    let rebase_folders = h.enabled && h.has_event(hooks::EVENT_MAIL) && (rebase || more_folders);
    let saved = db::pool::with_user_db(&pool, &user, move |c| {
        let saved = db::webhooks::save(c, &row)?;
        if saved && rebase {
            db::webhooks::set_mail_baseline(c, &row.id, db::webhooks::inbox_baseline(c)?)?;
        }
        if saved && rebase_folders {
            db::webhooks::set_mail_since(c, &row.id, row.updated_at)?;
        }
        Ok(saved)
    })
    .await
    .map_err(db_error)?;
    if !saved {
        return Err(AppError::NotFound("No such webhook".into()));
    }
    svc.changed(&user);
    tracing::info!(hook = %h.id, "Webhook changed");
    if !changes.is_empty() {
        changes.insert("action".into(), json!("changed"));
        audit(&pool, &user, &h.id, &h.name, serde_json::Value::Object(changes)).await;
    }
    let hid = h.id.clone();
    let queued = db::pool::with_user_db(&pool, &user, move |c| db::webhooks::queued_count(c, &hid)).await.unwrap_or(0);
    Ok(Json(json!({ "webhook": view(&h, queued) })).into_response())
}

#[derive(Deserialize, Default)]
pub struct RotateRequest {
    #[serde(default)]
    pub grace: Option<bool>,
}

pub async fn rotate_secret(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Extension(admin): Extension<Arc<AdminState>>,
    Path(id): Path<String>,
    body: Option<Json<RotateRequest>>,
) -> Result<Response, AppError> {
    let svc = service()?;
    let user = session.user_hash.clone();
    let mut h = load(&pool, &user, &id).await?;
    if !admin.recently_authenticated(&session.account_id) {
        return Ok(reauth());
    }
    let grace = body.map(|Json(b)| b).unwrap_or_default().grace.unwrap_or(true);
    let secret = hooks::new_secret();
    let at = now();
    if grace {
        h.prev_secret_sealed = Some(h.secret_sealed.clone());
        h.prev_secret_until = Some(at + hooks::ROTATION_GRACE_SECS);
    } else {
        h.prev_secret_sealed = None;
        h.prev_secret_until = None;
    }
    h.secret_sealed = svc.seal_secret(&user, &h.id, &secret);
    h.updated_at = at;
    let row = h.clone();
    db::pool::with_user_db(&pool, &user, move |c| db::webhooks::save(c, &row)).await.map_err(db_error)?;
    tracing::info!(hook = %h.id, grace, "Webhook secret rotated");
    audit(&pool, &user, &h.id, &h.name, json!({ "action": "secret_rotated", "grace": grace })).await;
    let hid = h.id.clone();
    let queued = db::pool::with_user_db(&pool, &user, move |c| db::webhooks::queued_count(c, &hid)).await.unwrap_or(0);
    Ok(no_store(Json(json!({ "webhook": view(&h, queued), "secret": secret })).into_response()))
}

pub async fn test(
    Extension(session): Extension<SessionState>,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let svc = service()?;
    match svc.send_test(&session.user_hash, &session.email, &id).await {
        Ok(sent) => {
            let ok = sent.status.is_some_and(|s| (200..300).contains(&s));
            Ok(Json(json!({ "ok": ok, "status": sent.status, "error": sent.error, "duration_ms": sent.duration_ms })).into_response())
        }
        Err(e) if e == "rate_limited" => Err(AppError::Status {
            status: StatusCode::TOO_MANY_REQUESTS,
            code: codes::RATE_LIMITED,
            message: "Wait a few seconds before sending another test".into(),
        }),
        Err(e) if e == "not_found" => Err(AppError::NotFound("No such webhook".into())),
        Err(e) => Err(AppError::InternalError(format!("Webhook test: {e}"))),
    }
}

#[derive(Deserialize)]
pub struct LogQuery {
    #[serde(default)]
    pub limit: Option<i64>,
}

pub async fn deliveries(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Path(id): Path<String>,
    Query(q): Query<LogQuery>,
) -> Result<Response, AppError> {
    service()?;
    let limit = q.limit.unwrap_or(50).clamp(1, db::webhooks::LOG_MAX_PER_HOOK);
    load(&pool, &session.user_hash, &id).await?;
    let (attempts, events) = db::pool::with_user_db(&pool, &session.user_hash, move |c| {
        Ok((db::webhooks::attempts(c, &id, limit)?, db::webhooks::recent_events(c, &id, limit)?))
    })
    .await
    .map_err(db_error)?;
    Ok(Json(json!({ "attempts": attempts, "events": events })).into_response())
}

pub async fn redeliver(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Path((id, event_id)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let svc = service()?;
    let user = session.user_hash.clone();
    load(&pool, &user, &id).await?;
    let queued = db::pool::with_user_db(&pool, &user, move |c| db::webhooks::redeliver(c, &id, &event_id, now()))
        .await
        .map_err(db_error)?;
    if !queued {
        return Err(AppError::NotFound("That event is not kept any more".into()));
    }
    svc.changed(&user);
    Ok(Json(json!({ "queued": true })).into_response())
}

pub async fn remove(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let svc = service()?;
    let user = session.user_hash.clone();
    let h = load(&pool, &user, &id).await?;
    let hid = id.clone();
    db::pool::with_user_db(&pool, &user, move |c| db::webhooks::delete(c, &hid)).await.map_err(db_error)?;
    svc.changed(&user);
    tracing::info!(hook = %id, "Webhook deleted");
    audit(&pool, &user, &id, &h.name, json!({ "action": "deleted" })).await;
    Ok(Json(json!({ "deleted": true })).into_response())
}
