use std::collections::HashSet;
use std::sync::Arc;

use axum::extract::{Path, Query};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::Deserialize;

use crate::auth::session::SessionState;
use crate::config::AppConfig;
use crate::db;
use crate::db::filters::{CreateFilterRule, FilterAction, FilterRule, MessageContext, UpdateFilterRule};
use crate::error::AppError;
use crate::sieve::script::{RuleData, RuleEdit};
use crate::sieve::{ServerScript, server_mode};
use crate::imap::client::{ImapClient, ImapCredentials};
use crate::mail_transport::MailTransport;
use crate::smtp::client::{SendableMessage, SmtpClient, SmtpCredentials};
use crate::smtp::types::FILTER_FORWARD_HEADER;

/// Owned copy of `MessageContext`'s fields, used to carry a message's
/// filter-matching context into a `with_user_db` closure (which must be
/// `'static`, so it can't hold borrows into the message list).
struct OwnedMessageContext {
    from_address: String,
    from_name: String,
    to_addresses: String,
    cc_addresses: String,
    subject: String,
    body_snippet: String,
    size: u32,
    has_attachments: bool,
    is_reply: bool,
}

/// Whether a filter's "forward" action may forward a message (mail loops):
/// never in DEMO_MODE (its sink delivers to the demo's own inbox), never a
/// message from the account's own address or one of its identities (a
/// forward to oneself would come back and match again), and never one that
/// carries [`FILTER_FORWARD_HEADER`] (a filter forwarded it already, here or
/// on another Rave). Loads what it needs on first use.
pub(crate) struct ForwardGuard<'a> {
    demo: bool,
    login: &'a str,
    user_hash: &'a str,
    own: Option<Vec<String>>,
    forwarded: Option<HashSet<u32>>,
}

impl<'a> ForwardGuard<'a> {
    pub(crate) fn new(config: &AppConfig, login: &'a str, user_hash: &'a str) -> Self {
        Self { demo: config.demo.mode, login, user_hash, own: None, forwarded: None }
    }

    /// Whether the INBOX message `uid` from `from` may be forwarded.
    pub(crate) async fn allows(
        &mut self,
        db_pool_manager: &db::pool::DbPoolManager,
        imap_client: &dyn ImapClient,
        creds: &ImapCredentials,
        uid: u32,
        from: &str,
    ) -> bool {
        if self.demo {
            return false;
        }
        if self.own.is_none() {
            let identities = db::pool::with_user_db(db_pool_manager, self.user_hash, db::identities::list_identities).await;
            let mut own: Vec<String> = identities.unwrap_or_default().into_iter().map(|i| i.email.to_ascii_lowercase()).collect();
            own.push(self.login.to_ascii_lowercase());
            self.own = Some(own);
        }
        if own_address(from, self.own.as_deref().unwrap_or_default()) {
            return false;
        }
        if self.forwarded.is_none() {
            // An IMAP error counts as "forwarded": better a missed forward than a loop.
            match imap_client.find_uids_by_header(creds, "INBOX", FILTER_FORWARD_HEADER, "yes").await {
                Ok(uids) => self.forwarded = Some(uids.into_iter().collect()),
                Err(e) => {
                    tracing::warn!(error = %e, "filter forward: could not check for earlier forwards");
                    return false;
                }
            }
        }
        !self.forwarded.as_ref().is_some_and(|f| f.contains(&uid))
    }
}

/// Whether `from` (an address, perhaps with a display name) is one of `own`
/// (lower case), or empty.
fn own_address(from: &str, own: &[String]) -> bool {
    let addr = from.rsplit_once('<').map(|(_, a)| a.trim_end_matches('>')).unwrap_or(from).trim().to_ascii_lowercase();
    addr.is_empty() || own.contains(&addr)
}

/// The message a filter's "forward" action sends: the original's sender,
/// subject and snippet, marked with [`FILTER_FORWARD_HEADER`].
pub(crate) fn forward_message(login: &str, to: &str, msg: &db::messages::CachedMessage) -> SendableMessage {
    SendableMessage {
        from: login.to_string(),
        to: vec![to.to_string()],
        cc: vec![],
        bcc: vec![],
        subject: format!("Fwd: {}", msg.subject),
        text_body: format!(
            "---------- Forwarded message ----------\nFrom: {}\nSubject: {}\n\n{}",
            msg.from_address, msg.subject, msg.snippet
        ),
        html_body: None,
        in_reply_to: None,
        reply_to: None,
        references: None,
        attachments: vec![],
        auto_submitted: false,
        filter_forward: true,
        pgp: None,
        calendar: None,
    }
}

fn demo_refused(message: &str) -> AppError {
    AppError::Status { status: axum::http::StatusCode::FORBIDDEN, code: crate::demo::DEMO_MODE, message: message.into() }
}

/// DEMO_MODE: rules that forward are refused (see [`ForwardGuard`]).
fn refuse_forward_in_demo(config: &AppConfig, actions: Option<&[FilterAction]>) -> Result<(), AppError> {
    if config.demo.mode && actions.is_some_and(|a| a.iter().any(|a| a.action_type == "forward")) {
        return Err(demo_refused("Forwarding is not available in the demo"));
    }
    Ok(())
}

/// The account's trash folder (its IMAP name): where Delete files mail.
pub(crate) fn trash_folder(conn: &rusqlite::Connection) -> String {
    db::folders::find_folder_by_attribute(conn, "\\Trash").ok().flatten().unwrap_or_else(|| "Trash".to_string())
}

/// Spawn a background task to push the given filter set to ManageSieve.
/// No-op if sieve_host is not configured. A failure is logged; until a push
/// succeeds, Rave runs every rule on new mail itself (`crate::sieve::pushed`),
/// and pushes again when new mail comes. Pushes run in the order they were
/// asked for: an older rule set never overwrites a newer one.
pub(crate) async fn push_sieve_async(
    config: &Arc<AppConfig>,
    session: &SessionState,
    db_pool_manager: &db::pool::DbPoolManager,
    rules: Vec<db::filters::FilterRule>,
) {
    if config.sieve_host.is_none() {
        return;
    }
    let ticket = crate::sieve::push_ticket(&session.email);
    let trash = db::pool::with_user_db(db_pool_manager, &session.user_hash, |conn| Ok(trash_folder(conn)))
        .await
        .unwrap_or_else(|_| "Trash".to_string());
    let config = Arc::clone(config);
    let email = session.email.clone();
    let password = session.password.clone();
    let imap = session.imap_endpoint();
    tokio::spawn(async move {
        let _ = crate::sieve::push_filters(&config, &imap, &email, &password, &rules, &trash, Some(ticket)).await;
    });
}

/// Create body: the rule fields, or (server-side Sieve mode) raw Sieve text.
#[derive(Deserialize)]
pub struct CreateBody {
    #[serde(flatten)]
    pub(crate) rule: CreateFilterRule,
    #[serde(default)]
    pub(crate) raw: Option<String>,
    /// Run the rule before every other one (a rule made from a search or a
    /// message, #88): first in the list, or at the top of the Sieve script
    /// (after the junk senders' rule). Otherwise it goes last. Not for agents.
    #[serde(default)]
    pub(crate) first: bool,
}

/// Update body: changed rule fields, or (server-side Sieve mode) raw Sieve text.
#[derive(Deserialize)]
pub struct UpdateBody {
    #[serde(flatten)]
    pub(crate) rule: UpdateFilterRule,
    #[serde(default)]
    pub(crate) raw: Option<String>,
    /// Server-side Sieve mode: the rule's `version` as listed; refused
    /// (`FILTER_CHANGED`) when the rule at that place is another one now.
    #[serde(default)]
    pub(crate) version: Option<String>,
}

/// `DELETE /api/filters/{id}?version=`: see [`UpdateBody::version`].
#[derive(Deserialize, Default)]
pub struct DeleteQuery {
    #[serde(default)]
    pub version: Option<String>,
}

/// Refuse a change to a server script's rule the client listed as another
/// version: its id (a place in the script) now names another rule.
fn check_version(current: &FilterRule, expected: Option<&str>) -> Result<(), AppError> {
    match (expected, current.version.as_deref()) {
        (Some(want), Some(have)) if want != have => Err(AppError::Status {
            status: axum::http::StatusCode::CONFLICT,
            code: crate::error::codes::FILTER_CHANGED,
            message: "The filters on the mail server have changed since they were listed; reload them and try again".into(),
        }
        .with_code(crate::error::codes::FILTER_CHANGED)),
        _ => Ok(()),
    }
}

async fn open_script(config: &AppConfig, session: &SessionState) -> Result<ServerScript, AppError> {
    ServerScript::open(config, &session.imap_endpoint(), &session.email, &session.password)
        .await
        .map_err(|e| {
            AppError::ServiceUnavailable(format!("Could not read the Sieve script: {e}"))
                .with_code(crate::error::codes::SIEVE_UNAVAILABLE)
                .with_detail(e)
        })
}

/// A rule that cannot be saved as given; the reason goes along as the detail.
fn invalid_filter(reason: String) -> AppError {
    AppError::BadRequest(reason.clone()).with_code(crate::error::codes::FILTER_INVALID).with_detail(reason)
}

/// Write the script back; the server's validation message is shown to the user.
async fn save_script(s: ServerScript) -> Result<(), AppError> {
    s.save().await.map_err(|e| {
        AppError::BadRequest(format!("The server rejected the filters: {e}"))
            .with_code(crate::error::codes::SIEVE_REJECTED)
            .with_detail(e)
    })
}

/// The rules, where they live (`source`), and whether Rave's own rules are
/// handed to the mail server's Sieve too (`sieve_push`, see
/// [`crate::sieve::pushes_filters`]).
fn rules_response(rules: Vec<FilterRule>, config: &AppConfig, session: &SessionState) -> Response {
    Json(serde_json::json!({
        "rules": rules,
        "source": if server_mode(config) { "sieve" } else { "local" },
        "sieve_push": crate::sieve::pushes_filters(config, &session.imap_endpoint()),
    }))
    .into_response()
}

/// Server-side Sieve rules tag with keywords; the editor works with tag ids.
/// Give each "tag" action the id of its keyword's tag. Filing into the trash
/// folder is the editor's Delete (which a server script holds as that, not
/// as `discard`: see [`actions_with_keywords`]).
async fn sieve_rules_with_tag_ids(
    db_pool_manager: &db::pool::DbPoolManager,
    user_hash: &str,
    mut rules: Vec<FilterRule>,
) -> Result<Vec<FilterRule>, AppError> {
    if rules.iter().flat_map(|r| r.actions.iter()).any(|a| a.action_type == "move") {
        let trash = db::pool::with_user_db(db_pool_manager, user_hash, |conn| Ok(trash_folder(conn)))
            .await
            .map_err(AppError::InternalError)?;
        for a in rules.iter_mut().flat_map(|r| r.actions.iter_mut()) {
            if a.action_type == "move" && a.action_value.as_deref() == Some(trash.as_str()) {
                *a = FilterAction { action_type: "delete".into(), action_value: None };
            }
        }
    }
    let keywords: Vec<String> = rules
        .iter()
        .flat_map(|r| r.actions.iter())
        .filter(|a| a.action_type == "tag")
        .filter_map(|a| a.action_value.clone())
        .collect();
    if keywords.is_empty() {
        return Ok(rules);
    }
    let ids = db::pool::with_user_db(db_pool_manager, user_hash, move |conn| {
        db::tags::tag_ids_for_keywords(conn, keywords.iter().map(String::as_str))
    })
    .await
    .map_err(AppError::InternalError)?;
    for a in rules.iter_mut().flat_map(|r| r.actions.iter_mut()).filter(|a| a.action_type == "tag") {
        if let Some(id) = a.action_value.as_ref().and_then(|kw| ids.get(&kw.to_ascii_lowercase())) {
            a.action_value = Some(id.clone());
        }
    }
    Ok(rules)
}

/// The editor's tag ids in "tag" actions as the keywords a Sieve script sets,
/// and Delete as filing into the trash folder: mail a filter deletes goes to
/// the Trash, as with Rave's own filters and "Also apply", not discarded for
/// good at delivery.
async fn actions_with_keywords(
    db_pool_manager: &db::pool::DbPoolManager,
    user_hash: &str,
    actions: Vec<FilterAction>,
) -> Result<Vec<FilterAction>, AppError> {
    if !actions.iter().any(|a| a.action_type == "tag" || a.action_type == "delete") {
        return Ok(actions);
    }
    db::pool::with_user_db(db_pool_manager, user_hash, move |conn| {
        actions
            .into_iter()
            .map(|mut a| {
                if a.action_type == "tag" {
                    let value = a.action_value.as_deref().filter(|v| !v.is_empty()).ok_or("Choose a tag for the Tag action")?;
                    a.action_value = Some(db::tags::keyword_for_tag_value(conn, value)?);
                } else if a.action_type == "delete" {
                    a = FilterAction { action_type: "move".into(), action_value: Some(trash_folder(conn)) };
                }
                Ok(a)
            })
            .collect()
    })
    .await
    .map_err(invalid_filter)
}

/// The rule with `id` from a server script's rules, tag actions as tag ids.
async fn sieve_rule(
    db_pool_manager: &db::pool::DbPoolManager,
    user_hash: &str,
    rules: Vec<FilterRule>,
    id: &str,
) -> Result<Option<FilterRule>, AppError> {
    let rule: Vec<FilterRule> = rules.into_iter().filter(|r| r.id == id).collect();
    Ok(sieve_rules_with_tag_ids(db_pool_manager, user_hash, rule).await?.into_iter().next())
}

/// `GET /api/filters`
pub async fn list_filters_handler(
    Extension(session): Extension<SessionState>,
    Extension(config): Extension<Arc<AppConfig>>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
) -> Result<Response, AppError> {
    let rules = current_rules(&config, &session, &db_pool_manager).await?;
    Ok(rules_response(rules, &config, &session))
}

/// The user's rules as the editor lists them: Rave's own, or those of the
/// server's Sieve script (tag actions as tag ids).
pub(crate) async fn current_rules(
    config: &AppConfig,
    session: &SessionState,
    db_pool_manager: &db::pool::DbPoolManager,
) -> Result<Vec<FilterRule>, AppError> {
    if server_mode(config) {
        let s = open_script(config, session).await?;
        let rules = s.script.rules();
        s.close().await;
        return sieve_rules_with_tag_ids(db_pool_manager, &session.user_hash, rules).await;
    }
    db::pool::with_user_db(db_pool_manager, &session.user_hash, db::filters::list_filters)
        .await
        .map_err(AppError::InternalError)
}

/// Who writes a filter: the user (the web), or an AI agent (MCP
/// `filters.write`, `crate::mcp`), which may only file and tag and only
/// change or delete filters agents made.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Writer {
    User,
    Agent,
}

/// Most filters agents may have made at once (per user).
pub(crate) const MAX_AGENT_FILTERS: usize = 50;

/// What an agent's filter may do: file and tag. Never forward, discard or
/// anything else that sends mail out or destroys it.
pub(crate) const AGENT_ACTIONS: &[&str] = &["tag", "mark_read", "mark_starred", "move"];

/// An agent's request refused by Rave's own rules (the agent gets the text).
fn agent_refused(message: impl Into<String>) -> AppError {
    AppError::Status { status: axum::http::StatusCode::FORBIDDEN, code: crate::error::codes::MCP_REFUSED, message: message.into() }
}

/// An agent may write only filing and tagging actions, never raw Sieve.
fn agent_actions_allowed(raw: bool, actions: &[FilterAction]) -> Result<(), AppError> {
    if raw {
        return Err(agent_refused("Agents cannot write Sieve text"));
    }
    if let Some(a) = actions.iter().find(|a| !AGENT_ACTIONS.contains(&a.action_type.as_str())) {
        return Err(agent_refused(format!(
            "Agents' filters can only file and tag (move to a folder, tag, mark read, star); \"{}\" is not allowed",
            a.action_type
        )));
    }
    Ok(())
}

/// An agent may change or delete only a filter an agent made, and change it
/// only while it still just files and tags (the user may have added more).
fn agent_may_touch(rule: &FilterRule, changing: bool) -> Result<(), AppError> {
    if !rule.agent {
        return Err(agent_refused("This filter is the user's own; agents can change or delete only filters an agent made"));
    }
    if changing && (rule.raw.is_some() || !rule.actions.iter().all(|a| AGENT_ACTIONS.contains(&a.action_type.as_str()))) {
        return Err(agent_refused("The user has changed this filter to do more than file and tag; agents can no longer change it"));
    }
    Ok(())
}

fn agent_limit() -> AppError {
    agent_refused(format!("Agents have made {MAX_AGENT_FILTERS} filters already, the most allowed; change or delete one of them first"))
}

/// `POST /api/filters`
pub async fn create_filter_handler(
    Extension(session): Extension<SessionState>,
    Extension(config): Extension<Arc<AppConfig>>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Json(body): Json<CreateBody>,
) -> Result<Response, AppError> {
    let created = create_filter(&session, &config, &db_pool_manager, body, Writer::User).await;
    if created.is_ok() {
        db_pool_manager.stats().bump(&session.user_hash, crate::internal_stats::Key::FiltersCreated);
    }
    created
}

/// Create a filter as the web does; an agent's is marked as such and goes last.
pub(crate) async fn create_filter(
    session: &SessionState,
    config: &Arc<AppConfig>,
    db_pool_manager: &db::pool::DbPoolManager,
    CreateBody { rule: mut body, raw, first }: CreateBody,
    writer: Writer,
) -> Result<Response, AppError> {
    let agent = writer == Writer::Agent;
    // Agents' rules always go last: the user's run first.
    let first = first && !agent;
    if agent {
        agent_actions_allowed(raw.is_some(), &body.actions)?;
    }
    refuse_forward_in_demo(config, Some(&body.actions))?;
    if config.demo.mode && raw.is_some() {
        return Err(demo_refused("Not available in the demo"));
    }
    if server_mode(config) {
        let edit = match raw {
            Some(text) => RuleEdit::Raw { name: body.name, text },
            None => RuleEdit::Structured {
                name: body.name,
                data: RuleData {
                    enabled: body.enabled,
                    match_mode: body.match_mode,
                    conditions: body.conditions,
                    actions: actions_with_keywords(db_pool_manager, &session.user_hash, body.actions).await?,
                    stop_processing: body.stop_processing,
                },
            },
        };
        let mut s = open_script(config, session).await?;
        if agent && s.script.rules().iter().filter(|r| r.agent).count() >= MAX_AGENT_FILTERS {
            s.close().await;
            return Err(agent_limit());
        }
        let id = if first { s.script.add_first(edit, Some(JUNK_SENDERS_RULE)) } else { s.script.add(edit) }.map_err(invalid_filter)?;
        if agent {
            s.script.mark_agent(&id).map_err(invalid_filter)?;
        }
        let rules = s.script.rules();
        let rule = sieve_rule(db_pool_manager, &session.user_hash, rules, &id).await?;
        save_script(s).await?;
        return Ok(Json(rule).into_response());
    }
    let created = db::pool::with_user_db(db_pool_manager, &session.user_hash, move |conn| {
        if agent {
            let rules = db::filters::list_filters(conn)?;
            if rules.iter().filter(|r| r.agent).count() >= MAX_AGENT_FILTERS {
                return Ok(None);
            }
            // After every other filter: the user's run first.
            body.priority = rules.iter().map(|r| r.priority).max().map_or(0, |p| p + 1);
        } else if first {
            body.priority = db::filters::list_filters(conn)?.iter().map(|r| r.priority).min().map_or(0, |p| p - 1);
        }
        let rule = db::filters::create_filter_by(conn, &body, agent)?;
        let rules = db::filters::list_filters(conn).unwrap_or_default();
        Ok(Some((rule, rules)))
    })
    .await
    .map_err(invalid_filter)?;
    let (rule, rules) = created.ok_or_else(agent_limit)?;
    push_sieve_async(config, session, db_pool_manager, rules).await;
    Ok(Json(rule).into_response())
}

/// `PUT /api/filters/{id}`
pub async fn update_filter_handler(
    Extension(session): Extension<SessionState>,
    Extension(config): Extension<Arc<AppConfig>>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Path(id): Path<String>,
    Json(body): Json<UpdateBody>,
) -> Result<Response, AppError> {
    update_filter(&session, &config, &db_pool_manager, id, body, Writer::User).await
}

/// Change a filter as the web does; an agent only one an agent made (checked
/// while the script is open or in the same database call, so a filter cannot
/// change hands in between).
pub(crate) async fn update_filter(
    session: &SessionState,
    config: &Arc<AppConfig>,
    db_pool_manager: &db::pool::DbPoolManager,
    id: String,
    UpdateBody { rule: body, raw, version }: UpdateBody,
    writer: Writer,
) -> Result<Response, AppError> {
    let agent = writer == Writer::Agent;
    if agent {
        agent_actions_allowed(raw.is_some(), body.actions.as_deref().unwrap_or_default())?;
        if body.priority.is_some() {
            return Err(agent_refused("Agents cannot reorder filters"));
        }
    }
    refuse_forward_in_demo(config, body.actions.as_deref())?;
    if config.demo.mode && raw.is_some() {
        return Err(demo_refused("Not available in the demo"));
    }
    if server_mode(config) {
        let mut s = open_script(config, session).await?;
        let current = s
            .script
            .rules()
            .into_iter()
            .find(|r| r.id == id)
            .ok_or_else(|| AppError::NotFound("Filter rule not found".to_string()))?;
        check_version(&current, version.as_deref())?;
        if agent {
            agent_may_touch(&current, true)?;
        }
        let name = body.name.unwrap_or(current.name);
        let edit = match (raw, current.raw) {
            (Some(text), _) => RuleEdit::Raw { name, text },
            // A raw rule renamed or toggled without new text: keep its text.
            (None, Some(text)) if body.conditions.is_none() && body.actions.is_none() => RuleEdit::Raw { name, text },
            _ => RuleEdit::Structured {
                name,
                data: RuleData {
                    enabled: body.enabled.unwrap_or(current.enabled),
                    match_mode: body.match_mode.unwrap_or(current.match_mode),
                    conditions: body.conditions.unwrap_or(current.conditions),
                    actions: match body.actions {
                        Some(actions) => actions_with_keywords(db_pool_manager, &session.user_hash, actions).await?,
                        None => current.actions,
                    },
                    stop_processing: body.stop_processing.unwrap_or(current.stop_processing),
                },
            },
        };
        s.script.update(&id, edit).map_err(invalid_filter)?;
        let rules = s.script.rules();
        let rule = sieve_rule(db_pool_manager, &session.user_hash, rules, &id).await?;
        save_script(s).await?;
        return Ok(Json(rule).into_response());
    }
    let changed = db::pool::with_user_db(db_pool_manager, &session.user_hash, move |conn| {
        if agent {
            match db::filters::get_filter(conn, &id)? {
                None => return Ok(Ok(None)),
                Some(current) => {
                    if let Err(e) = agent_may_touch(&current, true) {
                        return Ok(Err(e));
                    }
                }
            }
        }
        let rule = db::filters::update_filter(conn, &id, &body)?;
        let rules = db::filters::list_filters(conn).unwrap_or_default();
        Ok(Ok(rule.map(|rule| (rule, rules))))
    })
    .await
    .map_err(invalid_filter)??;
    let (rule, rules) = changed.ok_or_else(|| AppError::NotFound("Filter rule not found".to_string()))?;
    push_sieve_async(config, session, db_pool_manager, rules).await;
    Ok(Json(rule).into_response())
}

/// `DELETE /api/filters/{id}`
pub async fn delete_filter_handler(
    Extension(session): Extension<SessionState>,
    Extension(config): Extension<Arc<AppConfig>>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Path(id): Path<String>,
    Query(q): Query<DeleteQuery>,
) -> Result<Response, AppError> {
    delete_filter(&session, &config, &db_pool_manager, id, q.version, Writer::User).await
}

/// Delete a filter as the web does; an agent only one an agent made.
pub(crate) async fn delete_filter(
    session: &SessionState,
    config: &Arc<AppConfig>,
    db_pool_manager: &db::pool::DbPoolManager,
    id: String,
    version: Option<String>,
    writer: Writer,
) -> Result<Response, AppError> {
    let agent = writer == Writer::Agent;
    if server_mode(config) {
        let mut s = open_script(config, session).await?;
        let current = s.script.rules().into_iter().find(|r| r.id == id).ok_or_else(|| AppError::NotFound("Filter rule not found".to_string()))?;
        check_version(&current, version.as_deref())?;
        if agent {
            agent_may_touch(&current, false)?;
        }
        s.script.delete(&id).map_err(AppError::NotFound)?;
        save_script(s).await?;
        return Ok(Json(serde_json::json!({ "status": "ok" })).into_response());
    }
    let deleted = db::pool::with_user_db(db_pool_manager, &session.user_hash, move |conn| {
        if agent
            && let Some(current) = db::filters::get_filter(conn, &id)?
            && let Err(e) = agent_may_touch(&current, false)
        {
            return Ok(Err(e));
        }
        let deleted = db::filters::delete_filter(conn, &id)?;
        let rules = db::filters::list_filters(conn).unwrap_or_default();
        Ok(Ok((deleted, rules)))
    })
    .await
    .map_err(AppError::InternalError)??;
    let (deleted, rules) = deleted;
    if !deleted {
        return Err(AppError::NotFound("Filter rule not found".to_string()));
    }
    push_sieve_async(config, session, db_pool_manager, rules).await;
    Ok(Json(serde_json::json!({ "status": "ok" })).into_response())
}

#[derive(Deserialize)]
pub struct ReorderBody {
    /// Ordered list of filter rule IDs. Rules are assigned priority 0, 1, 2, ... in this order.
    pub ids: Vec<String>,
}

/// `PUT /api/filters/reorder`
pub async fn reorder_filters_handler(
    Extension(session): Extension<SessionState>,
    Extension(config): Extension<Arc<AppConfig>>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Json(body): Json<ReorderBody>,
) -> Result<Response, AppError> {
    if server_mode(&config) {
        let mut s = open_script(&config, &session).await?;
        s.script.reorder(&body.ids).map_err(AppError::BadRequest)?;
        let rules = s.script.rules();
        save_script(s).await?;
        let rules = sieve_rules_with_tag_ids(&db_pool_manager, &session.user_hash, rules).await?;
        return Ok(rules_response(rules, &config, &session));
    }
    let rules = db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
        db::filters::reorder_filters(conn, &body.ids)?;
        db::filters::list_filters(conn)
    })
    .await
    .map_err(AppError::InternalError)?;
    push_sieve_async(&config, &session, &db_pool_manager, rules.clone()).await;
    Ok(rules_response(rules, &config, &session))
}

/// Name of the Sieve rule that holds senders marked "always junk".
const JUNK_SENDERS_RULE: &str = "Spam senders";

#[derive(Deserialize)]
pub struct JunkSenderBody {
    pub address: String,
    /// true: always file mail from this sender as junk; false: stop doing so.
    pub blocked: bool,
}

/// `POST /api/filters/junk-sender`
///
/// Server-side Sieve mode: add or remove `address` in the "Spam senders" rule, which
/// files mail from its senders into the Junk folder and is kept first in the script.
pub async fn junk_sender_handler(
    Extension(session): Extension<SessionState>,
    Extension(config): Extension<Arc<AppConfig>>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Json(body): Json<JunkSenderBody>,
) -> Result<Response, AppError> {
    if !server_mode(&config) {
        return Err(AppError::BadRequest("Blocking senders needs server-side Sieve (SIEVE_SCRIPT)".to_string())
            .with_code(crate::error::codes::SIEVE_NOT_CONFIGURED));
    }
    let junk_folder = db::pool::with_user_db(&db_pool_manager, &session.user_hash, |conn| {
        Ok(db::folders::find_folder_by_attribute(conn, "\\Junk").ok().flatten())
    })
    .await
    .ok()
    .flatten()
    .unwrap_or_else(|| "Spam".to_string());

    let mut s = open_script(&config, &session).await?;
    let changed = s
        .script
        .set_sender_blocked(JUNK_SENDERS_RULE, &body.address, &junk_folder, body.blocked)
        .map_err(invalid_filter)?;
    if changed {
        save_script(s).await?;
    } else {
        s.close().await;
    }
    Ok(Json(serde_json::json!({ "changed": changed, "rule": JUNK_SENDERS_RULE })).into_response())
}

/// `POST /api/filters/apply`
///
/// Runs all enabled filter rules against every message currently cached in INBOX.
/// Useful after creating or editing rules to apply them retroactively.
/// Returns the number of messages that matched at least one rule.
pub async fn apply_filters_handler(
    Extension(session): Extension<SessionState>,
    Extension(config): Extension<Arc<AppConfig>>,
    Extension(imap_client): Extension<Arc<dyn ImapClient>>,
    Extension(transport): Extension<Arc<MailTransport>>,
    Extension(smtp_client): Extension<Arc<dyn SmtpClient>>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
) -> Result<Response, AppError> {
    let messages = db::pool::with_user_db(&db_pool_manager, &session.user_hash, |conn| {
        db::messages::list_messages_in_folder(conn, "INBOX")
    })
    .await
    .map_err(|e| AppError::InternalError(format!("Failed to list messages: {e}")))?;

    let creds = session.imap_creds();

    let smtp_creds_opt: Option<SmtpCredentials> = transport.smtp_login(
        &config,
        &session.imap_endpoint(),
        Some(&session.smtp_endpoint()),
        &session.email,
        &session.password,
    );

    let server_rules: Option<Vec<FilterRule>> = if server_mode(&config) {
        let s = open_script(&config, &session).await?;
        let rules = s.script.rules();
        s.close().await;
        Some(sieve_rules_with_tag_ids(&db_pool_manager, &session.user_hash, rules).await?)
    } else {
        None
    };

    let mut applied = 0u32;
    let mut moved = 0u64;
    let mut errors: Vec<String> = Vec::new();
    let mut forward_guard = ForwardGuard::new(&config, &session.email, &session.user_hash);

    'msg: for msg in &messages {
        let owned_ctx = OwnedMessageContext {
            from_address: msg.from_address.clone(),
            from_name: msg.from_name.clone(),
            to_addresses: msg.to_addresses.clone(),
            cc_addresses: msg.cc_addresses.clone(),
            subject: msg.subject.clone(),
            body_snippet: msg.snippet.clone(),
            size: msg.size,
            has_attachments: msg.has_attachments,
            is_reply: msg.in_reply_to.is_some(),
        };
        let server_rules = server_rules.clone();
        let matched = db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
            let ctx = MessageContext {
                from_address: &owned_ctx.from_address,
                from_name: &owned_ctx.from_name,
                to_addresses: &owned_ctx.to_addresses,
                cc_addresses: &owned_ctx.cc_addresses,
                subject: &owned_ctx.subject,
                body_snippet: &owned_ctx.body_snippet,
                size: owned_ctx.size,
                has_attachments: owned_ctx.has_attachments,
                is_reply: owned_ctx.is_reply,
            };
            match server_rules {
                Some(rules) => Ok(db::filters::matching_rules_in(rules, &ctx)),
                None => db::filters::matching_rules(conn, &ctx),
            }
        })
        .await;
        let matched = match matched {
            Ok(m) => m,
            Err(e) => { errors.push(format!("uid {}: {e}", msg.uid)); continue; }
        };

        if matched.is_empty() {
            continue;
        }
        applied += 1;

        for rule in matched {
            for action in &rule.actions {
                match action.action_type.as_str() {
                    "mark_read" => {
                        match imap_client.add_flags(&creds, "INBOX", msg.uid, &["\\Seen"]).await {
                            Ok(_) => {
                                let uid = msg.uid;
                                let _ = db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
                                    db::messages::update_message_flags(conn, "INBOX", uid, "\\Seen")
                                }).await;
                            }
                            Err(e) => errors.push(format!("uid {} mark_read: {e}", msg.uid)),
                        }
                    }
                    "mark_starred" => {
                        match imap_client.add_flags(&creds, "INBOX", msg.uid, &["\\Flagged"]).await {
                            Ok(_) => {
                                let uid = msg.uid;
                                let _ = db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
                                    db::messages::update_message_flags(conn, "INBOX", uid, "\\Flagged")
                                }).await;
                            }
                            Err(e) => errors.push(format!("uid {} mark_starred: {e}", msg.uid)),
                        }
                    }
                    "move" => {
                        if let Some(ref target) = action.action_value {
                            match imap_client.move_message(&creds, "INBOX", msg.uid, target).await {
                                Ok(_) => {
                                    let uid = msg.uid;
                                    let user = session.user_hash.clone();
                                    let _ = db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
                                        // Run by hand on mail already there: no new mail where it goes.
                                        crate::webhooks::note_left(conn, &user, "INBOX", &[uid]);
                                        db::messages::delete_message(conn, "INBOX", uid)
                                    }).await;
                                    moved += 1;
                                    continue 'msg;
                                }
                                Err(e) => errors.push(format!("uid {} move: {e}", msg.uid)),
                            }
                        }
                    }
                    "delete" => {
                        match imap_client.move_message(&creds, "INBOX", msg.uid, "Trash").await {
                            Ok(_) => {
                                let uid = msg.uid;
                                let _ = db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
                                    db::messages::delete_message(conn, "INBOX", uid)
                                }).await;
                                moved += 1;
                                continue 'msg;
                            }
                            Err(e) => errors.push(format!("uid {} delete: {e}", msg.uid)),
                        }
                    }
                    "tag" => {
                        if let Some(ref tag_id) = action.action_value {
                            let tag_id = tag_id.clone();
                            let tag = db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
                                db::tags::get_tag(conn, &tag_id)
                            }).await;
                            let ctx = crate::routes::tags::TagCtx {
                                imap_client: imap_client.as_ref(),
                                creds: &creds,
                                db_pool_manager: &db_pool_manager,
                                user_hash: &session.user_hash,
                            };
                            let result = match tag {
                                Ok(Some(tag)) => crate::routes::tags::set_tag_on_messages(ctx, &tag, "INBOX", vec![msg.uid], true).await.map(|_| ()),
                                Ok(None) => Ok(()),
                                Err(e) => Err(e),
                            };
                            if let Err(e) = result {
                                errors.push(format!("uid {} tag: {e}", msg.uid));
                            }
                        }
                    }
                    "forward" => {
                        if let (Some(forward_to), Some(smtp_creds)) = (&action.action_value, &smtp_creds_opt) {
                            if !forward_guard.allows(&db_pool_manager, imap_client.as_ref(), &creds, msg.uid, &msg.from_address).await {
                                errors.push(format!("uid {} forward: not forwarded (own address, already forwarded, or demo)", msg.uid));
                                continue;
                            }
                            let fwd = forward_message(&session.email, forward_to, msg);
                            if let Err(e) = smtp_client.send_message(smtp_creds, &fwd).await {
                                errors.push(format!("uid {} forward: {e}", msg.uid));
                            }
                        }
                    }
                    _ => {}
                }
            }
            if rule.stop_processing {
                break;
            }
        }
    }

    db_pool_manager.stats().add(&session.user_hash, crate::internal_stats::Key::FilterMoved, moved);
    Ok(Json(serde_json::json!({ "applied": applied, "errors": errors })).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stale_version_is_refused() {
        let rule = |version: Option<&str>| FilterRule {
            id: "s3".into(), name: "R".into(), enabled: true, priority: 0, conditions: vec![], match_mode: "all".into(),
            actions: vec![], stop_processing: false, created_at: String::new(), updated_at: String::new(), raw: None, agent: false,
            version: version.map(str::to_string),
        };
        assert!(check_version(&rule(Some("a")), Some("a")).is_ok());
        assert!(check_version(&rule(Some("a")), None).is_ok(), "an agent or older client sends none");
        assert!(check_version(&rule(None), Some("a")).is_ok(), "Rave's own rules have stable ids");
        let err = check_version(&rule(Some("b")), Some("a")).unwrap_err();
        assert!(format!("{err:?}").contains("FILTER_CHANGED"), "{err:?}");
    }

    #[test]
    fn own_addresses_are_recognised() {
        let own = vec!["alex@example.com".to_string(), "info@example.org".to_string()];
        assert!(own_address("alex@example.com", &own));
        assert!(own_address("Alex Morgan <ALEX@example.com>", &own));
        assert!(own_address("info@example.org", &own));
        assert!(own_address("", &own), "no sender: never forwarded");
        assert!(!own_address("sam@example.com", &own));
    }

    #[test]
    fn a_filter_forward_is_marked() {
        let msg = db::messages::CachedMessage {
            uid: 1,
            folder: "INBOX".into(),
            message_id: None,
            in_reply_to: None,
            references_header: None,
            subject: "Hello".into(),
            from_address: "sam@example.com".into(),
            from_name: String::new(),
            to_addresses: String::new(),
            cc_addresses: String::new(),
            date: String::new(),
            flags: String::new(),
            size: 1,
            has_attachments: false,
            snippet: "Hi".into(),
            reaction: None,
            date_epoch: 0,
            fetched_from: None,
        };
        let fwd = forward_message("alex@example.com", "kim@example.net", &msg);
        assert!(fwd.filter_forward && fwd.subject == "Fwd: Hello");
        let bytes = crate::routes::send::build_rfc822_bytes(&fwd, "<a@example.com>").unwrap();
        assert!(String::from_utf8_lossy(&bytes).contains("X-Rave-Forwarded: yes\r\n"));
    }

    #[tokio::test]
    async fn the_forward_guard_stops_loops() {
        let pool = db::pool::DbPoolManager::new("/tmp/rav-test-forward".into(), 1, std::time::Duration::from_secs(60), 10);
        let imap = crate::imap::client::mock::MockImapClient::new();
        let creds = ImapCredentials { host: "imap.example.com".into(), port: 993, tls: true, email: "alex@example.com".into(), password: "x".into() };
        let mut config: AppConfig = figment::Figment::new().extract().unwrap();
        let mut guard = ForwardGuard::new(&config, "alex@example.com", "h");
        guard.own = Some(vec!["alex@example.com".into()]);
        guard.forwarded = Some([7].into_iter().collect());
        assert!(guard.allows(&pool, &imap, &creds, 8, "sam@example.com").await);
        assert!(!guard.allows(&pool, &imap, &creds, 7, "sam@example.com").await, "forwarded by a filter already");
        assert!(!guard.allows(&pool, &imap, &creds, 8, "Alex <alex@example.com>").await, "from the account itself");
        config.demo.mode = true;
        let mut demo = ForwardGuard::new(&config, "alex@example.com", "h");
        assert!(!demo.allows(&pool, &imap, &creds, 8, "sam@example.com").await, "never in the demo");
    }
}
