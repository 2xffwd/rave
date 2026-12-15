use std::sync::Arc;

use axum::extract::Path as AxumPath;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use chrono::{DateTime, Utc};
use serde::Serialize;
use uuid::Uuid;

use crate::auth::session::SessionState;
use crate::config::AppConfig;
use crate::db;
use crate::db::outbox::{DraftResend, NewOutboxEntry};
use crate::error::AppError;
use crate::realtime::events::{EventBus, MailEvent};
use crate::realtime::outbox_worker::OutboxWorkerManager;
use crate::routes::send::{self, SendRequest};

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct EnqueueResponse {
    pub id: String,
    pub send_after: String,
    /// The draft was already queued (scheduled with "Send later"); that copy
    /// was cancelled so the message goes only once.
    pub replaced_scheduled: bool,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct ListResponse {
    pub entries: Vec<db::outbox::OutboxEntry>,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct StatusResponse {
    pub status: String,
}

/// Furthest ahead a message can be scheduled.
const MAX_SCHEDULE_DAYS: i64 = 366;

fn iso(t: DateTime<Utc>) -> String {
    t.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// When a queued message goes, and whether it was scheduled by the user:
/// the requested `send_at` if it lies beyond the undo-send window, else the
/// undo-send delay from now (a time already past sends as a normal send).
pub(crate) fn resolve_send_after(
    now: DateTime<Utc>,
    undo_delay_secs: i64,
    send_at: Option<&str>,
) -> Result<(String, bool), AppError> {
    let undo_deadline = now + chrono::Duration::seconds(undo_delay_secs.max(0));
    let Some(raw) = send_at.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok((iso(undo_deadline), false));
    };
    let at = DateTime::parse_from_rfc3339(raw)
        .map_err(|_| AppError::BadRequest("send_at must be an RFC 3339 date and time".to_string()))?
        .with_timezone(&Utc);
    if at > now + chrono::Duration::days(MAX_SCHEDULE_DAYS) {
        return Err(AppError::BadRequest("send_at is more than a year ahead".to_string()));
    }
    if at <= undo_deadline {
        return Ok((iso(undo_deadline), false));
    }
    Ok((iso(at), true))
}

/// Refusal when a draft is sent while the Outbox is sending it.
pub(crate) const DRAFT_IN_FLIGHT: &str =
    "This message is being sent from the Outbox right now, so it was not sent again";

/// Tell clients that queued sends were removed (their draft was sent again).
async fn publish_cancelled(event_bus: &EventBus, user_hash: &str, ids: &[String]) {
    for id in ids {
        event_bus
            .publish(user_hash, MailEvent::OutboxStateChanged { id: id.clone(), state: "cancelled".to_string(), fail_reason: None })
            .await;
    }
}

/// `POST /api/outbox` — Queue a message for sending after the user's
/// undo-send delay, or at `send_at` ("Send later"). Returns immediately; the actual SMTP send happens in
/// the background via `OutboxWorkerManager`. Earlier queued sends of the same
/// draft are cancelled first, so a scheduled draft sent again goes only once.
pub async fn enqueue_handler(
    Extension(session): Extension<SessionState>,
    Extension(config): Extension<Arc<AppConfig>>,
    Extension(outbox_worker_manager): Extension<Arc<OutboxWorkerManager>>,
    Extension(event_bus): Extension<Arc<EventBus>>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Json(mut req): Json<SendRequest>,
) -> Result<Response, AppError> {
    send::clean_recipients(&mut req);
    send::validate_send_request(&req)?;
    let draft_id = send::normalize_optional_draft_id(req.draft_id.as_deref())?;

    // Without SMTP_HOST (e.g. a stack where all mail leaves through connected
    // accounts), only identities with a Send through server can send.
    if config.smtp_host.is_none()
        && !crate::smtp::identity::has_own_transport(&db_pool_manager, &session.user_hash, req.from_identity_id, &session.email, &config).await?
    {
        return Err(AppError::ServiceUnavailable(
            "No server to send through: choose a connected account under Send through (Settings → Accounts)".to_string(),
        ));
    }

    let pgp_json = req
        .pgp
        .take()
        .map(send::resolve_pgp_params)
        .transpose()?
        .map(|p| serde_json::to_string(&p).map_err(|e| AppError::InternalError(e.to_string())))
        .transpose()?;

    // Checked up front so a bad time is a 400, not an internal error.
    resolve_send_after(Utc::now(), 0, req.send_at.as_deref())?;
    let follow_up_days = send::follow_up_days(req.follow_up_days)?;

    let (entry, replaced) = db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
        let replaced = match &draft_id {
            Some(d) => match db::outbox::cancel_for_draft(conn, d)? {
                DraftResend::Cancelled(ids) => ids,
                DraftResend::Sending => return Ok(Err(())),
            },
            None => Vec::new(),
        };
        let delay_secs = db::display_preferences::get_preferences(conn)?.undo_send_delay;
        let (send_after, scheduled) = resolve_send_after(Utc::now(), delay_secs, req.send_at.as_deref())
            .map_err(|e| e.to_string())?;

        let id = Uuid::new_v4().to_string();
        db::outbox::enqueue(conn, &NewOutboxEntry {
            id: &id,
            draft_id: draft_id.as_deref(),
            to_addrs: &req.to,
            cc_addrs: &req.cc,
            bcc_addrs: &req.bcc,
            subject: &req.subject,
            text_body: req.text_body.as_deref().unwrap_or(""),
            html_body: req.html_body.as_deref(),
            in_reply_to: req.in_reply_to.as_deref(),
            references_hdr: req.references.as_deref(),
            from_identity_id: req.from_identity_id,
            pgp_json: pgp_json.as_deref(),
            send_after: &send_after,
            scheduled,
        })
        .and_then(|entry| {
            // "Remind me if no reply in N days": starts when the message goes.
            if let Some(days) = follow_up_days {
                db::follow_up::add_queued(conn, &entry.id, &req.subject, days, Utc::now().timestamp())?;
            }
            Ok(Ok((entry, replaced)))
        })
    })
    .await
    .map_err(AppError::InternalError)?
    .map_err(|()| AppError::BadRequest(DRAFT_IN_FLIGHT.to_string()))?;

    publish_cancelled(&event_bus, &session.user_hash, &replaced).await;
    if follow_up_days.is_some() {
        db_pool_manager.stats().bump(&session.user_hash, crate::internal_stats::Key::FollowUps);
    }

    tracing::debug!(
        id = %entry.id, user_hash = %session.user_hash, state = %entry.state, send_after = %entry.send_after,
        "Outbox: entry enqueued",
    );

    outbox_worker_manager
        .ensure_worker(crate::routes::send::SendCredentials::for_session(&session))
        .notify_one();

    event_bus
        .publish(&session.user_hash, MailEvent::OutboxStateChanged {
            id: entry.id.clone(),
            state: "scheduled".to_string(),
            fail_reason: None,
        })
        .await;

    Ok(Json(EnqueueResponse { id: entry.id, send_after: entry.send_after, replaced_scheduled: !replaced.is_empty() }).into_response())
}

/// `GET /api/outbox` — List entries still scheduled or permanently failed.
pub async fn list_handler(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
) -> Result<Response, AppError> {
    let entries = db::pool::with_user_db(&db_pool_manager, &session.user_hash, |conn| {
        let mut entries = db::outbox::list_visible(conn)?;
        for e in &mut entries {
            if let Some(d) = &e.draft_id {
                e.draft_uid = db::drafts::get_staging(conn, d)?.and_then(|s| s.imap_uid);
            }
        }
        Ok(entries)
    })
    .await
    .map_err(AppError::InternalError)?;

    Ok(Json(ListResponse { entries }).into_response())
}

/// `DELETE /api/outbox/{id}` — Undo (while still scheduled) or discard
/// (while failed) a queued send. Rejected if the send is already in flight.
pub async fn delete_handler(
    Extension(session): Extension<SessionState>,
    Extension(event_bus): Extension<Arc<EventBus>>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    AxumPath(id): AxumPath<String>,
) -> Result<Response, AppError> {
    enum DeleteOutcome {
        Deleted,
        NotFound,
        InProgress,
    }

    let outcome = db::pool::with_user_db(&db_pool_manager, &session.user_hash, {
        let id = id.clone();
        move |conn| {
            let Some(entry) = db::outbox::get(conn, &id)? else {
                return Ok(DeleteOutcome::NotFound);
            };

            if entry.state == "sending" {
                return Ok(DeleteOutcome::InProgress);
            }

            db::outbox::delete(conn, &id)?;
            Ok(DeleteOutcome::Deleted)
        }
    })
    .await
    .map_err(AppError::InternalError)?;

    match outcome {
        DeleteOutcome::Deleted => {}
        DeleteOutcome::NotFound => return Err(AppError::NotFound("Outbox entry not found".to_string())),
        DeleteOutcome::InProgress => return Err(AppError::BadRequest("Send already in progress, cannot cancel".to_string())),
    }

    event_bus
        .publish(&session.user_hash, MailEvent::OutboxStateChanged {
            id,
            state: "cancelled".to_string(),
            fail_reason: None,
        })
        .await;

    Ok(Json(StatusResponse { status: "cancelled".to_string() }).into_response())
}

/// `POST /api/outbox/{id}/retry` — Requeue a permanently failed entry for
/// an immediate retry (no additional undo delay).
pub async fn retry_handler(
    Extension(session): Extension<SessionState>,
    Extension(outbox_worker_manager): Extension<Arc<OutboxWorkerManager>>,
    Extension(event_bus): Extension<Arc<EventBus>>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    AxumPath(id): AxumPath<String>,
) -> Result<Response, AppError> {
    let requeued = db::pool::with_user_db(&db_pool_manager, &session.user_hash, {
        let id = id.clone();
        move |conn| {
            let now = Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
            db::outbox::requeue(conn, &id, &now)
        }
    })
    .await
    .map_err(AppError::InternalError)?;
    if !requeued {
        return Err(AppError::NotFound("No failed outbox entry with that id".to_string()));
    }

    outbox_worker_manager
        .ensure_worker(crate::routes::send::SendCredentials::for_session(&session))
        .notify_one();

    event_bus
        .publish(&session.user_hash, MailEvent::OutboxStateChanged {
            id,
            state: "scheduled".to_string(),
            fail_reason: None,
        })
        .await;

    Ok(Json(StatusResponse { status: "scheduled".to_string() }).into_response())
}

/// `POST /api/outbox/{id}/send-now` — Send a scheduled message right away
/// instead of at its chosen time.
pub async fn send_now_handler(
    Extension(session): Extension<SessionState>,
    Extension(outbox_worker_manager): Extension<Arc<OutboxWorkerManager>>,
    Extension(event_bus): Extension<Arc<EventBus>>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    AxumPath(id): AxumPath<String>,
) -> Result<Response, AppError> {
    let moved = db::pool::with_user_db(&db_pool_manager, &session.user_hash, {
        let id = id.clone();
        move |conn| db::outbox::send_now(conn, &id, &iso(Utc::now()))
    })
    .await
    .map_err(AppError::InternalError)?;
    if !moved {
        return Err(AppError::NotFound("No scheduled outbox entry with that id".to_string()));
    }

    outbox_worker_manager
        .ensure_worker(crate::routes::send::SendCredentials::for_session(&session))
        .notify_one();

    event_bus
        .publish(&session.user_hash, MailEvent::OutboxStateChanged {
            id,
            state: "scheduled".to_string(),
            fail_reason: None,
        })
        .await;

    Ok(Json(StatusResponse { status: "scheduled".to_string() }).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-04T12:00:00Z").unwrap().with_timezone(&Utc)
    }

    #[test]
    fn without_send_at_the_undo_delay_applies() {
        assert_eq!(resolve_send_after(now(), 10, None).unwrap(), ("2026-12-04T12:00:10Z".to_string(), false));
        assert_eq!(resolve_send_after(now(), 0, Some("")).unwrap(), ("2026-12-04T12:00:00Z".to_string(), false));
    }

    #[test]
    fn a_future_send_at_is_scheduled_in_utc() {
        // 08:00 in Stockholm (UTC+1 in December) is 07:00 UTC.
        assert_eq!(
            resolve_send_after(now(), 5, Some("2026-12-07T08:00:00+01:00")).unwrap(),
            ("2026-12-07T07:00:00Z".to_string(), true),
        );
        assert_eq!(
            resolve_send_after(now(), 5, Some("2026-12-04T13:00:00.000Z")).unwrap(),
            ("2026-12-04T13:00:00Z".to_string(), true),
        );
    }

    #[test]
    fn a_send_at_inside_the_undo_window_or_past_is_a_normal_send() {
        assert_eq!(
            resolve_send_after(now(), 10, Some("2026-12-04T11:00:00Z")).unwrap(),
            ("2026-12-04T12:00:10Z".to_string(), false),
        );
        assert_eq!(
            resolve_send_after(now(), 10, Some("2026-12-04T12:00:05Z")).unwrap(),
            ("2026-12-04T12:00:10Z".to_string(), false),
        );
    }

    #[test]
    fn bad_or_far_send_at_is_rejected() {
        assert!(resolve_send_after(now(), 5, Some("tomorrow")).is_err());
        assert!(resolve_send_after(now(), 5, Some("2026-12-07 08:00")).is_err());
        assert!(resolve_send_after(now(), 5, Some("2028-01-01T00:00:00Z")).is_err());
    }
}
