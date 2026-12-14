//! Filter suggestions (#89, `crate::filter_suggest`): counting the user's own
//! moves and tags as they happen, the suggestion that goes back with the
//! answer, and Settings → Filters' "Suggest filters" and dismissed senders.

use std::sync::Arc;

use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};

use crate::auth::session::SessionState;
use crate::config::AppConfig;
use crate::db;
use crate::error::AppError;
use crate::filter_suggest::{self as fs, DismissedSender, FilterSuggestion, Kind};

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// The senders of the cached messages `(uid, folder)`, before they are moved
/// (the move drops their rows). With `without_tag`, only those that do not
/// have that tag yet: tagging a tagged message again is no habit. The user's
/// own mail is no sender's habit: messages from the user's own addresses and
/// those in Sent or Drafts are left out (a filter never sees them).
pub(crate) async fn senders_of(
    session: &SessionState,
    db_pool_manager: &db::pool::DbPoolManager,
    messages: Vec<(u32, String)>,
    without_tag: Option<String>,
) -> Vec<String> {
    if session.is_agent() || messages.is_empty() {
        return Vec::new();
    }
    let login = session.email.clone();
    db::pool::with_user_db(db_pool_manager, &session.user_hash, move |conn| {
        if !fs::enabled(conn)? {
            return Ok(Vec::new());
        }
        let own = db::follow_up::own_addresses(conn, &login);
        let folders = db::folders::get_all_folders(conn)?;
        let mut out = Vec::new();
        for (uid, folder) in &messages {
            let flags = folders.iter().find(|f| &f.name == folder).map_or("", |f| f.flags.as_str());
            if fs::is_own_folder(folder, flags) {
                continue;
            }
            let Some(m) = db::messages::get_single_message(conn, folder, *uid)? else { continue };
            if own.contains(&m.from_address.trim().to_lowercase()) {
                continue;
            }
            if let Some(tag) = &without_tag
                && db::tags::get_message_tags(conn, *uid, folder)?.iter().any(|t| &t.id == tag)
            {
                continue;
            }
            out.push(m.from_address);
        }
        Ok(out)
    })
    .await
    .unwrap_or_else(|e| {
        tracing::warn!("filter suggestions: could not read the senders: {e}");
        Vec::new()
    })
}

/// The user put mail from `senders` into `target` (a folder's name, or a
/// tag's id): counts it, and returns the filter to suggest now, if any.
/// Never for an AI agent's session; never fails the action it follows.
pub(crate) async fn after_user_action(
    session: &SessionState,
    config: &AppConfig,
    db_pool_manager: &db::pool::DbPoolManager,
    senders: Vec<String>,
    kind: Kind,
    target: String,
) -> Option<FilterSuggestion> {
    if session.is_agent() || senders.is_empty() {
        return None;
    }
    let server = crate::sieve::server_mode(config);
    let at = now();
    let login = session.email.clone();
    let candidates = db::pool::with_user_db(db_pool_manager, &session.user_hash, move |conn| {
        if !fs::enabled(conn)? || (kind == Kind::Folder && !fs::is_filing_folder(conn, &target)?) {
            return Ok(Vec::new());
        }
        fs::record(conn, &senders, kind, &target, at)?;
        // Not anyone at the user's own domain: that takes their own mail too.
        let own_domains: Vec<String> = db::follow_up::own_addresses(conn, &login)
            .iter()
            .filter_map(|a| a.rsplit_once('@').map(|(_, d)| d.to_string()))
            .collect();
        let mut found = fs::candidates(conn, &senders, kind, &target, at)?;
        found.retain(|c| !(c.suggestion.by_domain && own_domains.contains(&c.suggestion.key)));
        Ok(found)
    })
    .await
    .map_err(|e| tracing::warn!("filter suggestions: could not count the filing: {e}"))
    .ok()?;
    if candidates.is_empty() {
        return None;
    }
    // Rarely gets here (a clear pattern, not shown lately): the rules then
    // say whether a filter does it already. Without them, no suggestion.
    let rules = match crate::routes::filters::current_rules(config, session, db_pool_manager).await {
        Ok(rules) => rules,
        Err(e) => {
            tracing::warn!(server, "filter suggestions: could not read the filters: {e:?}");
            return None;
        }
    };
    let suggestion = fs::pick(candidates, &rules)?;
    let key = suggestion.key.clone();
    db::pool::with_user_db(db_pool_manager, &session.user_hash, move |conn| fs::mark_shown(conn, &key, at))
        .await
        .map_err(|e| tracing::warn!("filter suggestions: could not note the suggestion: {e}"))
        .ok()?;
    Some(suggestion)
}

/// Settings → Filters: whether filters are suggested, and the senders and
/// domains turned down.
#[derive(Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct FilterSuggestionSettings {
    pub enabled: bool,
    pub dismissed: Vec<DismissedSender>,
}

fn settings(conn: &rusqlite::Connection) -> Result<FilterSuggestionSettings, String> {
    Ok(FilterSuggestionSettings { enabled: fs::enabled(conn)?, dismissed: fs::dismissed(conn)? })
}

/// `GET /api/filters/suggestions`
pub async fn get_settings(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
) -> Result<Response, AppError> {
    let v = db::pool::with_user_db(&pool, &session.user_hash, settings).await.map_err(AppError::InternalError)?;
    Ok(Json(v).into_response())
}

#[derive(Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct SetSuggestionsBody {
    pub enabled: bool,
}

/// `PUT /api/filters/suggestions {enabled}`: on or off ("Never ask"); off
/// forgets what was counted.
pub async fn set_settings(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Json(body): Json<SetSuggestionsBody>,
) -> Result<Response, AppError> {
    let v = db::pool::with_user_db(&pool, &session.user_hash, move |conn| {
        fs::set_enabled(conn, body.enabled)?;
        settings(conn)
    })
    .await
    .map_err(AppError::InternalError)?;
    Ok(Json(v).into_response())
}

#[derive(Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct DismissBody {
    /// A sender's address, or a domain.
    pub key: String,
}

/// Longest key taken (an address is at most 254 characters).
const MAX_KEY: usize = 320;

fn check_key(key: &str) -> Result<(), AppError> {
    let key = key.trim();
    if key.is_empty() || key.len() > MAX_KEY || key.chars().any(char::is_whitespace) {
        return Err(AppError::BadRequest("Give a sender's address or a domain".to_string()));
    }
    Ok(())
}

/// `POST /api/filters/suggestions/dismissed {key}`: "Not for this sender".
pub async fn dismiss(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Json(body): Json<DismissBody>,
) -> Result<Response, AppError> {
    check_key(&body.key)?;
    let v = db::pool::with_user_db(&pool, &session.user_hash, move |conn| {
        fs::dismiss(conn, &body.key, now())?;
        settings(conn)
    })
    .await
    .map_err(AppError::InternalError)?;
    Ok(Json(v).into_response())
}

/// `POST /api/filters/suggestions/dismissed/remove {key}`: undo a dismissal.
pub async fn undismiss(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Json(body): Json<DismissBody>,
) -> Result<Response, AppError> {
    check_key(&body.key)?;
    let v = db::pool::with_user_db(&pool, &session.user_hash, move |conn| {
        fs::undismiss(conn, &body.key)?;
        settings(conn)
    })
    .await
    .map_err(AppError::InternalError)?;
    Ok(Json(v).into_response())
}
