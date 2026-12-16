//! Settings → Security → App tokens (session auth + CSRF):
//!
//! - `GET /api/tokens`: the signed-in user's tokens (never a secret), each
//!   with `expired` (an agent token unused for 90 days no longer works).
//! - `POST /api/tokens` `{name, scope?}`: make a badge token (`scope`
//!   absent or `unread:read`), a WebDAV app password (`files:webdav`, with
//!   `FILES_ENABLED`, never in the demo; see `crate::webdav`), or
//!   `{name, scopes: [...]}` an MCP token for AI agents (`crate::mcp`; scopes
//!   from `app_tokens::MCP_SCOPES`, refused when `MCP_ENABLED` is off). The
//!   token is in this response only (`Cache-Control: no-store`). A WebDAV
//!   app password, or an MCP token with `files.write`, needs a recent
//!   re-authentication (`POST /api/mfa/reauth`): both can change or delete
//!   the user's files.
//! - `PATCH /api/tokens/{id}` `{scopes: [...]}`: change an MCP token's
//!   scopes (never a badge token's). Adding a scope needs a recent
//!   re-authentication (`POST /api/mfa/reauth`, as for sign-in changes);
//!   removing one does not. The change goes into the agents' audit log.
//! - `DELETE /api/tokens/{id}`: revoke one; an open badge stream with it ends.
//!
//! Tokens are also revoked when an administrator disables the user, resets
//! their password or deletes their data (`users::shutdown`). A badge token
//! survives the user's own password change: it reads only the unread count,
//! is listed and revoked on the same page, and a password change would
//! otherwise silently break the badge script on every desktop. MCP tokens
//! read mail and WebDAV app passwords read and change files, so a password
//! change revokes those (`routes::auth`).

use std::sync::Arc;

use axum::extract::Path;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::Deserialize;

use crate::auth::app_tokens::{self, AppTokenState};
use crate::auth::session::SessionState;
use crate::db::app_tokens as store;
use crate::db::server::{ServerDb, with_server_db};
use crate::error::{AppError, codes};
use crate::routes::admin::AdminState;
use crate::routes::auth::json_error;

const MAX_NAME_CHARS: usize = 64;

fn db_error(e: String) -> AppError {
    AppError::InternalError(format!("Database error: {e}"))
}

pub async fn list_tokens(
    Extension(session): Extension<SessionState>,
    Extension(server_db): Extension<Arc<ServerDb>>,
) -> Result<Response, AppError> {
    let user_hash = session.user_hash.clone();
    let tokens = with_server_db(&server_db, move |c| store::list(c, &user_hash)).await.map_err(db_error)?;
    Ok(Json(serde_json::json!({ "tokens": tokens })).into_response())
}

/// The refusal of a Files scope on a server without Files.
const FILES_OFF: &str = "Files are not enabled on this server";
const NOTES_OFF: &str = "Notes are not enabled on this server";

#[derive(Deserialize)]
pub struct CreateTokenRequest {
    pub name: String,
    #[serde(default)]
    pub scope: Option<String>,
    /// MCP scopes: makes an MCP token instead of a badge token.
    #[serde(default)]
    pub scopes: Option<Vec<String>>,
}

/// Whether a new token with `scope` needs the user to have signed in again
/// lately: it can change or delete their files (a WebDAV app password, an
/// agent with `files.write`).
fn create_needs_reauth(scope: &str) -> bool {
    scope == app_tokens::SCOPE_FILES_WEBDAV || app_tokens::has_scope(scope, app_tokens::SCOPE_FILES_WRITE)
}

pub async fn create_token(
    Extension(session): Extension<SessionState>,
    Extension(server_db): Extension<Arc<ServerDb>>,
    Extension(config): Extension<Arc<crate::config::AppConfig>>,
    Extension(admin): Extension<Arc<AdminState>>,
    Json(req): Json<CreateTokenRequest>,
) -> Result<Response, AppError> {
    let name = req.name.trim().to_string();
    if name.is_empty() {
        return Err(AppError::BadRequest("Enter a name".into()).with_code(codes::NAME_REQUIRED));
    }
    if name.chars().count() > MAX_NAME_CHARS || name.chars().any(char::is_control) {
        return Err(AppError::BadRequest("The name is too long".into()).with_code(codes::NAME_TOO_LONG));
    }
    let scope = match req.scopes {
        Some(scopes) => {
            if !config.mcp_enabled {
                return Err(AppError::NotFound("AI agents (MCP) are turned off on this server".into()).with_code(codes::MCP_DISABLED));
            }
            if req.scope.is_some() {
                return Err(AppError::BadRequest("Give either scope or scopes".into()));
            }
            let list = app_tokens::mcp_scope_list(&scopes).map_err(AppError::BadRequest)?;
            if !config.files_enabled && list.split(' ').any(|s| s.starts_with("files.")) {
                return Err(AppError::BadRequest(FILES_OFF.into()));
            }
            if !config.notebook_on() && list.split(' ').any(|s| s.starts_with("notes.")) {
                return Err(AppError::BadRequest(NOTES_OFF.into()));
            }
            // Chat scopes only where the user is offered chat.
            #[cfg(feature = "matrix")]
            if list.split(' ').any(|s| s.starts_with("chat."))
                && !crate::routes::chat::chat_available(&session.user_hash).await
            {
                return Err(AppError::BadRequest("Chat is not set up on this server".into()));
            }
            list
        }
        None => {
            let scope = req.scope.unwrap_or_else(|| app_tokens::SCOPE_UNREAD.to_string());
            if scope == app_tokens::SCOPE_FILES_WEBDAV {
                // WebDAV app passwords: only where /dav/files/ answers.
                if !config.files_enabled || config.demo.mode {
                    return Err(AppError::BadRequest(FILES_OFF.into()));
                }
            } else if scope != app_tokens::SCOPE_UNREAD {
                return Err(AppError::BadRequest(format!(
                    "Unknown scope; {} or {} is offered",
                    app_tokens::SCOPE_UNREAD,
                    app_tokens::SCOPE_FILES_WEBDAV
                )));
            }
            scope
        }
    };
    if create_needs_reauth(&scope) && !admin.recently_authenticated(&session.account_id) {
        return Ok(json_error(StatusCode::UNAUTHORIZED, codes::REAUTH_REQUIRED, "Enter your password again to continue"));
    }

    let minted = app_tokens::mint();
    let now = chrono::Utc::now().timestamp();
    let (id, user_hash, login, hash) =
        (minted.id.clone(), session.user_hash.clone(), session.email.clone(), minted.secret_sha256.clone());
    let (n, s) = (name.clone(), scope.clone());
    let created = with_server_db(&server_db, move |c| {
        let row = store::NewToken {
            id: &id,
            user_hash: &user_hash,
            login: &login,
            name: &n,
            scope: &s,
            secret_sha256: &hash,
            created_at: now,
        };
        store::create(c, &row, app_tokens::MAX_PER_USER)
    })
    .await
    .map_err(db_error)?;
    if !created {
        return Err(AppError::BadRequest(format!(
            "At most {} app tokens; revoke one first",
            app_tokens::MAX_PER_USER
        ))
        .with_code(codes::TOKEN_LIMIT));
    }
    // The id is public; the token itself is never logged.
    tracing::info!(token = %minted.id, "App token created");
    let body = serde_json::json!({
        "id": minted.id,
        "name": name,
        "scope": scope,
        "created_at": now,
        "last_used_at": null,
        "token": minted.token,
        // The user name a WebDAV client signs in with (with the token as its password).
        "login": session.email,
    });
    let mut resp = (StatusCode::CREATED, Json(body)).into_response();
    resp.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(resp)
}

pub async fn revoke_token(
    Extension(session): Extension<SessionState>,
    Extension(server_db): Extension<Arc<ServerDb>>,
    Extension(state): Extension<Arc<AppTokenState>>,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let (user_hash, token_id) = (session.user_hash.clone(), id.clone());
    let revoked = with_server_db(&server_db, move |c| store::revoke(c, &user_hash, &token_id)).await.map_err(db_error)?;
    if !revoked {
        return Err(AppError::NotFound("No such token".into()));
    }
    state.announce_revoked(&id);
    tracing::info!(token = %id, "App token revoked");
    Ok(Json(serde_json::json!({ "revoked": true })).into_response())
}

#[derive(Deserialize)]
pub struct UpdateTokenRequest {
    pub scopes: Vec<String>,
}

pub async fn update_token(
    Extension(session): Extension<SessionState>,
    Extension(server_db): Extension<Arc<ServerDb>>,
    Extension(config): Extension<Arc<crate::config::AppConfig>>,
    Extension(admin): Extension<Arc<AdminState>>,
    Extension(pool): Extension<Arc<crate::db::pool::DbPoolManager>>,
    Path(id): Path<String>,
    Json(req): Json<UpdateTokenRequest>,
) -> Result<Response, AppError> {
    if !config.mcp_enabled {
        return Err(AppError::NotFound("AI agents (MCP) are turned off on this server".into()).with_code(codes::MCP_DISABLED));
    }
    let scope = app_tokens::mcp_scope_list(&req.scopes).map_err(AppError::BadRequest)?;
    let token_id = id.clone();
    let stored = with_server_db(&server_db, move |c| store::find(c, &token_id)).await.map_err(db_error)?;
    let Some(stored) = stored.filter(|t| t.user_hash == session.user_hash) else {
        return Err(AppError::NotFound("No such token".into()));
    };
    // A badge token never becomes an agent token.
    if !app_tokens::is_mcp(&stored.scope) {
        return Err(AppError::BadRequest("Only an agent token's permissions can be changed".into()));
    }
    // New Files scopes only with Files on (as when creating).
    if !config.files_enabled && scope.split(' ').any(|s| s.starts_with("files.") && !stored.scope.split(' ').any(|o| o == s)) {
        return Err(AppError::BadRequest(FILES_OFF.into()));
    }
    // New notes scopes only with Notes on.
    if !config.notebook_on() && scope.split(' ').any(|s| s.starts_with("notes.") && !stored.scope.split(' ').any(|o| o == s)) {
        return Err(AppError::BadRequest(NOTES_OFF.into()));
    }
    // New chat scopes only where the user is offered chat (as when creating).
    #[cfg(feature = "matrix")]
    if scope.split(' ').any(|s| s.starts_with("chat.") && !stored.scope.split(' ').any(|o| o == s))
        && !crate::routes::chat::chat_available(&session.user_hash).await
    {
        return Err(AppError::BadRequest("Chat is not set up on this server".into()));
    }
    let unchanged = serde_json::json!({ "id": stored.id, "scope": stored.scope });
    if stored.scope == scope {
        return Ok(Json(unchanged).into_response());
    }
    if app_tokens::widens(&stored.scope, &scope) && !admin.recently_authenticated(&session.account_id) {
        return Ok(json_error(StatusCode::UNAUTHORIZED, codes::REAUTH_REQUIRED, "Enter your password again to continue"));
    }
    let (user_hash, token_id, old, new) = (session.user_hash.clone(), id.clone(), stored.scope.clone(), scope.clone());
    let changed = with_server_db(&server_db, move |c| store::set_scope(c, &user_hash, &token_id, &old, &new)).await.map_err(db_error)?;
    if !changed {
        return Err(AppError::BadRequest("The token changed meanwhile; reload and try again".into()));
    }
    tracing::info!(token = %id, "App token scopes changed");
    audit_scope_change(&pool, &session.user_hash, &stored, &scope).await;
    Ok(Json(serde_json::json!({ "id": id, "scope": scope })).into_response())
}

/// One row in the agents' activity log: which token, its old and new scopes.
async fn audit_scope_change(pool: &crate::db::pool::DbPoolManager, user_hash: &str, token: &store::StoredToken, scope: &str) {
    let summary = serde_json::json!({ "from": token.scope, "to": scope }).to_string();
    let (token_id, token_name) = (token.id.clone(), token.name.clone());
    let result = crate::db::pool::with_user_db(pool, user_hash, move |conn| {
        crate::db::mcp_audit::record(
            conn,
            &crate::db::mcp_audit::NewEntry {
                at: chrono::Utc::now().timestamp(),
                token_id: &token_id,
                token_name: &token_name,
                tool: SCOPES_CHANGED,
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
    if let Err(e) = result {
        tracing::warn!(error = %e, "Could not log the token's scope change");
    }
}

/// The activity log's name for a change of a token's scopes (not a tool).
pub const SCOPES_CHANGED: &str = "scopes_changed";
