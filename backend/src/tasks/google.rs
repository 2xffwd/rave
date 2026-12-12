//! Google Tasks lists of a connected Google account, two-way through the
//! Tasks API v1, with the OAuth grant Google calendars use
//! (`crate::calendar::google`).
//!
//! - **Scope:** `https://www.googleapis.com/auth/tasks`, asked for
//!   incrementally: turning Tasks on for an account whose grant lacks it
//!   keeps the switch on with the status `needs_scope`, and the user
//!   approves at Google (`/api/calendar/google/connect?tasks=1`); the new
//!   grant (with `include_granted_scopes`) still holds the calendar. The
//!   scopes a grant holds are read from Google's token answers.
//! - **What Google carries:** a title, notes, a due *date* (Google drops the
//!   time of day), completed and when, and subtasks (`parent`, `position`).
//!   No priority, no due time, no reminders: those are not offered for
//!   Google lists (the list's `features`), and the API refuses them. The
//!   link to the mail a task was made from is kept in Rave only.
//! - **Sync** with the account's calendars (and when the Tasks view opens):
//!   the account's lists, then each switched-on list's tasks (completed and
//!   hidden ones too), a task fetched again only when its etag changed. Each
//!   task is kept as an iCalendar object made by Rave, so a list that is
//!   detached carries on as a list of Rave's own.
//! - **Detaching** as for CalDAV lists: a list Google no longer lists, or
//!   that answers 404, and lists of an account switched off or disconnected,
//!   stay in Rave unless the user asks to remove them from Rave.
//! - **Writes:** the task is read from Google first; when Google changed a
//!   field the user changed too, it is a conflict (Google's copy is
//!   stored), otherwise only the user's fields are sent (PATCH; `move` for
//!   a new parent).

use std::collections::HashMap;

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::store::{self, CardList, Listed, RemoteRef, Stored};
use super::vtodo::{self, DueInput, Patch, Todo};
use super::TaskError;
use crate::calendar::google::api_error::{self, Refusal};
use crate::calendar::google::{GoogleCalendar, TASKS_SCOPE};
use crate::db;

pub const API: &str = "https://tasks.googleapis.com/tasks/v1";
/// Pages of 100 tasks read per list and sync at most.
const MAX_PAGES: usize = 200;
const MAX_LISTS: usize = 100;
/// Google's own limits.
const MAX_GOOGLE_TITLE: usize = 1024;
const MAX_GOOGLE_NOTES: usize = 8192;

pub fn has_tasks_scope(scopes: Option<&str>) -> bool {
    scopes.is_some_and(|s| s.split_whitespace().any(|x| x == TASKS_SCOPE))
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct GoogleTasksView {
    pub enabled: bool,
    /// pending | ok | error | needs_scope (null while off)
    pub status: Option<String>,
    pub error: Option<String>,
    /// `api_disabled`: the Tasks API is not enabled in the Google Cloud
    /// project of Rave's OAuth client; `error_detail` is the console page
    /// that enables it. Read from `error` (no column of its own).
    pub error_code: Option<String>,
    pub error_detail: Option<String>,
    pub last_ok_at: Option<i64>,
    pub lists: Vec<CardList>,
}

pub fn view(conn: &Connection, account: i64) -> Result<GoogleTasksView, String> {
    let Some(mut v) = conn
        .query_row("SELECT tasks, task_status, task_error, task_last_ok_at FROM google_accounts WHERE id = ?1", [account], |r| {
            Ok(GoogleTasksView { enabled: r.get::<_, i64>(0)? != 0, status: r.get(1)?, error: r.get(2)?, last_ok_at: r.get(3)?, ..GoogleTasksView::default() })
        })
        .optional()
        .map_err(store::sql)?
    else {
        return Ok(GoogleTasksView::default());
    };
    if let Some(url) = v.error.as_deref().and_then(api_error::disabled_url) {
        v.error_code = Some("api_disabled".into());
        v.error_detail = Some(url);
    }
    v.lists = store::card_lists(conn, "google", account)?;
    Ok(v)
}

fn email_of(conn: &Connection, account: i64) -> Result<String, String> {
    conn.query_row("SELECT email FROM google_accounts WHERE id = ?1", [account], |r| r.get(0)).map_err(store::sql)
}

/// The account's lists go (Tasks off, or the account disconnected): kept in
/// Rave as lists of its own when `keep`. Nothing changes at Google.
pub fn release(conn: &Connection, account: i64, keep: bool) -> Result<(), String> {
    let Some(email) = conn.query_row("SELECT email FROM google_accounts WHERE id = ?1", [account], |r| r.get::<_, String>(0)).optional().map_err(store::sql)? else {
        return Ok(());
    };
    let tx = store::write_tx(conn)?;
    store::release_source(&tx, "google", account, keep, &email)?;
    tx.execute("UPDATE google_accounts SET tasks = 0, task_status = NULL, task_error = NULL, task_last_ok_at = NULL WHERE id = ?1", [account])
        .map_err(store::sql)?;
    tx.commit().map_err(store::sql)
}

fn set_status(conn: &Connection, account: i64, status: &str, error: Option<&str>, ok_at: Option<i64>) -> Result<(), String> {
    conn.execute(
        "UPDATE google_accounts SET task_status = ?2, task_error = ?3, task_last_ok_at = COALESCE(?4, task_last_ok_at) WHERE id = ?1",
        params![account, status, error, ok_at],
    )
    .map_err(store::sql)?;
    Ok(())
}

fn key_of(id: &str) -> String {
    id.to_string()
}

// ---------------------------------------------------------------------------
// Google's types
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct Page<T> {
    #[serde(default = "Vec::new")]
    items: Vec<T>,
    #[serde(rename = "nextPageToken")]
    next: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GList {
    id: String,
    #[serde(default)]
    title: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct GTask {
    pub id: String,
    #[serde(default)]
    pub etag: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
    /// needsAction | completed
    #[serde(default)]
    pub status: Option<String>,
    /// RFC 3339; only the date counts.
    #[serde(default)]
    pub due: Option<String>,
    #[serde(default)]
    pub completed: Option<String>,
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub position: Option<String>,
    #[serde(default)]
    pub deleted: Option<bool>,
}

fn clip(s: &str, max: usize) -> String {
    crate::calendar::ics::clip_chars(s, max)
}

/// A Google task as Rave keeps it: an iCalendar object made from its fields
/// (UID = the task's id), and what is read from it. `mail`: the link Rave
/// keeps for it.
pub fn to_todo(t: &GTask, mail: Option<vtodo::MailLink>) -> Result<(String, Todo), TaskError> {
    if t.id.is_empty() || t.id.len() > 1000 || t.id.chars().any(|c| c.is_control()) {
        return Err(TaskError::Invalid("task id".into()));
    }
    let due = t.due.as_deref().and_then(|d| d.get(..10)).filter(|d| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").is_ok());
    let completed = t.status.as_deref() == Some("completed");
    let patch = Patch {
        title: Some(clip(t.title.as_deref().unwrap_or("").trim(), vtodo::MAX_TITLE_CHARS)),
        notes: Some(clip(t.notes.as_deref().unwrap_or(""), vtodo::MAX_NOTES_CHARS)),
        due: Some(due.map(|d| DueInput { value: d.to_string(), all_day: true, zone: None })),
        completed: Some(completed),
        parent_uid: Some(t.parent.clone().filter(|p| !p.is_empty() && p.len() <= 1000 && !p.chars().any(char::is_control))),
        mail: Some(mail),
        ..Patch::default()
    };
    let raw = vtodo::new_object(&t.id, &patch, chrono::Utc::now()).map_err(TaskError::from)?;
    let mut todo = vtodo::parse(&raw, chrono_tz::UTC).ok_or(TaskError::Invalid("unreadable".into()))?;
    if completed {
        todo.completed_at = t
            .completed
            .as_deref()
            .and_then(|c| chrono::DateTime::parse_from_rfc3339(c).ok())
            .map(|c| c.with_timezone(&chrono::Utc).to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
            .or(todo.completed_at);
    }
    Ok((raw, todo))
}

/// The fields of a change as Google takes them.
fn google_body(patch: &Patch) -> Result<Value, TaskError> {
    if patch.priority.is_some_and(|p| p != 0) || matches!(patch.reminder_minutes, Some(Some(_))) {
        return Err(TaskError::Invalid("Google Tasks has no priority or reminders".into()));
    }
    let mut body = serde_json::Map::new();
    if let Some(t) = &patch.title {
        body.insert("title".into(), json!(clip(t.trim(), MAX_GOOGLE_TITLE)));
    }
    if let Some(n) = &patch.notes {
        body.insert("notes".into(), json!(clip(n, MAX_GOOGLE_NOTES)));
    }
    if let Some(d) = &patch.due {
        let v = match d {
            None => Value::Null,
            Some(d) => {
                // Google keeps the date only.
                let date = d.value.trim().get(..10).filter(|x| chrono::NaiveDate::parse_from_str(x, "%Y-%m-%d").is_ok()).ok_or(TaskError::Invalid("due".into()))?;
                json!(format!("{date}T00:00:00.000Z"))
            }
        };
        body.insert("due".into(), v);
    }
    // A board column's STATUS, as far as Google can hold it.
    let done = patch.completed.or(patch.status.as_deref().map(|s| matches!(s, "COMPLETED" | "CANCELLED")));
    if let Some(done) = done {
        body.insert("status".into(), json!(if done { "completed" } else { "needsAction" }));
        if !done {
            body.insert("completed".into(), Value::Null);
        }
    }
    Ok(Value::Object(body))
}

// ---------------------------------------------------------------------------
// Client
// ---------------------------------------------------------------------------

/// Google Tasks for the connected accounts of [`GoogleCalendar`].
pub struct GoogleTasks<'a> {
    g: &'a GoogleCalendar,
    api: String,
}

enum Got<T> {
    Ok(T),
    /// 404/410.
    Gone,
}

impl<'a> GoogleTasks<'a> {
    pub fn new(g: &'a GoogleCalendar) -> Self {
        GoogleTasks { g, api: API.to_string() }
    }

    #[cfg(test)]
    pub fn with_api(g: &'a GoogleCalendar, api: &str) -> Self {
        GoogleTasks { g, api: api.to_string() }
    }

    async fn send(&self, req: reqwest::RequestBuilder, what: &str) -> Result<Got<Option<Value>>, TaskError> {
        let resp = req.send().await.map_err(|e| TaskError::Google(format!("{what}: {}", e.without_url())))?;
        let status = resp.status().as_u16();
        match status {
            200..=299 => {
                let bytes = resp.bytes().await.map_err(|e| TaskError::Google(format!("{what}: {}", e.without_url())))?;
                if bytes.len() > 10 * 1024 * 1024 {
                    return Err(TaskError::Google(format!("{what}: answer too large")));
                }
                Ok(Got::Ok(if bytes.is_empty() { None } else { serde_json::from_slice(&bytes).ok() }))
            }
            404 | 410 => Ok(Got::Gone),
            401 | 403 => {
                let text = resp.text().await.unwrap_or_default();
                let e = api_error::parse(&text);
                e.log(status, what);
                match e.refusal(api_error::TASKS_SERVICE) {
                    Refusal::NeedsScope => Err(TaskError::NeedsScope),
                    Refusal::ApiDisabled { url } => Err(TaskError::Google(api_error::disabled_message("Google Tasks API", &url))),
                    Refusal::Other => Err(TaskError::Google(format!("{what}: refused ({status})"))),
                }
            }
            s => Err(TaskError::Google(format!("{what}: Google answered {s}"))),
        }
    }

    async fn token(&self, pool: &db::pool::DbPoolManager, user: &str, account: i64) -> Result<String, TaskError> {
        self.g.access_token(pool, user, account).await.map_err(TaskError::Google)
    }

    async fn lists(&self, token: &str) -> Result<Vec<Listed>, TaskError> {
        let mut out = Vec::new();
        let mut page: Option<String> = None;
        for _ in 0..10 {
            let mut req = self.g.http().get(format!("{}/users/@me/lists", self.api)).bearer_auth(token).query(&[("maxResults", "100")]);
            if let Some(p) = &page {
                req = req.query(&[("pageToken", p)]);
            }
            let Got::Ok(Some(v)) = self.send(req, "Google task lists").await? else {
                return Err(TaskError::Google("Google task lists: no answer".into()));
            };
            let p: Page<GList> = serde_json::from_value(v).map_err(|e| TaskError::Google(format!("Google task lists: {e}")))?;
            for l in p.items {
                if l.id.is_empty() || l.id.len() > 1000 {
                    continue;
                }
                let name = clip(l.title.trim(), store::MAX_LIST_NAME_CHARS);
                out.push(Listed { key: key_of(&l.id), remote: l.id, name: if name.is_empty() { "Tasks".into() } else { name }, color: None, can_write: true });
            }
            page = p.next;
            if page.is_none() || out.len() >= MAX_LISTS {
                break;
            }
        }
        out.truncate(MAX_LISTS);
        Ok(out)
    }

    async fn tasks_of(&self, token: &str, list: &str) -> Result<Got<Vec<GTask>>, TaskError> {
        let mut out = Vec::new();
        let mut page: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let mut req = self
                .g
                .http()
                .get(format!("{}/lists/{}/tasks", self.api, enc(list)))
                .bearer_auth(token)
                .query(&[("maxResults", "100"), ("showCompleted", "true"), ("showHidden", "true")]);
            if let Some(p) = &page {
                req = req.query(&[("pageToken", p)]);
            }
            match self.send(req, "Google tasks").await? {
                Got::Gone => return Ok(Got::Gone),
                Got::Ok(v) => {
                    let p: Page<GTask> = serde_json::from_value(v.unwrap_or(json!({}))).map_err(|e| TaskError::Google(format!("Google tasks: {e}")))?;
                    out.extend(p.items.into_iter().filter(|t| t.deleted != Some(true)));
                    if out.len() as i64 > store::MAX_TASKS_PER_LIST {
                        return Err(TaskError::Limit);
                    }
                    page = p.next;
                }
            }
            if page.is_none() {
                break;
            }
        }
        Ok(Got::Ok(out))
    }

    /// Sync an account's lists and tasks (when its Tasks switch is on).
    pub async fn sync_account(&self, pool: &db::pool::DbPoolManager, user: &str, account: i64) -> Result<(), String> {
        let state = db::pool::with_user_db(pool, user, move |c| {
            c.query_row("SELECT tasks, scopes FROM google_accounts WHERE id = ?1", [account], |r| Ok((r.get::<_, i64>(0)? != 0, r.get::<_, Option<String>>(1)?)))
                .optional()
                .map_err(store::sql)
        })
        .await?;
        let Some((true, scopes)) = state else { return Ok(()) };
        if !has_tasks_scope(scopes.as_deref()) {
            return db::pool::with_user_db(pool, user, move |c| set_status(c, account, "needs_scope", None, None)).await;
        }
        let result = self.sync_lists(pool, user, account).await;
        let now = chrono::Utc::now().timestamp();
        let (status, error, ok_at) = match &result {
            Ok(()) => ("ok", None, Some(now)),
            Err(TaskError::NeedsScope) => ("needs_scope", None, None),
            Err(e) => ("error", Some(e.to_string()), None),
        };
        db::pool::with_user_db(pool, user, move |c| set_status(c, account, status, error.as_deref(), ok_at)).await?;
        result.map_err(|e| e.to_string())
    }

    async fn sync_lists(&self, pool: &db::pool::DbPoolManager, user: &str, account: i64) -> Result<(), TaskError> {
        let token = self.token(pool, user, account).await?;
        let listed = self.lists(&token).await?;
        db::pool::with_user_db(pool, user, move |c| {
            let email = email_of(c, account)?;
            let tx = store::write_tx(c)?;
            store::apply_listing(&tx, "google", account, &email, &listed, key_of)?;
            tx.commit().map_err(store::sql)
        })
        .await
        .map_err(TaskError::Internal)?;
        let lists = db::pool::with_user_db(pool, user, move |c| store::synced_lists(c, "google", account)).await.map_err(TaskError::Internal)?;
        for l in lists.into_iter().filter(|l| l.enabled) {
            let tasks = match self.tasks_of(&token, &l.remote).await? {
                Got::Ok(t) => t,
                Got::Gone => {
                    let list_id = l.id;
                    db::pool::with_user_db(pool, user, move |c| {
                        let email = email_of(c, account)?;
                        store::list_gone(c, list_id, &email)
                    })
                    .await
                    .map_err(TaskError::Internal)?;
                    continue;
                }
            };
            self.store_list(pool, user, account, l.id, tasks).await?;
        }
        Ok(())
    }

    /// Store a complete listing of a list's tasks: changed ones (by etag)
    /// read first, then stored in one transaction; tasks no longer listed go.
    async fn store_list(&self, pool: &db::pool::DbPoolManager, user: &str, account: i64, list_id: i64, tasks: Vec<GTask>) -> Result<(), TaskError> {
        let (known, mails) = db::pool::with_user_db(pool, user, move |c| Ok((store::etags(c, list_id)?, stored_mails(c, list_id)?))).await.map_err(TaskError::Internal)?;
        let keep: std::collections::HashSet<String> = tasks.iter().map(|t| t.id.clone()).collect();
        let changed: Vec<GTask> = tasks.into_iter().filter(|t| t.etag.is_none() || known.get(&t.id) != Some(&t.etag)).collect();
        let read = tokio::task::spawn_blocking(move || {
            changed
                .into_iter()
                .filter_map(|t| {
                    let mail = mails.get(&t.id).cloned();
                    to_todo(&t, mail).ok().map(|(raw, todo)| (t, raw, todo))
                })
                .collect::<Vec<_>>()
        })
        .await
        .map_err(|e| TaskError::Internal(e.to_string()))?;
        db::pool::with_user_db(pool, user, move |c| {
            let tx = store::write_tx(c)?;
            let _by = super::hooks::acting(if super::hooks::first_sync(&tx, list_id)? { super::hooks::Actor::Quiet } else { super::hooks::Actor::Sync });
            for href in store::etags(&tx, list_id)?.into_keys().filter(|h| !keep.contains(h)) {
                store::remove_by_href(&tx, list_id, &href)?;
            }
            for (t, raw, todo) in &read {
                let at = RemoteRef { href: Some(t.id.clone()), url_path: None, etag: t.etag.clone() };
                store::put_remote(&tx, list_id, &at, raw, todo, t.position.as_deref().unwrap_or(""))?;
            }
            store::check_limits(&tx, list_id, "google", Some(account))?;
            tx.commit().map_err(store::sql)
        })
        .await
        .map_err(|e| if e == crate::calendar::http::codes::TOO_MANY_EVENTS || e == crate::calendar::http::codes::TOO_LARGE { TaskError::Limit } else { TaskError::Internal(e) })
    }

    /// Turn Tasks on for an account (`Ok(true)`: the grant lacks the Tasks
    /// scope; the switch is on and waits for the user's approval) or off.
    pub async fn set_enabled(&self, pool: &db::pool::DbPoolManager, user: &str, account: i64, on: bool, keep: bool) -> Result<bool, TaskError> {
        let scopes = db::pool::with_user_db(pool, user, move |c| {
            c.query_row("SELECT scopes FROM google_accounts WHERE id = ?1", [account], |r| r.get::<_, Option<String>>(0)).optional().map_err(store::sql)
        })
        .await
        .map_err(TaskError::Internal)?
        .ok_or(TaskError::NotFound)?;
        if !on {
            db::pool::with_user_db(pool, user, move |c| release(c, account, keep)).await.map_err(TaskError::Internal)?;
            return Ok(false);
        }
        let needs = !has_tasks_scope(scopes.as_deref());
        let status = if needs { "needs_scope" } else { "pending" };
        db::pool::with_user_db(pool, user, move |c| {
            c.execute("UPDATE google_accounts SET tasks = 1, task_status = ?2, task_error = NULL WHERE id = ?1", params![account, status]).map_err(store::sql)?;
            Ok(())
        })
        .await
        .map_err(TaskError::Internal)?;
        if !needs {
            let _ = self.sync_account(pool, user, account).await;
        }
        Ok(needs)
    }

    // -----------------------------------------------------------------------
    // Writes
    // -----------------------------------------------------------------------

    /// Create a task (fields from `todo`) in a list. Returns where it is,
    /// the object kept and what was read from it.
    pub async fn create(&self, pool: &db::pool::DbPoolManager, user: &str, account: i64, list: &str, todo: &Todo) -> Result<(RemoteRef, String, Todo, String), TaskError> {
        let patch = Patch {
            title: Some(todo.title.clone()),
            notes: Some(todo.notes.clone()),
            due: Some(todo.due.as_ref().map(|d| DueInput { value: d.value.clone(), all_day: true, zone: None })),
            completed: Some(todo.completed),
            ..Patch::default()
        };
        let body = google_body(&patch)?;
        let token = self.token(pool, user, account).await?;
        let mut req = self.g.http().post(format!("{}/lists/{}/tasks", self.api, enc(list))).bearer_auth(&token).json(&body);
        if let Some(p) = &todo.parent_uid {
            req = req.query(&[("parent", p)]);
        }
        let Got::Ok(Some(v)) = self.send(req, "Google task create").await? else { return Err(TaskError::Gone) };
        let t: GTask = serde_json::from_value(v).map_err(|e| TaskError::Google(e.to_string()))?;
        let (raw, read) = to_todo(&t, todo.mail.clone())?;
        Ok((RemoteRef { href: Some(t.id.clone()), url_path: None, etag: t.etag.clone() }, raw, read, t.position.unwrap_or_default()))
    }

    async fn get(&self, token: &str, list: &str, id: &str) -> Result<Got<GTask>, TaskError> {
        let req = self.g.http().get(format!("{}/lists/{}/tasks/{}", self.api, enc(list), enc(id))).bearer_auth(token);
        match self.send(req, "Google task").await? {
            Got::Ok(Some(v)) => Ok(Got::Ok(serde_json::from_value(v).map_err(|e| TaskError::Google(e.to_string()))?)),
            _ => Ok(Got::Gone),
        }
    }

    /// Change a task at Google: read it first, three-way against the copy
    /// Rave had, then only the user's fields sent.
    pub async fn update(&self, pool: &db::pool::DbPoolManager, user: &str, s: &Stored, patch: &Patch) -> Result<(RemoteRef, String, Todo, String), TaskError> {
        let account = s.source_id.ok_or(TaskError::NotFound)?;
        let list = s.list_remote.clone().ok_or(TaskError::NotFound)?;
        let id = s.href.clone().ok_or(TaskError::NotFound)?;
        let mut body = google_body(patch)?;
        let token = self.token(pool, user, account).await?;
        let base = vtodo::parse(&s.raw, chrono_tz::UTC).ok_or(TaskError::Invalid("unreadable".into()))?;
        let mail_now = base.mail.clone();
        let Got::Ok(current) = self.get(&token, &list, &id).await? else { return Err(TaskError::Gone) };
        if current.etag.is_some() && current.etag != s.etag {
            let (fresh_raw, fresh) = to_todo(&current, mail_now.clone())?;
            if super::three_way(&base, &fresh, patch).is_none() {
                let at = RemoteRef { href: Some(id.clone()), url_path: None, etag: current.etag.clone() };
                return Err(TaskError::Conflict { fresh: Some((at, fresh_raw)) });
            }
        }
        // Appended to the notes as Google has them now.
        if let Some(add) = &patch.notes_append {
            let notes = vtodo::append_notes(current.notes.as_deref().unwrap_or(""), add);
            if notes.chars().count() > MAX_GOOGLE_NOTES {
                return Err(TaskError::Invalid(format!("Invalid {}", vtodo::NOTES_TOO_LONG)));
            }
            body["notes"] = json!(notes);
        }
        let mut t = current;
        if let Some(obj) = body.as_object_mut()
            && !obj.is_empty()
        {
            let req = self.g.http().patch(format!("{}/lists/{}/tasks/{}", self.api, enc(&list), enc(&id))).bearer_auth(&token).json(&body);
            match self.send(req, "Google task update").await? {
                Got::Ok(Some(v)) => t = serde_json::from_value(v).map_err(|e| TaskError::Google(e.to_string()))?,
                Got::Ok(None) => {}
                Got::Gone => return Err(TaskError::Gone),
            }
        }
        if let Some(parent) = &patch.parent_uid {
            let mut req = self.g.http().post(format!("{}/lists/{}/tasks/{}/move", self.api, enc(&list), enc(&id))).bearer_auth(&token);
            if let Some(p) = parent {
                req = req.query(&[("parent", p)]);
            }
            if let Got::Ok(Some(v)) = self.send(req, "Google task move").await? {
                t = serde_json::from_value(v).map_err(|e| TaskError::Google(e.to_string()))?;
            }
        }
        let mail = match &patch.mail {
            Some(m) => m.clone(),
            None => mail_now,
        };
        let (raw, read) = to_todo(&t, mail)?;
        Ok((RemoteRef { href: Some(t.id.clone()), url_path: None, etag: t.etag.clone() }, raw, read, t.position.unwrap_or_default()))
    }

    pub async fn delete(&self, pool: &db::pool::DbPoolManager, user: &str, s: &Stored) -> Result<(), TaskError> {
        let account = s.source_id.ok_or(TaskError::NotFound)?;
        let (list, id) = (s.list_remote.clone().ok_or(TaskError::NotFound)?, s.href.clone().ok_or(TaskError::NotFound)?);
        let token = self.token(pool, user, account).await?;
        let req = self.g.http().delete(format!("{}/lists/{}/tasks/{}", self.api, enc(&list), enc(&id))).bearer_auth(&token);
        self.send(req, "Google task delete").await.map(|_| ())
    }

    /// One list on (synced now) or off (kept as a list of Rave's own when `keep`).
    pub async fn set_list(&self, pool: &db::pool::DbPoolManager, user: &str, account: i64, list: i64, on: bool, keep: bool) -> Result<bool, TaskError> {
        let found = db::pool::with_user_db(pool, user, move |c| {
            if on {
                store::switch_on_list(c, "google", account, list)
            } else {
                let email = email_of(c, account)?;
                store::switch_off_list(c, "google", account, list, keep, &email)
            }
        })
        .await
        .map_err(TaskError::Internal)?;
        if found && on {
            let _ = self.sync_account(pool, user, account).await;
        }
        Ok(found)
    }
}

/// The mail links Rave keeps for a list's tasks (Google cannot carry them).
fn stored_mails(conn: &Connection, list_id: i64) -> Result<HashMap<String, vtodo::MailLink>, String> {
    let mut st = conn
        .prepare("SELECT href, mail_message_id, mail_folder, mail_uid FROM tasks WHERE list_id = ?1 AND href IS NOT NULL AND (mail_message_id IS NOT NULL OR mail_uid IS NOT NULL)")
        .map_err(store::sql)?;
    st.query_map([list_id], |r| Ok((r.get::<_, String>(0)?, vtodo::MailLink { message_id: r.get(1)?, folder: r.get(2)?, uid: r.get(3)? })))
        .map_err(store::sql)?
        .collect::<Result<_, _>>()
        .map_err(store::sql)
}

/// A path segment, percent-encoded.
fn enc(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
#[path = "google_tests.rs"]
mod tests;
