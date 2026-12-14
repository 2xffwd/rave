//! A chat's notifications (feature `matrix`; [`crate::matrix::mute`]):
//!
//! - `PUT /api/chat/rooms/{id}/notify` with one of
//!   - `{level: "all"|"mentions"|"off"}`: the room's Matrix notification mode
//!     (push rules, so other clients see it); ends a snooze;
//!   - `{snooze_until: <ms>}`: muted until then (in the future, at most 8
//!     days ahead), then back to the level it had; snoozing again only moves
//!     the end;
//!   - `{unsnooze: true}`: end the snooze now, back to that level;
//!
//!   → `{room: Room}` (as in `GET /chat/rooms`: `notify`, `notify_custom`,
//!   `snoozed_until`). 400 for anything else; 404 for a chat not joined.

use std::sync::Arc;

use axum::extract::Path;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::Deserialize;
use serde_json::json;

use super::chat::joined;
use crate::auth::session::SessionState;
use crate::db;
use crate::error::AppError;
use crate::matrix::mute::{self, Level};

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct NotifyBody {
    #[serde(default)]
    pub level: Option<String>,
    #[serde(default)]
    pub snooze_until: Option<i64>,
    #[serde(default)]
    pub unsnooze: bool,
}

/// What a request asks for.
#[derive(Debug, PartialEq)]
pub enum Change {
    Level(Level),
    Snooze(i64),
    Unsnooze,
}

/// One change, checked: exactly one of the three, a known level, a snooze
/// end in the allowed window.
pub fn change(b: &NotifyBody, now_ms: i64) -> Result<Change, String> {
    match (&b.level, b.snooze_until, b.unsnooze) {
        (Some(l), None, false) => Level::parse(l).map(Change::Level).ok_or_else(|| format!("unknown level: {l}")),
        (None, Some(until), false) => mute::check_until(until, now_ms).map(|_| Change::Snooze(until)).map_err(str::to_string),
        (None, None, true) => Ok(Change::Unsnooze),
        _ => Err("give one of level, snooze_until, unsnooze".to_string()),
    }
}

/// `PUT /api/chat/rooms/{id}/notify`.
pub async fn set(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Path(id): Path<String>,
    Json(b): Json<NotifyBody>,
) -> Result<Response, AppError> {
    let what = change(&b, crate::matrix::now_ms() as i64).map_err(AppError::BadRequest)?;
    let (c, room) = joined(&session.user_hash, &id).await?;
    let user = session.user_hash.as_str();
    let done = match what {
        Change::Level(level) => mute::set_level(&c.meta, &pool, user, c.account, &room, level).await,
        Change::Snooze(until) => mute::snooze(&c.meta, &pool, user, c.account, &room, until).await,
        Change::Unsnooze => mute::unsnooze(&c.meta, &pool, user, c.account, &room).await,
    };
    done.map_err(|e| AppError::InternalError(format!("chat notifications: {e}")))?;
    let summary = c.meta.visible_summary(user, &room).await.ok_or_else(|| AppError::NotFound("No such chat".into()))?;
    Ok(Json(json!({ "room": summary })).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(v: serde_json::Value) -> NotifyBody {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn one_change_at_a_time() {
        let now = 1_000_000;
        assert_eq!(change(&body(json!({"level": "mentions"})), now), Ok(Change::Level(Level::Mentions)));
        assert_eq!(change(&body(json!({"level": "off"})), now), Ok(Change::Level(Level::Off)));
        assert_eq!(change(&body(json!({"snooze_until": now + 3_600_000})), now), Ok(Change::Snooze(now + 3_600_000)));
        assert_eq!(change(&body(json!({"unsnooze": true})), now), Ok(Change::Unsnooze));
        assert!(change(&body(json!({"level": "loud"})), now).is_err());
        assert!(change(&body(json!({"snooze_until": now - 1})), now).is_err());
        assert!(change(&body(json!({"snooze_until": now + 30 * 86_400_000i64})), now).is_err());
        assert!(change(&body(json!({"level": "all", "unsnooze": true})), now).is_err());
        assert!(change(&body(json!({})), now).is_err());
        assert!(serde_json::from_value::<NotifyBody>(json!({"mode": "all"})).is_err(), "unknown fields are refused");
    }
}
