use std::sync::Arc;

use axum::extract::{Path, Query};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};

use crate::auth::session::SessionState;
use crate::calendar::ics;
use crate::db;
use crate::db::calendar::{CreateEvent, UpdateCalendarSettings, UpdateEvent};
use crate::error::AppError;

// ---------------------------------------------------------------------------
// Query / request types
// ---------------------------------------------------------------------------

/// Query parameters for `GET /api/calendar/events`.
#[derive(Deserialize)]
pub struct ListEventsParams {
    /// Start of the time range (ISO 8601).
    pub start: String,
    /// End of the time range (ISO 8601).
    pub end: String,
}

/// JSON body for `POST /api/calendar/meeting-templates`.
#[derive(Deserialize)]
pub struct CreateMeetingTemplateRequest {
    pub name: String,
    pub url_template: String,
    #[serde(default)]
    pub icon: String,
}

/// Response for ICS import.
#[derive(Serialize)]
pub struct ImportIcsResponse {
    pub created: usize,
    pub skipped: usize,
    pub events: Vec<db::calendar::CalendarEvent>,
}

// ---------------------------------------------------------------------------
// Event handlers
// ---------------------------------------------------------------------------

/// `GET /api/calendar/events?start=...&end=...`
///
/// List events within a time range.
pub async fn list_events(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Query(params): Query<ListEventsParams>,
) -> Result<Response, AppError> {
    let events = db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
        let mut events = db::calendar::list_events(conn, &params.start, &params.end)?;
        // Other calendars' events (Google, subscriptions), minus meetings
        // already in Rave's own calendar.
        let own: std::collections::HashSet<String> =
            events.iter().filter_map(|e| e.source_uid.as_ref().map(|u| format!("{u}|{}", e.start_time))).collect();
        let remote = crate::calendar::store::events_in_range(conn, &params.start, &params.end).unwrap_or_default();
        events.extend(remote.into_iter().filter(|g| {
            g.source_uid.as_ref().is_none_or(|u| !own.contains(&format!("{u}|{}", g.start_time)))
        }));
        Ok(events)
    })
    .await
    .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;

    // Fetch changes from Google in the background (at most once a minute).
    if let Some(g) = crate::calendar::google::global() {
        g.sync_soon(Arc::clone(&db_pool_manager), &session.user_hash);
    }

    Ok(Json(serde_json::json!({ "events": events })).into_response())
}

/// `GET /api/calendar/events/{id}`
///
/// Get a single event by ID.
pub async fn get_event(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let event = db::pool::with_user_db(&db_pool_manager, &session.user_hash, {
        let id = id.clone();
        move |conn| {
            if crate::calendar::store::is_remote_id(&id) {
                crate::calendar::store::get_event(conn, &id)
            } else {
                db::calendar::get_event(conn, &id)
            }
        }
    })
    .await
    .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;

    let Some(mut event) = event else { return Err(AppError::NotFound(format!("Event '{id}' not found"))) };
    // A CalDAV meeting someone else organizes: no editing, an answer instead.
    if event.source == "caldav" {
        let me = my_addresses(&db_pool_manager, &session).await;
        let eid = id.clone();
        if let Ok(Some((guest, answer))) =
            db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |c| crate::calendar::caldav_accounts::edit::viewer_state(c, &eid, &me)).await
        {
            event.guest_copy = guest;
            event.my_response = answer;
        }
    }
    Ok(Json(event).into_response())
}

/// `POST /api/calendar/events`
///
/// Create a new calendar event.
/// Where a new event goes when it is not Rav's own calendar.
#[derive(serde::Deserialize)]
pub struct GoogleTarget {
    pub account_id: i64,
    pub calendar_id: String,
}

#[derive(serde::Deserialize)]
pub struct CreateEventBody {
    #[serde(flatten)]
    pub event: CreateEvent,
    /// Create the event in this Google calendar instead.
    #[serde(default)]
    pub google: Option<GoogleTarget>,
    /// Or in this CalDAV calendar (`cal_calendars.id`).
    #[serde(default)]
    pub caldav: Option<i64>,
    /// Or in this Outlook / Microsoft 365 calendar (`cal_calendars.id`).
    #[serde(default)]
    pub graph: Option<i64>,
    /// IANA zone of the event's local times (the browser's), for Google.
    #[serde(default)]
    pub time_zone: Option<String>,
    /// Google: the guests are not told (an agent without `mail.send`).
    /// Outlook and CalDAV servers decide themselves; agents check first.
    #[serde(default)]
    pub quiet: bool,
}

fn attendee_list(json: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(json).unwrap_or_default().into_iter().filter(|a| a.contains('@')).collect()
}

/// The Google event as stored after a change, or only "saved" when it is not
/// (yet) here: a series whose instances come with the next sync.
async fn google_event_response(db_pool_manager: &db::pool::DbPoolManager, user_hash: &str, id: Option<String>) -> Result<Response, AppError> {
    let Some(id) = id else { return Ok(Json(serde_json::json!({ "status": "saved" })).into_response()) };
    let event = db::pool::with_user_db(db_pool_manager, user_hash, move |conn| crate::calendar::store::get_event(conn, &id))
        .await
        .map_err(AppError::InternalError)?;
    Ok(match event {
        Some(e) => Json(e).into_response(),
        None => Json(serde_json::json!({ "status": "saved" })).into_response(),
    })
}

/// Which occurrences of a recurring event a change or deletion applies to
/// (`?scope=this|following|all`; this when not given).
#[derive(Deserialize, Default)]
pub struct ScopeQuery {
    #[serde(default)]
    pub scope: db::calendar_series::Scope,
    /// Google: the guests are not told (see [`CreateEventBody::quiet`]).
    #[serde(default)]
    pub quiet: bool,
}

/// A repeat rule from the form, checked (`None` and `Some("")` pass).
fn checked_rule(rule: Option<String>) -> Result<Option<String>, AppError> {
    match rule {
        Some(r) if !r.trim().is_empty() => db::calendar_series::validate_rule(&r).map(Some).map_err(|e| {
            AppError::BadRequest(format!("Invalid repeat rule: {e}"))
                .with_code(crate::error::codes::CALENDAR_RECURRENCE_INVALID)
                .with_detail(e)
        }),
        other => Ok(other.map(|_| String::new())),
    }
}

/// A Google refusal as an API error: 403 with its own code when only the
/// organizer may change the event.
fn google_refusal(e: String) -> AppError {
    if e == crate::calendar::google::NOT_ORGANIZER {
        return AppError::Status {
            status: axum::http::StatusCode::FORBIDDEN,
            code: crate::error::codes::CALENDAR_NOT_ORGANIZER,
            message: e,
        };
    }
    AppError::BadRequest(e)
}

pub async fn create_event(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    body: Json<CreateEventBody>,
) -> Result<Response, AppError> {
    let (user, pool) = (session.user_hash.clone(), db_pool_manager.clone());
    let created = create_event_in(Extension(session), Extension(db_pool_manager), body).await;
    if created.is_ok() {
        pool.stats().bump(&user, crate::internal_stats::Key::CalendarCreated);
    }
    created
}

async fn create_event_in(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Json(CreateEventBody { event: mut body, google, caldav, graph, time_zone, quiet }): Json<CreateEventBody>,
) -> Result<Response, AppError> {
    if body.title.trim().is_empty() {
        return Err(AppError::BadRequest("Title is required".to_string()));
    }
    if body.start_time.trim().is_empty() {
        return Err(AppError::BadRequest("Start time is required".to_string()));
    }
    if body.end_time.trim().is_empty() {
        return Err(AppError::BadRequest("End time is required".to_string()));
    }
    body.recurrence_rule = checked_rule(body.recurrence_rule.take())?.filter(|r| !r.is_empty());

    if let Some(target) = google {
        let g = crate::calendar::google::global()
            .ok_or_else(|| AppError::ServiceUnavailable("Google calendars are not set up".to_string()))?;
        let input = crate::calendar::google::EventInput {
            title: body.title.clone(),
            description: body.description.clone(),
            location: body.location.clone(),
            start_time: body.start_time.clone(),
            end_time: body.end_time.clone(),
            all_day: body.all_day,
            attendees: attendee_list(&body.attendees),
            time_zone,
            recurrence: body.recurrence_rule.clone(),
            quiet,
        };
        let id = g
            .create_event(&db_pool_manager, &session.user_hash, target.account_id, &target.calendar_id, &input)
            .await
            .map_err(|e| {
                tracing::warn!(error = %e, "Creating Google event failed");
                google_refusal(e)
            })?;
        let resp = google_event_response(&db_pool_manager, &session.user_hash, id).await?;
        return Ok((axum::http::StatusCode::CREATED, resp).into_response());
    }

    if let Some(calendar) = graph {
        let zone = form_zone(&db_pool_manager, &session.user_hash, time_zone.as_deref()).await;
        let input = edit_input(&body, zone);
        let id = graph_service()?.create_event(&session.user_hash, calendar, &input).await.map_err(caldav_refusal)?;
        let resp = google_event_response(&db_pool_manager, &session.user_hash, id).await?;
        return Ok((axum::http::StatusCode::CREATED, resp).into_response());
    }

    if let Some(calendar) = caldav {
        let svc = caldav_service()?;
        let me = my_addresses(&db_pool_manager, &session).await;
        let zone = form_zone(&db_pool_manager, &session.user_hash, time_zone.as_deref()).await;
        let input = crate::calendar::caldav_accounts::edit::EventInput {
            title: body.title.clone(),
            description: body.description.clone(),
            location: body.location.clone(),
            start: body.start_time.clone(),
            end: body.end_time.clone(),
            all_day: body.all_day,
            zone,
            meeting_url: body.meeting_url.clone(),
            attendees: attendee_list(&body.attendees),
            rule: body.recurrence_rule.clone(),
            reminder_minutes: body.reminder_minutes,
        };
        let id = svc.create_event(&session.user_hash, calendar, &input, &me).await.map_err(caldav_refusal)?;
        let resp = google_event_response(&db_pool_manager, &session.user_hash, id).await?;
        return Ok((axum::http::StatusCode::CREATED, resp).into_response());
    }

    // The form's times are floating, in the browser's zone: kept with the
    // event so its reminders fire at the right instant.
    body.time_zone = db::calendar::valid_time_zone(time_zone.as_deref());
    db::calendar_series::prepare_new_rule(&mut body).map_err(AppError::BadRequest)?;
    let event = db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
        db::calendar::remember_time_zone(conn, body.time_zone.as_deref())?;
        db::calendar::create_event(conn, &body)
    })
    .await
    .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;

    Ok((axum::http::StatusCode::CREATED, Json(event)).into_response())
}

/// `PUT /api/calendar/events/{id}`
///
/// Update an existing calendar event.
#[derive(serde::Deserialize)]
pub struct UpdateEventBody {
    #[serde(flatten)]
    pub event: UpdateEvent,
    #[serde(default)]
    pub time_zone: Option<String>,
}

pub async fn update_event(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Path(id): Path<String>,
    Query(ScopeQuery { scope, quiet }): Query<ScopeQuery>,
    Json(UpdateEventBody { event: mut body, time_zone }): Json<UpdateEventBody>,
) -> Result<Response, AppError> {
    body.recurrence_rule = checked_rule(body.recurrence_rule.take())?;
    if is_graph_event(&db_pool_manager, &session.user_hash, &id).await? {
        let current = db::pool::with_user_db(&db_pool_manager, &session.user_hash, {
            let id = id.clone();
            move |conn| crate::calendar::store::get_event(conn, &id)
        })
        .await
        .map_err(AppError::InternalError)?
        .ok_or_else(|| AppError::NotFound(format!("Event '{id}' not found")))?;
        let zone = form_zone(&db_pool_manager, &session.user_hash, time_zone.as_deref()).await;
        let input = crate::calendar::caldav_accounts::edit::EventInput {
            title: body.title.unwrap_or(current.title),
            description: body.description.unwrap_or(current.description),
            location: body.location.unwrap_or(current.location),
            start: body.start_time.unwrap_or(current.start_time),
            end: body.end_time.unwrap_or(current.end_time),
            all_day: body.all_day.unwrap_or(current.all_day),
            zone,
            meeting_url: None,
            attendees: attendee_list(&body.attendees.unwrap_or(current.attendees)),
            rule: body.recurrence_rule,
            reminder_minutes: body.reminder_minutes,
        };
        let new_id = graph_service()?.update_event(&session.user_hash, &id, &input, scope).await.map_err(caldav_refusal)?;
        return google_event_response(&db_pool_manager, &session.user_hash, new_id).await;
    }
    if crate::calendar::store::parse_cal_id(&id).is_some() {
        let svc = caldav_service()?;
        let current = db::pool::with_user_db(&db_pool_manager, &session.user_hash, {
            let id = id.clone();
            move |conn| crate::calendar::store::get_event(conn, &id)
        })
        .await
        .map_err(AppError::InternalError)?
        .ok_or_else(|| AppError::NotFound(format!("Event '{id}' not found")))?;
        let me = my_addresses(&db_pool_manager, &session).await;
        let zone = form_zone(&db_pool_manager, &session.user_hash, time_zone.as_deref()).await;
        let input = crate::calendar::caldav_accounts::edit::EventInput {
            title: body.title.unwrap_or(current.title),
            description: body.description.unwrap_or(current.description),
            location: body.location.unwrap_or(current.location),
            start: body.start_time.unwrap_or(current.start_time),
            end: body.end_time.unwrap_or(current.end_time),
            all_day: body.all_day.unwrap_or(current.all_day),
            zone,
            meeting_url: body.meeting_url,
            attendees: attendee_list(&body.attendees.unwrap_or(current.attendees)),
            rule: body.recurrence_rule,
            reminder_minutes: body.reminder_minutes,
        };
        let new_id = svc.update_event(&session.user_hash, &id, &input, scope, &me).await.map_err(caldav_refusal)?;
        return google_event_response(&db_pool_manager, &session.user_hash, new_id).await;
    }
    if let Some((account_id, event_id)) = crate::calendar::google::parse_id(&id) {
        let g = crate::calendar::google::global()
            .ok_or_else(|| AppError::ServiceUnavailable("Google calendars are not set up".to_string()))?;
        // Changed fields over the event as it is now.
        let current = db::pool::with_user_db(&db_pool_manager, &session.user_hash, {
            let id = id.clone();
            move |conn| crate::calendar::store::get_event(conn, &id)
        })
        .await
        .map_err(AppError::InternalError)?
        .ok_or_else(|| AppError::NotFound(format!("Event '{id}' not found")))?;
        let input = crate::calendar::google::EventInput {
            title: body.title.unwrap_or(current.title),
            description: body.description.unwrap_or(current.description),
            location: body.location.unwrap_or(current.location),
            start_time: body.start_time.unwrap_or(current.start_time),
            end_time: body.end_time.unwrap_or(current.end_time),
            all_day: body.all_day.unwrap_or(current.all_day),
            attendees: attendee_list(&body.attendees.unwrap_or(current.attendees)),
            time_zone,
            recurrence: body.recurrence_rule,
            quiet,
        };
        let new_id = g
            .update_event(&db_pool_manager, &session.user_hash, account_id, &event_id, &input, scope)
            .await
            .map_err(|e| {
                tracing::warn!(error = %e, "Updating Google event failed");
                google_refusal(e)
            })?;
        return google_event_response(&db_pool_manager, &session.user_hash, new_id).await;
    }
    body.time_zone = db::calendar::valid_time_zone(time_zone.as_deref());
    let updated = db::pool::with_user_db(&db_pool_manager, &session.user_hash, {
        let id = id.clone();
        move |conn| {
            db::calendar::remember_time_zone(conn, body.time_zone.as_deref())?;
            db::calendar_series::update_scoped(conn, &id, &body, scope)
        }
    })
    .await
    .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;

    match updated {
        Some(event) => Ok(Json(event).into_response()),
        None => Err(AppError::NotFound(format!("Event '{id}' not found"))),
    }
}

fn read_only() -> AppError {
    AppError::Status {
        status: axum::http::StatusCode::FORBIDDEN,
        code: crate::calendar::subscriptions::api_codes::READ_ONLY,
        message: "This calendar is read-only".to_string(),
    }
}

/// Microsoft calendars (not in demo mode, nor without Microsoft sign-in).
fn graph_service() -> Result<&'static Arc<crate::calendar::graph_accounts::GraphAccounts>, AppError> {
    crate::calendar::graph_accounts::global().ok_or_else(read_only)
}

/// Whether an id names an event of an Outlook / Microsoft 365 calendar.
async fn is_graph_event(pool: &db::pool::DbPoolManager, user_hash: &str, id: &str) -> Result<bool, AppError> {
    let Some((cal, _)) = crate::calendar::store::parse_cal_id(id) else { return Ok(false) };
    let kind = db::pool::with_user_db(pool, user_hash, move |c| crate::calendar::store::calendar_kind(c, cal)).await.map_err(AppError::InternalError)?;
    Ok(kind.as_deref() == Some("graph"))
}

/// A new event from the form as the calendar writers take it.
fn edit_input(body: &CreateEvent, zone: chrono_tz::Tz) -> crate::calendar::caldav_accounts::edit::EventInput {
    crate::calendar::caldav_accounts::edit::EventInput {
        title: body.title.clone(),
        description: body.description.clone(),
        location: body.location.clone(),
        start: body.start_time.clone(),
        end: body.end_time.clone(),
        all_day: body.all_day,
        zone,
        meeting_url: body.meeting_url.clone(),
        attendees: attendee_list(&body.attendees),
        rule: body.recurrence_rule.clone(),
        reminder_minutes: body.reminder_minutes,
    }
}

/// CalDAV accounts (not in demo mode, where every `cal:` event is read-only).
pub(crate) fn caldav_service() -> Result<&'static Arc<crate::calendar::caldav_accounts::CalDavAccounts>, AppError> {
    crate::calendar::caldav_accounts::global().ok_or_else(read_only)
}

/// A CalDAV write that did not happen, as an API error.
pub(crate) fn caldav_refusal(e: crate::calendar::caldav_accounts::edit::EditError) -> AppError {
    use crate::calendar::caldav_accounts::edit::EditError;
    use crate::error::codes;
    match e {
        EditError::NotFound => AppError::NotFound("Event not found".to_string()),
        EditError::ReadOnly => read_only(),
        EditError::NotOrganizer => AppError::Status {
            status: axum::http::StatusCode::FORBIDDEN,
            code: codes::CALENDAR_NOT_ORGANIZER,
            message: "Only the organizer can change this event".to_string(),
        },
        EditError::Conflict => AppError::Status {
            status: axum::http::StatusCode::CONFLICT,
            code: codes::CALENDAR_CONFLICT,
            message: "The event was changed elsewhere and has been reloaded".to_string(),
        },
        EditError::Invalid(m) => AppError::BadRequest(m),
        EditError::Server(f) => {
            tracing::warn!(error = %f, "CalDAV write failed");
            AppError::Status { status: axum::http::StatusCode::BAD_GATEWAY, code: codes::CALENDAR_SERVER_FAILED, message: format!("The calendar server refused the change ({f})") }
                .with_code(codes::CALENDAR_SERVER_FAILED)
                .with_detail(f.code)
        }
        EditError::Internal(m) => AppError::InternalError(m),
    }
}

/// The user's addresses (identities and login), to know their ATTENDEE line
/// and to organize meetings as.
pub(crate) async fn my_addresses(pool: &db::pool::DbPoolManager, session: &SessionState) -> Vec<String> {
    let mut out: Vec<String> = vec![session.email.clone()];
    let found = db::pool::with_user_db(pool, &session.user_hash, |c| {
        let mut all: Vec<String> = db::identities::list_identities(c)?.into_iter().map(|i| i.email).collect();
        // Connected accounts (mail, Microsoft) and Google accounts: their
        // addresses are the user's too.
        let mut st = c
            .prepare("SELECT username FROM fetch_accounts UNION SELECT email FROM google_accounts")
            .map_err(|e| e.to_string())?;
        let more = st.query_map([], |r| r.get::<_, String>(0)).map_err(|e| e.to_string())?;
        for a in more {
            let a = a.map_err(|e| e.to_string())?;
            if a.contains('@') {
                all.push(a);
            }
        }
        Ok(all)
    })
    .await;
    if let Ok(found) = found {
        out.extend(found);
    }
    out
}

/// The zone of the form's floating times: the browser's, else the one last
/// remembered, else UTC.
async fn form_zone(pool: &db::pool::DbPoolManager, user_hash: &str, given: Option<&str>) -> chrono_tz::Tz {
    if let Some(z) = db::calendar::valid_time_zone(given).and_then(|z| z.parse().ok()) {
        let remember = given.map(str::to_string);
        let _ = db::pool::with_user_db(pool, user_hash, move |c| db::calendar::remember_time_zone(c, remember.as_deref())).await;
        return z;
    }
    db::pool::with_user_db(pool, user_hash, |c| Ok(db::calendar::saved_time_zone(c)))
        .await
        .ok()
        .flatten()
        .and_then(|z| z.parse().ok())
        .unwrap_or(chrono_tz::UTC)
}

/// `DELETE /api/calendar/events/{id}`
///
/// Delete a calendar event.
pub async fn delete_event(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Path(id): Path<String>,
    Query(ScopeQuery { scope, quiet }): Query<ScopeQuery>,
) -> Result<Response, AppError> {
    if is_graph_event(&db_pool_manager, &session.user_hash, &id).await? {
        graph_service()?.delete_event(&session.user_hash, &id, scope).await.map_err(caldav_refusal)?;
        return Ok(Json(serde_json::json!({ "status": "deleted" })).into_response());
    }
    if crate::calendar::store::parse_cal_id(&id).is_some() {
        let me = my_addresses(&db_pool_manager, &session).await;
        caldav_service()?.delete_event(&session.user_hash, &id, scope, &me).await.map_err(caldav_refusal)?;
        return Ok(Json(serde_json::json!({ "status": "deleted" })).into_response());
    }
    if let Some((account_id, event_id)) = crate::calendar::google::parse_id(&id) {
        let g = crate::calendar::google::global()
            .ok_or_else(|| AppError::ServiceUnavailable("Google calendars are not set up".to_string()))?;
        g.delete_event(&db_pool_manager, &session.user_hash, account_id, &event_id, scope, quiet)
            .await
            .map_err(google_refusal)?;
        return Ok(Json(serde_json::json!({ "status": "deleted" })).into_response());
    }
    let deleted = db::pool::with_user_db(&db_pool_manager, &session.user_hash, {
        let id = id.clone();
        move |conn| db::calendar_series::delete_scoped(conn, &id, scope)
    })
    .await
    .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;

    if deleted {
        Ok(Json(serde_json::json!({ "status": "deleted" })).into_response())
    } else {
        Err(AppError::NotFound(format!("Event '{id}' not found")))
    }
}

/// `POST /api/calendar/events/import-ics`
///
/// Import events from ICS text. Deduplicates by source_uid.
pub async fn import_ics(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    body: String,
) -> Result<Response, AppError> {
    if body.trim().is_empty() {
        return Err(AppError::BadRequest("Empty ICS body".to_string()));
    }

    let parsed = ics::parse_ics(&body)
        .map_err(|e| AppError::BadRequest(format!("Failed to parse ICS: {e}")))?;

    let (created_events, skipped) = db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
        let mut created_events = Vec::new();
        let mut skipped = 0usize;

        for event_data in parsed {
            // Deduplicate by source_uid
            if let Some(ref uid) = event_data.source_uid
                && let Ok(Some(_)) = db::calendar::find_event_by_source_uid(conn, uid)
            {
                skipped += 1;
                continue;
            }

            match db::calendar::create_event(conn, &event_data) {
                Ok(event) => created_events.push(event),
                Err(e) => {
                    tracing::warn!("Failed to create imported event: {e}");
                    skipped += 1;
                }
            }
        }

        Ok((created_events, skipped))
    })
    .await
    .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;

    Ok(Json(ImportIcsResponse {
        created: created_events.len(),
        skipped,
        events: created_events,
    })
    .into_response())
}

// ---------------------------------------------------------------------------
// Settings handlers
// ---------------------------------------------------------------------------

/// `GET /api/calendar/settings`
///
/// Get calendar settings.
pub async fn get_calendar_settings(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
) -> Result<Response, AppError> {
    let settings = db::pool::with_user_db(&db_pool_manager, &session.user_hash, |conn| {
        db::calendar::get_calendar_settings(conn)
    })
    .await
    .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;

    Ok(Json(settings).into_response())
}

/// `PUT /api/calendar/settings`
///
/// Update calendar settings.
pub async fn update_calendar_settings(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Json(body): Json<UpdateCalendarSettings>,
) -> Result<Response, AppError> {
    let settings = db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
        db::calendar::update_calendar_settings(conn, &body)
    })
    .await
    .map_err(|e| {
        if e.starts_with("Invalid ") {
            AppError::BadRequest(e).with_code(crate::error::codes::INVALID_SETTING).with_detail("week_starts_on")
        } else {
            AppError::InternalError(format!("Database error: {e}"))
        }
    })?;

    Ok(Json(settings).into_response())
}

// ---------------------------------------------------------------------------
// Meeting template handlers
// ---------------------------------------------------------------------------

/// `GET /api/calendar/meeting-templates`
///
/// List all meeting templates.
pub async fn list_meeting_templates(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
) -> Result<Response, AppError> {
    let templates = db::pool::with_user_db(&db_pool_manager, &session.user_hash, |conn| {
        db::calendar::list_meeting_templates(conn)
    })
    .await
    .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;

    Ok(Json(serde_json::json!({ "templates": templates })).into_response())
}

/// `POST /api/calendar/meeting-templates`
///
/// Create a new meeting template.
pub async fn create_meeting_template(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Json(body): Json<CreateMeetingTemplateRequest>,
) -> Result<Response, AppError> {
    if body.name.trim().is_empty() {
        return Err(AppError::BadRequest("Name is required".to_string()));
    }
    if body.url_template.trim().is_empty() {
        return Err(AppError::BadRequest(
            "URL template is required".to_string(),
        ));
    }

    let template = db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
        db::calendar::create_meeting_template(conn, &body.name, &body.url_template, &body.icon)
    })
    .await
    .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;

    Ok((axum::http::StatusCode::CREATED, Json(template)).into_response())
}

/// `DELETE /api/calendar/meeting-templates/{id}`
///
/// Delete a meeting template.
pub async fn delete_meeting_template(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Path(id): Path<i64>,
) -> Result<Response, AppError> {
    let deleted = db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
        db::calendar::delete_meeting_template(conn, id)
    })
    .await
    .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;

    if deleted {
        Ok(Json(serde_json::json!({ "status": "deleted" })).into_response())
    } else {
        Err(AppError::NotFound(format!(
            "Meeting template '{id}' not found"
        )))
    }
}

/// `GET /api/calendar/events/{id}/details` — for a Google event: conference
/// (phone numbers, PIN), guests with their answers, attachments, the link to
/// it in Google Calendar, and the mail that carried its invitation.
pub async fn event_details(
    Extension(session): Extension<SessionState>,
    services: crate::routes::AppServices,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let pool = services.db_pool_manager.clone();
    let details = db::pool::with_user_db(&pool, &session.user_hash, {
        let id = id.clone();
        move |conn| crate::calendar::google::event_details(conn, &id)
    })
    .await
    .map_err(AppError::InternalError)?
    .ok_or_else(|| AppError::NotFound(format!("Event '{id}' not found")))?;

    let invitation = match details.ical_uid.clone() {
        Some(ical) => find_invitation(&services, &session, &ical, &details.summary).await,
        None => None,
    };
    let mut json = serde_json::to_value(&details).map_err(|e| AppError::InternalError(e.to_string()))?;
    json["invitation"] = match invitation {
        Some((folder, uid)) => serde_json::json!({ "folder": folder, "uid": uid }),
        None => serde_json::Value::Null,
    };
    Ok(Json(json).into_response())
}

/// The mail with this invitation: known from caching, or else looked for among
/// recent mail with the event's title in the subject (fetching at most a few).
async fn find_invitation(
    services: &crate::routes::AppServices,
    session: &SessionState,
    ical: &str,
    summary: &str,
) -> Option<(String, u32)> {
    let pool = services.db_pool_manager.clone();
    let known = {
        let ical = ical.to_string();
        db::pool::with_user_db(&pool, &session.user_hash, move |conn| crate::calendar::invite::find_invite_message(conn, &ical))
            .await
            .ok()
            .flatten()
    };
    if known.is_some() || summary.trim().is_empty() {
        return known;
    }
    let candidates: Vec<(String, u32)> = {
        let pattern = format!("%{}%", summary.replace(['%', '_'], ""));
        db::pool::with_user_db(&pool, &session.user_hash, move |conn| {
            conn.prepare(&format!(
                "SELECT folder, uid FROM messages
                 WHERE subject LIKE ?1 AND has_attachments = 1 AND {}
                 ORDER BY date_epoch DESC LIMIT 5",
                crate::folder_kind::sql_not_excluded(conn, "folder")
            ))
            .and_then(|mut st| st.query_map([pattern], |r| Ok((r.get(0)?, r.get(1)?)))?.collect())
            .map_err(|e| e.to_string())
        })
        .await
        .unwrap_or_default()
    };
    let creds = session.imap_creds();
    for (folder, uid) in candidates {
        let Ok(body) = services.imap_client.fetch_body(&creds, &folder, uid).await else { continue };
        let Some(found) = crate::calendar::invite::invite_uid(&body) else { continue };
        let (f, u, fu) = (folder.clone(), uid, found.clone());
        let _ = db::pool::with_user_db(&pool, &session.user_hash, move |conn| {
            crate::calendar::invite::record_invite_message(conn, &f, u, &fu)
        })
        .await;
        if found == ical {
            return Some((folder, uid));
        }
    }
    None
}

#[derive(serde::Deserialize)]
pub struct RespondBody {
    /// accepted, tentative or declined
    pub response: String,
}

/// `POST /api/calendar/events/{id}/respond` — answer an invitation: a Google
/// event's, or one in a CalDAV calendar (the user's PARTSTAT in their copy;
/// a server that does not schedule gets the REPLY to the organizer by mail).
pub async fn respond(
    Extension(session): Extension<SessionState>,
    services: crate::routes::AppServices,
    gate: Option<Extension<crate::routes::messages::invite::MailGate>>,
    Path(id): Path<String>,
    Json(body): Json<RespondBody>,
) -> Result<Response, AppError> {
    if is_graph_event(&services.db_pool_manager, &session.user_hash, &id).await? {
        graph_service()?.respond(&session.user_hash, &id, &body.response).await.map_err(caldav_refusal)?;
        return Ok(Json(serde_json::json!({ "status": "ok", "response": body.response, "via": "microsoft" })).into_response());
    }
    if crate::calendar::store::parse_cal_id(&id).is_some() {
        let answer = match body.response.as_str() {
            "accepted" => crate::calendar::invite::PartStat::Accepted,
            "tentative" => crate::calendar::invite::PartStat::Tentative,
            "declined" => crate::calendar::invite::PartStat::Declined,
            _ => return Err(AppError::BadRequest("Unknown response".to_string())),
        };
        let me = my_addresses(&services.db_pool_manager, &session).await;
        let done = caldav_service()?.respond(&session.user_hash, &id, answer.as_str(), &me).await.map_err(caldav_refusal)?;
        let (via, organizer) = if done.scheduled {
            ("caldav", None)
        } else {
            let gate = gate.as_ref().map(|Extension(g)| g);
            let organizer = crate::routes::messages::invite::mail_reply(&services, &session, &done.ics, &done.attendee, answer, gate).await?;
            ("mail", Some(organizer))
        };
        return Ok(Json(serde_json::json!({ "status": "ok", "response": body.response, "via": via, "organizer": organizer })).into_response());
    }
    let (account_id, event_id) =
        crate::calendar::google::parse_id(&id).ok_or_else(|| AppError::BadRequest("Only Google and CalDAV events can be answered here".to_string()))?;
    let g = crate::calendar::google::global()
        .ok_or_else(|| AppError::ServiceUnavailable("Google calendars are not set up".to_string()))?;
    g.respond(&services.db_pool_manager, &session.user_hash, account_id, &event_id, &body.response)
        .await
        .map_err(AppError::BadRequest)?;
    Ok(Json(serde_json::json!({ "status": "ok", "response": body.response, "via": "google" })).into_response())
}
