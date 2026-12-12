//! CalDAV task lists (VTODO) of a calendar & contacts account, two-way: the
//! account's Tasks switch, its lists, their sync and writes.
//!
//! - **Lists:** the calendar collections under the account's calendar home
//!   whose `supported-calendar-component-set` names VTODO (a collection that
//!   holds events and tasks, as Nextcloud's and Radicale's defaults do, is a
//!   calendar and a task list). A collection without that set is not taken
//!   as a task list. Each list has its own switch on the account's card.
//! - **Sync** runs with the account's calendars and address books, per list
//!   as calendars do (sync-collection, else ctag and etags; bodies by
//!   `calendar-multiget`). Bodies are read before the transaction that
//!   stores them with the new token; a list over its limits keeps its old
//!   copy. A refused password stops the whole account; other failures are
//!   the tasks' status.
//! - **Detaching, never dropping:** a list the server no longer lists (in a
//!   complete, non-empty listing), or that answers 404/410, is kept as a
//!   list of Rave's own ("<list> (from <account>)"). Switching Tasks or a
//!   list off, or removing the account, keeps them too unless the user asks
//!   to remove them from Rave. A server that cannot be reached removes
//!   nothing. Nothing is ever deleted on the server by detaching.
//! - **Writes:** a new task `PUT <list>/<uuid>.ics` with `If-None-Match: *`,
//!   a change [`vtodo::apply`] (only the fields the user changed) with
//!   `If-Match`. A 412 fetches the server's copy; when the server changed
//!   none of the fields the user changed, the same change is applied to it
//!   and written once more (three-way), else it is a conflict and the
//!   server's copy is stored. Deletions `DELETE` with `If-Match`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

use super::store::{self, CardList, ListTarget, Listed, RemoteRef, Stored};
use super::vtodo::{self, Patch, Todo};
use super::TaskError;
use crate::calendar::caldav::{self, Fetched, Member, Precondition, Written};
use crate::calendar::caldav_accounts::contacts::EnableError;
use crate::calendar::caldav_accounts::{calendar_key, load, CalDavAccounts, Row};
use crate::calendar::http::{codes, FetchFail};
use crate::calendar::subscriptions::now;
use crate::db;
use crate::dav::{self, bodies, AuthState, DavSession, Item, Req, NS_APPLE, NS_CALDAV, NS_DAV};

const PARSE_TIMEOUT: Duration = Duration::from_secs(30);
/// Task lists kept per account.
pub const MAX_LISTS: usize = store::MAX_LISTED;

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct TasksView {
    pub enabled: bool,
    /// pending | ok | error (null while off)
    pub status: Option<String>,
    pub error: Option<String>,
    pub error_detail: Option<String>,
    pub last_ok_at: Option<i64>,
    pub lists: Vec<CardList>,
}

pub fn view(conn: &Connection, source: i64) -> Result<TasksView, String> {
    let Some(mut v) = conn
        .query_row("SELECT tasks, task_status, task_error, task_error_detail, task_last_ok_at FROM cal_sources WHERE id = ?1", [source], |r| {
            Ok(TasksView { enabled: r.get::<_, i64>(0)? != 0, status: r.get(1)?, error: r.get(2)?, error_detail: r.get(3)?, last_ok_at: r.get(4)?, lists: Vec::new() })
        })
        .optional()
        .map_err(store::sql)?
    else {
        return Ok(TasksView::default());
    };
    v.lists = store::card_lists(conn, "caldav", source)?;
    Ok(v)
}

fn key_of(url: &str) -> String {
    calendar_key(url)
}

/// A collection of the listing as a task list, when it holds VTODOs.
fn task_list_of(item: &Item, url: url::Url) -> Option<Listed> {
    if !item.prop(NS_DAV, "resourcetype")?.has(NS_CALDAV, "calendar") {
        return None;
    }
    let set = item.prop(NS_CALDAV, "supported-calendar-component-set")?;
    if !set.comps.iter().any(|c| c == "VTODO") {
        return None;
    }
    let fallback = url.path_segments().and_then(|mut s| s.rfind(|p| !p.is_empty()).map(str::to_string)).unwrap_or_default();
    let name = item.text(NS_DAV, "displayname").map(str::to_string).unwrap_or_else(|| dav::path_key(&fallback));
    let name = crate::calendar::ics::clip_chars(name.trim(), store::MAX_LIST_NAME_CHARS);
    let color = item.text(NS_APPLE, "calendar-color").filter(|c| c.starts_with('#') && c.len() >= 7).and_then(|c| c.get(..7)).map(|c| c.to_ascii_lowercase());
    let can_write = item
        .prop(NS_DAV, "current-user-privilege-set")
        .is_some_and(|p| p.has(NS_DAV, "write") || p.has(NS_DAV, "write-content") || p.has(NS_DAV, "all"));
    Some(Listed { key: key_of(url.as_str()), remote: url.to_string(), name: if name.is_empty() { "Tasks".into() } else { name }, color, can_write })
}

/// The task lists under a calendar home (`PROPFIND Depth: 1`), with their
/// sync abilities (keyed like [`Listed::key`]).
pub async fn find_lists(session: &DavSession<'_>, home: &url::Url) -> Result<(Vec<Listed>, HashMap<String, RemoteInfo>), FetchFail> {
    let req = Req { method: "PROPFIND", url: home.clone(), depth: Some("1"), body: Some(bodies::CALENDARS), max: dav::MAX_LISTING_BYTES };
    let answer = session.send(&req).await?;
    if answer.status != 207 {
        return Err(crate::calendar::http::status_fail_of(answer.status, &answer.headers));
    }
    let ms = dav::parse_multistatus(&answer.body)?;
    let origin = dav::origin_of(home);
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut info = HashMap::new();
    for item in &ms.items {
        let Some(url) = dav::resolve(home, &item.href) else { continue };
        if dav::origin_of(&url) != origin || !seen.insert(dav::path_key(url.path())) {
            continue;
        }
        if let Some(l) = task_list_of(item, url.clone()) {
            info.insert(
                l.key.clone(),
                RemoteInfo { url, ctag: item.text(crate::dav::NS_CS, "getctag").map(str::to_string) },
            );
            out.push(l);
        }
        if out.len() >= MAX_LISTS {
            break;
        }
    }
    Ok((out, info))
}

/// What a listing says of a list's state on the server.
#[derive(Debug, Clone)]
pub struct RemoteInfo {
    pub url: url::Url,
    pub ctag: Option<String>,
}

fn record(conn: &Connection, source: i64, now: i64, fail: Option<&FetchFail>) -> Result<(), String> {
    match fail {
        None => conn.execute(
            "UPDATE cal_sources SET task_status = 'ok', task_error = NULL, task_error_detail = NULL, task_last_ok_at = ?2 WHERE id = ?1",
            params![source, now],
        ),
        Some(f) => conn.execute("UPDATE cal_sources SET task_status = 'error', task_error = ?2, task_error_detail = ?3 WHERE id = ?1", params![source, f.code, f.detail]),
    }
    .map_err(store::sql)?;
    Ok(())
}

/// The account's server not reached (no connection, no answer, a refused
/// password): the Tasks status says so too, when Tasks are on, so it does not
/// read "ok" from an earlier sync. Other failures belong to the part that
/// met them.
pub(crate) fn record_unreached(conn: &Connection, source: i64, fail: &FetchFail) -> Result<(), String> {
    if !matches!(fail.code, codes::CONNECT | codes::TIMEOUT | codes::AUTH | codes::REFUSED) {
        return Ok(());
    }
    conn.execute(
        "UPDATE cal_sources SET task_status = 'error', task_error = ?2, task_error_detail = ?3 WHERE id = ?1 AND tasks = 1",
        params![source, fail.code, fail.detail],
    )
    .map_err(store::sql)?;
    Ok(())
}

fn account_name(conn: &Connection, source: i64) -> Result<String, String> {
    conn.query_row("SELECT name FROM cal_sources WHERE id = ?1", [source], |r| r.get(0)).map_err(store::sql)
}

/// Tasks off: every list released (kept as lists of Rave's own when `keep`).
fn disable(conn: &Connection, source: i64, keep: bool) -> Result<(), String> {
    let account = account_name(conn, source)?;
    let tx = conn.unchecked_transaction().map_err(store::sql)?;
    store::release_source(&tx, "caldav", source, keep, &account)?;
    tx.execute(
        "UPDATE cal_sources SET tasks = 0, task_status = NULL, task_error = NULL, task_error_detail = NULL, task_last_ok_at = NULL WHERE id = ?1",
        [source],
    )
    .map_err(store::sql)?;
    tx.commit().map_err(store::sql)
}

fn enable(conn: &Connection, source: i64, home: &str, origins: &[String], lists: &[Listed]) -> Result<(), String> {
    let account = account_name(conn, source)?;
    let tx = conn.unchecked_transaction().map_err(store::sql)?;
    tx.execute(
        "UPDATE cal_sources SET tasks = 1, task_status = 'pending', task_error = NULL, task_error_detail = NULL,
                home_url = CASE WHEN COALESCE(home_url, '') = '' THEN ?2 ELSE home_url END, origins = ?3,
                next_sync_at = CASE WHEN status = 'needs_auth' THEN next_sync_at ELSE 0 END
         WHERE id = ?1",
        params![source, home, serde_json::to_string(origins).unwrap_or_else(|_| "[]".into())],
    )
    .map_err(store::sql)?;
    store::apply_listing(&tx, "caldav", source, &account, lists, key_of)?;
    tx.commit().map_err(store::sql)
}

/// What one list's sync brings, stored at once.
#[derive(Debug, Default)]
struct Batch {
    /// (href key, path, etag, raw, read task)
    upserts: Vec<(String, String, Option<String>, String, Todo)>,
    deletes: Vec<String>,
    keep_only: Option<HashSet<String>>,
    sync_token: Option<String>,
    ctag: Option<String>,
    skipped: usize,
}

fn store_batch(conn: &Connection, source: i64, list: i64, b: &Batch) -> Result<(), String> {
    let tx = conn.unchecked_transaction().map_err(store::sql)?;
    let _by = super::hooks::acting(if super::hooks::first_sync(&tx, list)? { super::hooks::Actor::Quiet } else { super::hooks::Actor::Sync });
    if let Some(keep) = &b.keep_only {
        for href in store::etags(&tx, list)?.into_keys().filter(|h| !keep.contains(h)) {
            store::remove_by_href(&tx, list, &href)?;
        }
    }
    for href in &b.deletes {
        store::remove_by_href(&tx, list, href)?;
    }
    for (href, path, etag, raw, todo) in &b.upserts {
        let at = RemoteRef { href: Some(href.clone()), url_path: Some(path.clone()), etag: etag.clone() };
        store::put_remote(&tx, list, &at, raw, todo, "")?;
    }
    store::check_limits(&tx, list, "caldav", Some(source))?;
    store::set_sync_state(&tx, list, b.sync_token.as_deref(), b.ctag.as_deref())?;
    tx.commit().map_err(store::sql)
}

fn user_zone(conn: &Connection) -> chrono_tz::Tz {
    vtodo::zone_or_utc(db::calendar::saved_time_zone(conn).as_deref())
}

impl CalDavAccounts {
    /// Turn an account's Tasks on (its task lists found first; nothing saved
    /// when that fails) or off (lists kept in Rave as lists of its own when
    /// `keep`, else forgotten in Rave; nothing changes on the server).
    pub async fn set_tasks(self: &Arc<Self>, user: &str, id: i64, on: bool, keep: bool) -> Result<(), EnableError> {
        let row = db::pool::with_user_db(&self.pool, user, move |c| load(c, id)).await.map_err(EnableError::Internal)?.ok_or(EnableError::NotFound)?;
        if !on {
            if !row.calendars && !row.contacts {
                return Err(EnableError::LastService);
            }
            return db::pool::with_user_db(&self.pool, user, move |c| disable(c, id, keep)).await.map_err(EnableError::Internal);
        }
        let (password, account_url) = self.credentials(user, id, &row).await?;
        let session = DavSession::new(&self.http, &row.login, &password, row.origins.clone(), AuthState::from_stored(row.auth.as_deref()));
        let fail = |f: FetchFail| f;
        let found = async {
            let (home, mut origins) = match url::Url::parse(&row.home) {
                Ok(h) => (h, row.origins.clone()),
                Err(_) => {
                    let d = caldav::discover(&self.http, account_url.as_str(), &row.login, &password).await?;
                    let mut origins = row.origins.clone();
                    origins.extend(d.origins.into_iter().filter(|o| !row.origins.contains(o)));
                    (d.home, origins)
                }
            };
            let (lists, _) = find_lists(&session, &home).await?;
            if lists.is_empty() {
                return Err(FetchFail::new(codes::NO_TASKS));
            }
            for o in session.origins() {
                if !origins.contains(&o) {
                    origins.push(o);
                }
            }
            Ok((home.to_string(), origins, lists))
        }
        .await
        .map_err(fail);
        let (home, origins, lists) = match found {
            Ok(f) => f,
            Err(f) => {
                if f.code == codes::AUTH {
                    self.failed(user, id, &row, &f).await;
                }
                return Err(EnableError::Discovery(f));
            }
        };
        db::pool::with_user_db(&self.pool, user, move |c| enable(c, id, &home, &origins, &lists)).await.map_err(EnableError::Internal)
    }

    /// One task list on (synced now) or off (kept as a list of Rave's own
    /// when `keep`). Returns whether the account has that list.
    pub async fn set_task_list(&self, user: &str, id: i64, list: i64, on: bool, keep: bool) -> Result<bool, String> {
        db::pool::with_user_db(&self.pool, user, move |c| {
            if on {
                let found = store::switch_on_list(c, "caldav", id, list)?;
                if found {
                    c.execute("UPDATE cal_sources SET next_sync_at = CASE WHEN status = 'needs_auth' THEN next_sync_at ELSE 0 END WHERE id = ?1", [id])
                        .map_err(store::sql)?;
                }
                Ok(found)
            } else {
                let account = account_name(c, id)?;
                store::switch_off_list(c, "caldav", id, list, keep, &account)
            }
        })
        .await
    }

    /// Sync the account's task lists (in an account's sync). A refused
    /// password is the account's failure; anything else is the tasks' status.
    pub(crate) async fn sync_tasks(&self, user: &str, id: i64, row: &Row, session: &DavSession<'_>, home: &url::Url) -> Result<(), FetchFail> {
        // Lists kept on the account, switched off, for want of room to
        // detach them: said on the card, the other lists synced as usual.
        let result = self.sync_task_lists(user, id, session, home).await.and_then(|kept_off| match kept_off {
            0 => Ok(()),
            n => Err(FetchFail::new(codes::TOO_MANY_LISTS).detail(n.to_string())),
        });
        let now = now();
        let fail = result.as_ref().err().cloned();
        let _ = db::pool::with_user_db(&self.pool, user, move |c| record(c, id, now, fail.as_ref())).await;
        match result {
            Err(f) if f.code == codes::AUTH || (!row.calendars && !row.contacts && f.code != codes::TOO_MANY_LISTS) => Err(f),
            _ => Ok(()),
        }
    }

    /// Returns how many lists gone from the server stayed on the account,
    /// switched off (no room to keep them as lists of Rave's own).
    async fn sync_task_lists(&self, user: &str, id: i64, session: &DavSession<'_>, home: &url::Url) -> Result<usize, FetchFail> {
        let internal = |e: String| FetchFail::new(codes::HTTP_STATUS).detail(e);
        let (listed, info) = find_lists(session, home).await?;
        let stored = db::pool::with_user_db(&self.pool, user, move |c| store::synced_lists(c, "caldav", id)).await.map_err(internal)?;
        let mut kept_off = 0;
        // An empty listing while lists are known: taken as a glitch, nothing detached.
        if !(listed.is_empty() && !stored.is_empty()) {
            kept_off = db::pool::with_user_db(&self.pool, user, move |c| {
                let account = account_name(c, id)?;
                let tx = c.unchecked_transaction().map_err(store::sql)?;
                let applied = store::apply_listing(&tx, "caldav", id, &account, &listed, key_of)?;
                tx.commit().map_err(store::sql)?;
                Ok(applied.kept_off)
            })
            .await
            .map_err(internal)?;
        }
        let lists = db::pool::with_user_db(&self.pool, user, move |c| store::synced_lists(c, "caldav", id)).await.map_err(internal)?;
        for l in lists.into_iter().filter(|l| l.enabled) {
            let Some(remote) = info.get(&key_of(&l.remote)) else { continue };
            let batch = match self.sync_task_list(user, session, &l, remote).await {
                Ok(b) => b,
                // Gone for good on the server: kept as a list of Rave's own.
                Err(f) if f.code == codes::NOT_FOUND => {
                    let list_id = l.id;
                    let kept = db::pool::with_user_db(&self.pool, user, move |c| {
                        let account = account_name(c, id)?;
                        store::list_gone_kept(c, list_id, &account)
                    })
                    .await
                    .map_err(internal)?;
                    kept_off += kept as usize;
                    continue;
                }
                Err(f) => return Err(f),
            };
            let list_id = l.id;
            db::pool::with_user_db(&self.pool, user, move |c| store_batch(c, id, list_id, &batch)).await.map_err(|e| match e.as_str() {
                codes::TOO_MANY_EVENTS => FetchFail::new(codes::TOO_MANY_EVENTS),
                codes::TOO_LARGE => FetchFail::new(codes::TOO_LARGE).detail("account"),
                _ => internal(e),
            })?;
        }
        Ok(kept_off)
    }

    /// What changed in one list, fetched and read (not stored yet).
    async fn sync_task_list(&self, user: &str, session: &DavSession<'_>, list: &store::SyncedList, remote: &RemoteInfo) -> Result<Batch, FetchFail> {
        let internal = |e: String| FetchFail::new(codes::HTTP_STATUS).detail(e);
        let list_id = list.id;
        let (known, zone) =
            db::pool::with_user_db(&self.pool, user, move |c| Ok((store::etags(c, list_id)?, user_zone(c)))).await.map_err(internal)?;
        let mut batch = Batch { sync_token: None, ctag: remote.ctag.clone(), ..Batch::default() };
        let changed = |m: &Member| m.etag.is_none() || known.get(&m.key) != Some(&m.etag);
        // Unchanged since the last sync (same ctag): nothing to fetch.
        if remote.ctag.is_some() && remote.ctag == list.ctag {
            return Ok(batch);
        }
        // The tasks only (a collection may hold events too): calendar-query
        // for VTODOs and their etags, every member when the server has no
        // calendar-query.
        let members = match todo_etags(session, &remote.url).await {
            Ok(m) => m,
            Err(f) if f.code == codes::NOT_FOUND => return Err(f),
            Err(f) if matches!(f.code, codes::HTTP_STATUS | codes::DENIED | codes::BAD_RESPONSE) => caldav::list_etags(session, &remote.url).await?,
            Err(f) => return Err(f),
        };
        batch.keep_only = Some(members.iter().map(|m| m.key.clone()).collect());
        let wanted: Vec<Member> = members.into_iter().filter(changed).collect();
        if wanted.len() as i64 > store::MAX_TASKS_PER_LIST {
            return Err(FetchFail::new(codes::TOO_MANY_EVENTS));
        }
        let fetched = if wanted.is_empty() { Vec::new() } else { caldav::multiget(session, &remote.url, &wanted, crate::dav::collection::fetch_budget(store::MAX_SOURCE_BYTES)).await? };
        let paths: HashMap<&str, String> = wanted.iter().map(|m| (m.key.as_str(), m.url.path().to_string())).collect();
        let mut bodies = Vec::new();
        for (key, got) in fetched {
            match got {
                Fetched::Object { etag, data } => bodies.push((key.clone(), paths.get(key.as_str()).cloned().unwrap_or_default(), etag, data)),
                Fetched::Gone => batch.deletes.push(key),
                Fetched::Skipped => batch.skipped += 1,
            }
        }
        // Read before anything is stored, off the async threads, with a deadline.
        let parse = tokio::task::spawn_blocking(move || {
            bodies.into_iter().map(|(k, path, etag, raw)| {
                let t = vtodo::parse(&raw, zone);
                (k, path, etag, raw, t)
            }).collect::<Vec<_>>()
        });
        let read = match tokio::time::timeout(PARSE_TIMEOUT, parse).await {
            Ok(Ok(r)) => r,
            _ => return Err(FetchFail::new(codes::NOT_CALENDAR).detail("unreadable")),
        };
        for (k, path, etag, raw, t) in read {
            match t {
                Some(t) => batch.upserts.push((k, path, etag, raw, t)),
                // Not a task (an event in a mixed collection, or unreadable): left out.
                None => {
                    batch.deletes.push(k);
                }
            }
        }
        Ok(batch)
    }

    // -----------------------------------------------------------------------
    // Writes
    // -----------------------------------------------------------------------

    async fn task_session(&self, user: &str, source: i64) -> Result<(Row, String), TaskError> {
        self.edit_session(user, source).await.map_err(TaskError::from)
    }

    async fn noted<T>(&self, user: &str, source: i64, row: &Row, r: Result<T, TaskError>) -> Result<T, TaskError> {
        if let Err(TaskError::Server(f)) = &r
            && f.code == codes::AUTH
        {
            self.failed(user, source, row, f).await;
        }
        r
    }

    /// Write a new task object into a list. Returns where it is and the copy stored.
    pub async fn put_new_task(&self, user: &str, list: &ListTarget, raw: &str) -> Result<(RemoteRef, String), TaskError> {
        let source = list.source_id.ok_or(TaskError::NotFound)?;
        let (row, password) = self.task_session(user, source).await?;
        let session = DavSession::new(&self.http, &row.login, &password, row.origins.clone(), AuthState::from_stored(row.auth.as_deref()));
        let base = url::Url::parse(list.remote.as_deref().unwrap_or_default()).map_err(|_| TaskError::NotFound)?;
        let url = object_url(&base, &format!("{}.ics", uuid::Uuid::new_v4()))?;
        let r = async {
            match caldav::put(&session, &url, raw, Precondition::Create).await? {
                Written::Done { etag } => self.after_write(&session, &url, etag, raw).await,
                Written::Conflict | Written::Gone => Err(TaskError::Conflict { fresh: None }),
            }
        }
        .await;
        self.noted(user, source, &row, r).await
    }

    /// The copy stored after a write: the body sent when the server gave an
    /// etag for it, else the server's copy.
    async fn after_write(&self, session: &DavSession<'_>, url: &url::Url, etag: Option<String>, body: &str) -> Result<(RemoteRef, String), TaskError> {
        let at = |etag| RemoteRef { href: Some(dav::path_key(url.path())), url_path: Some(url.path().to_string()), etag };
        match etag {
            Some(e) => Ok((at(Some(e)), body.to_string())),
            None => match caldav::get(session, url).await? {
                Fetched::Object { etag, data } => Ok((at(etag), data)),
                _ => Ok((at(None), body.to_string())),
            },
        }
    }

    /// Change a task on the server (three-way on a 412). Returns where it is and the copy stored.
    pub async fn update_task(&self, user: &str, s: &Stored, patch: &Patch, zone: chrono_tz::Tz) -> Result<(RemoteRef, String), TaskError> {
        let source = s.source_id.ok_or(TaskError::NotFound)?;
        let (row, password) = self.task_session(user, source).await?;
        let session = DavSession::new(&self.http, &row.login, &password, row.origins.clone(), AuthState::from_stored(row.auth.as_deref()));
        let url = stored_url(s)?;
        let r = async {
            let base = vtodo::parse(&s.raw, zone).ok_or(TaskError::Invalid("unreadable".into()))?;
            let mut patch = patch.clone();
            let (mut raw, mut etag) = (s.raw.clone(), s.etag.clone());
            for attempt in 0..2 {
                if etag.is_none() {
                    match caldav::get(&session, &url).await? {
                        Fetched::Object { etag: e, data } => {
                            raw = data;
                            etag = e;
                        }
                        _ => return Err(TaskError::Gone),
                    }
                }
                let Some(current) = etag.clone() else { return Err(TaskError::Server(FetchFail::new(codes::BAD_RESPONSE).detail("no etag"))) };
                let body = vtodo::apply(&raw, &patch, chrono::Utc::now()).map_err(TaskError::from)?;
                match caldav::put(&session, &url, &body, Precondition::Match(&current)).await? {
                    Written::Done { etag } => return self.after_write(&session, &url, etag, &body).await,
                    Written::Gone => return Err(TaskError::Gone),
                    Written::Conflict => {
                        let (fresh_raw, fresh_etag) = match caldav::get(&session, &url).await? {
                            Fetched::Object { etag, data } => (data, etag),
                            Fetched::Gone => return Err(TaskError::Gone),
                            Fetched::Skipped => return Err(TaskError::Server(FetchFail::new(codes::TOO_LARGE))),
                        };
                        let at = RemoteRef { href: Some(dav::path_key(url.path())), url_path: Some(url.path().to_string()), etag: fresh_etag.clone() };
                        let fresh = vtodo::parse(&fresh_raw, zone);
                        let merged = fresh.as_ref().and_then(|f| super::three_way(&base, f, &patch));
                        match merged {
                            Some(p) if attempt == 0 => {
                                patch = p;
                                raw = fresh_raw;
                                etag = fresh_etag;
                            }
                            _ => return Err(TaskError::Conflict { fresh: Some((at, fresh_raw)) }),
                        }
                    }
                }
            }
            Err(TaskError::Conflict { fresh: None })
        }
        .await;
        self.noted(user, source, &row, r).await
    }

    /// Delete a task on the server (If-Match; a 412 fetches the copy and tries once more).
    pub async fn delete_task(&self, user: &str, s: &Stored) -> Result<(), TaskError> {
        let source = s.source_id.ok_or(TaskError::NotFound)?;
        let (row, password) = self.task_session(user, source).await?;
        let session = DavSession::new(&self.http, &row.login, &password, row.origins.clone(), AuthState::from_stored(row.auth.as_deref()));
        let url = stored_url(s)?;
        let r = async {
            let mut current = s.etag.clone();
            for attempt in 0..2 {
                if current.is_none() {
                    match caldav::get(&session, &url).await? {
                        Fetched::Object { etag, .. } => current = etag,
                        _ => return Ok(()),
                    }
                }
                let Some(e) = current.clone() else { return Err(TaskError::Server(FetchFail::new(codes::BAD_RESPONSE).detail("no etag"))) };
                match caldav::delete(&session, &url, &e).await? {
                    Written::Done { .. } | Written::Gone => return Ok(()),
                    Written::Conflict if attempt == 0 => current = None,
                    Written::Conflict => return Err(TaskError::Conflict { fresh: None }),
                }
            }
            Err(TaskError::Conflict { fresh: None })
        }
        .await;
        self.noted(user, source, &row, r).await
    }
}

/// The VTODO members of a collection and their etags (`REPORT calendar-query`).
async fn todo_etags(session: &DavSession<'_>, cal: &url::Url) -> Result<Vec<Member>, FetchFail> {
    const BODY: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<c:calendar-query xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:caldav"><d:prop><d:getetag/></d:prop><c:filter><c:comp-filter name="VCALENDAR"><c:comp-filter name="VTODO"/></c:comp-filter></c:filter></c:calendar-query>"#;
    let req = Req { method: "REPORT", url: cal.clone(), depth: Some("1"), body: Some(BODY), max: dav::MAX_LISTING_BYTES };
    let answer = session.send(&req).await?;
    if answer.status != 207 {
        return Err(crate::calendar::http::status_fail_of(answer.status, &answer.headers));
    }
    let ms = dav::parse_multistatus(&answer.body)?;
    Ok(crate::dav::collection::members(cal, &ms).0)
}

fn stored_url(s: &Stored) -> Result<url::Url, TaskError> {
    let mut url = url::Url::parse(s.list_remote.as_deref().unwrap_or_default()).map_err(|_| TaskError::NotFound)?;
    url.set_path(s.url_path.as_deref().ok_or(TaskError::NotFound)?);
    url.set_query(None);
    Ok(url)
}

/// `<list>/<name>` (the list URL ends in a slash or gets one).
fn object_url(list: &url::Url, name: &str) -> Result<url::Url, TaskError> {
    let mut base = list.clone();
    if !base.path().ends_with('/') {
        let p = format!("{}/", base.path());
        base.set_path(&p);
    }
    base.join(name).map_err(|_| TaskError::Invalid("Bad task list URL".into()))
}

#[cfg(test)]
#[path = "caldav_tests.rs"]
mod tests;
