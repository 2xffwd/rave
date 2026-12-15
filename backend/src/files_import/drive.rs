//! Google Drive into Files, through the Drive API v3 with the Google
//! account's OAuth grant (`crate::calendar::google`).
//!
//! - **Scope:** `https://www.googleapis.com/auth/drive.readonly`, asked for
//!   incrementally as Tasks and Contacts are
//!   (`/api/calendar/google/connect?drive=1`). Nothing changes at Google.
//! - **Listing first:** `files.list` (`trashed = false`, 1000 a page, only the
//!   fields used) into the ledger, the page token saved after every page so
//!   a restart goes on there. Then which items are in My Drive: those whose
//!   parents lead to My Drive's top (`files/root`); the rest is *Shared with
//!   me* (no parent the user can see), brought only when chosen, into a
//!   folder of its own. Shared drives are not listed.
//! - **The tree:** folders are made first, each under its first parent (a
//!   file Google keeps in several folders lands in the first), two Drive
//!   folders of one name side by side stay two. Then the files, in the order
//!   they were listed: ordinary files downloaded (`alt=media`), Google Docs,
//!   Sheets, Slides and Drawings exported as docx, xlsx, pptx and png
//!   (Google exports at most 10 MB: larger ones are skipped with that
//!   reason), shortcuts, forms, sites, maps and other Google types skipped
//!   and listed. A file over `FILES_MAX_UPLOAD_MB` is skipped before it is
//!   downloaded when Drive gives its size.
//! - **Run again:** the Drive is listed again; what is new is brought, what
//!   changed (modifiedTime or md5Checksum) becomes a new version of its file
//!   only when that is unchanged here since the import (its current version
//!   is still the imported one), else it is skipped with a note.
//! - **Limits:** 429 and 403 `userRateLimitExceeded`/`rateLimitExceeded` back
//!   off from a minute (Retry-After when Google gives it), daily limits from
//!   an hour; 5xx and connection failures from a minute. An API that is not
//!   enabled in the Cloud project of the server's OAuth client, a grant
//!   without the scope and a sign-in that no longer works stop the job with
//!   that error.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};

use axum::body::Bytes;
use futures::Stream;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Deserialize;

use super::db::{self, item, phase, Item, Listed, Settle};
use super::{codes, dbq, Env, Fail, FailKind, Outcome, RunState, Sink, Wrote};
use crate::calendar::google::api_error;
use crate::files::db::{self as fdb, FilesError, OnExisting};

pub const API: &str = "https://www.googleapis.com/drive/v3";
/// The Drive API in the Cloud console (enabling it).
pub const DRIVE_SERVICE: &str = "drive.googleapis.com";
pub use crate::calendar::google::DRIVE_SCOPE;

const PAGE_SIZE: u32 = 1000;
const LIST_FIELDS: &str = "nextPageToken,files(id,name,mimeType,parents,size,md5Checksum,modifiedTime)";
/// Files settled per batch read from the ledger.
const BATCH: u32 = 50;
/// Tries of one file (failures that are not Google's limits) before it is
/// recorded as failed.
pub const MAX_TRIES: i64 = 5;
/// Levels of folders followed up to My Drive (a cycle stops there).
const MAX_LEVELS: usize = 200;

pub fn has_drive_scope(scopes: Option<&str>) -> bool {
    scopes.is_some_and(|s| s.split_whitespace().any(|x| x == DRIVE_SCOPE))
}

const FOLDER_MIME: &str = "application/vnd.google-apps.folder";

/// What becomes of a file of this type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plan {
    Download,
    /// Exported as this type, with this extension added to the name.
    Export { mime: &'static str, ext: &'static str },
    /// Not brought (the reason's code).
    Skip(&'static str),
}

pub fn plan(mime: &str) -> Plan {
    match mime {
        "application/vnd.google-apps.document" => {
            Plan::Export { mime: "application/vnd.openxmlformats-officedocument.wordprocessingml.document", ext: "docx" }
        }
        "application/vnd.google-apps.spreadsheet" => Plan::Export { mime: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet", ext: "xlsx" },
        "application/vnd.google-apps.presentation" => {
            Plan::Export { mime: "application/vnd.openxmlformats-officedocument.presentationml.presentation", ext: "pptx" }
        }
        "application/vnd.google-apps.drawing" => Plan::Export { mime: "image/png", ext: "png" },
        "application/vnd.google-apps.shortcut" => Plan::Skip("shortcut"),
        "application/vnd.google-apps.form" => Plan::Skip("form"),
        "application/vnd.google-apps.site" => Plan::Skip("site"),
        "application/vnd.google-apps.map" => Plan::Skip("map"),
        m if m.starts_with("application/vnd.google-apps.") => Plan::Skip("unsupported"),
        _ => Plan::Download,
    }
}

/// The name in Files: an exported file gets its extension.
pub fn local_name(name: &str, plan: Plan) -> String {
    match plan {
        Plan::Export { ext, .. } if !name.to_lowercase().ends_with(&format!(".{ext}")) => format!("{name}.{ext}"),
        _ => name.to_string(),
    }
}

// ---------------------------------------------------------------------------
// Google's answers
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DriveFile {
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    mime_type: String,
    #[serde(default)]
    parents: Vec<String>,
    /// A decimal string.
    size: Option<String>,
    md5_checksum: Option<String>,
    modified_time: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileList {
    #[serde(default)]
    files: Vec<DriveFile>,
    next_page_token: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RootId {
    id: String,
}

fn listed(f: DriveFile) -> Listed {
    let modified_at = f.modified_time.as_deref().and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()).map(|t| t.timestamp());
    let name: String = f.name.chars().take(1000).collect();
    Listed {
        kind: if f.mime_type == FOLDER_MIME { db::FOLDER } else { db::FILE },
        item_id: f.id,
        name: if name.trim().is_empty() { "Untitled".into() } else { name },
        parent_item: f.parents.into_iter().next(),
        size: f.size.and_then(|s| s.parse().ok()),
        md5: f.md5_checksum,
        modified: f.modified_time,
        modified_at,
        mime: f.mime_type.chars().take(200).collect(),
    }
}

/// What a refused call means.
#[derive(Debug, Clone, PartialEq)]
pub enum Refused {
    /// The job cannot go on now (a limit, a fatal error, a failure).
    Fail(Fail),
    /// This file is not brought (the reason's code).
    Skip(&'static str),
    /// This file is no longer there.
    Gone,
    /// This file failed (why).
    Item(String),
}

/// Read Google's refusal of a call (`status`, `body`, Retry-After).
pub fn classify(status: u16, body: &str, retry_after: Option<i64>) -> Refused {
    let e = api_error::parse(body);
    let reason = e.reason.as_str();
    if status == 429 || matches!(reason, "userRateLimitExceeded" | "rateLimitExceeded" | "RATE_LIMIT_EXCEEDED" | "backendError" if status == 403) {
        return Refused::Fail(Fail { code: codes::RATE_LIMITED, message: "Google limits the requests for now".into(), kind: FailKind::RateLimited { retry_after, daily: false } });
    }
    if status == 403 && matches!(reason, "dailyLimitExceeded" | "quotaExceeded" | "downloadQuotaExceeded" | "dailyLimitExceededUnreg") {
        return Refused::Fail(Fail { code: codes::RATE_LIMITED, message: "Google's daily limit is reached".into(), kind: FailKind::RateLimited { retry_after, daily: true } });
    }
    if status == 401 {
        return Refused::Fail(Fail::fatal(codes::SIGN_IN, "Google no longer accepts the sign-in; connect the account again"));
    }
    if status == 403 {
        match e.refusal(DRIVE_SERVICE) {
            api_error::Refusal::ApiDisabled { url } => {
                e.log(status, "Google Drive");
                return Refused::Fail(Fail::fatal(codes::API_DISABLED, api_error::disabled_message("Google Drive API", &url)));
            }
            api_error::Refusal::NeedsScope => return Refused::Fail(Fail::fatal(codes::NEEDS_SCOPE, "Google has not granted access to Drive")),
            api_error::Refusal::Other => {}
        }
        if reason == "exportSizeLimitExceeded" {
            return Refused::Skip("export_too_large");
        }
        if matches!(reason, "cannotDownloadFile" | "cannotDownloadAbusiveFile" | "fileNotDownloadable" | "cannotExportFile" | "forbidden" | "insufficientFilePermissions") {
            return Refused::Skip("cannot_download");
        }
    }
    if status == 404 {
        return Refused::Gone;
    }
    if status >= 500 {
        return Refused::Fail(Fail::transient(format!("Google answered {status}")));
    }
    e.log(status, "Google Drive");
    Refused::Item(format!("Google refused ({status}{}{})", if reason.is_empty() { "" } else { ", " }, reason))
}

// ---------------------------------------------------------------------------
// Calls
// ---------------------------------------------------------------------------

/// The Drive API with one account's tokens.
struct Api<'a> {
    env: &'a Env,
    user: &'a str,
    account: i64,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 200 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

impl Api<'_> {
    async fn token(&self) -> Result<String, Fail> {
        let g = self.env.google.as_ref().ok_or_else(|| Fail::fatal(codes::NO_GOOGLE, "Google accounts are not set up on this server"))?;
        g.access_token(&self.env.pools, self.user, self.account).await.map_err(|e| {
            if e.contains("refused") || e.contains("unreadable") || e.contains("no rows") {
                Fail::fatal(codes::SIGN_IN, "Google no longer accepts the sign-in; connect the account again")
            } else {
                Fail::transient(e)
            }
        })
    }

    /// GET a URL; a refusal is read with [`classify`].
    async fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Result<reqwest::Response, Refused>, Fail> {
        let token = self.token().await?;
        let resp = self
            .env
            .http
            .get(format!("{}{path}", self.env.drive_api))
            .bearer_auth(token)
            .query(query)
            .send()
            .await
            .map_err(|e| Fail::transient(format!("Google Drive: {}", e.without_url())))?;
        let status = resp.status().as_u16();
        if resp.status().is_success() {
            return Ok(Ok(resp));
        }
        let retry_after = resp.headers().get("retry-after").and_then(|v| v.to_str().ok()).and_then(|v| v.trim().parse::<i64>().ok());
        let body = resp.text().await.unwrap_or_default();
        Ok(Err(classify(status, &body, retry_after)))
    }

    /// GET and read JSON. A refusal that is no limit or failure (Google
    /// answered 400 or 404 to a call that has no file of its own) will not
    /// pass by waiting: the job stops with it instead of retrying for ever
    /// and blocking every other import.
    async fn json<T: serde::de::DeserializeOwned>(&self, path: &str, query: &[(&str, &str)]) -> Result<T, Fail> {
        match self.json_or_refused(path, query).await? {
            Ok(t) => Ok(t),
            Err(other) => Err(Fail::fatal(codes::FAILED, format!("Google Drive refused the listing: {other:?}"))),
        }
    }

    async fn json_or_refused<T: serde::de::DeserializeOwned>(&self, path: &str, query: &[(&str, &str)]) -> Result<Result<T, Refused>, Fail> {
        match self.get(path, query).await? {
            Ok(resp) => resp.json::<T>().await.map(Ok).map_err(|e| Fail::transient(format!("Google Drive's answer: {}", e.without_url()))),
            Err(Refused::Fail(f)) => Err(f),
            Err(other) => Ok(Err(other)),
        }
    }

    async fn root(&self) -> Result<String, Fail> {
        Ok(self.json::<RootId>("/files/root", &[("fields", "id")]).await?.id)
    }

    /// One page of the listing; `None` when Google refused `page_token`
    /// (page tokens do not last: a listing interrupted for long must start
    /// over).
    async fn list(&self, page_token: Option<&str>) -> Result<Option<FileList>, Fail> {
        let size = PAGE_SIZE.to_string();
        let mut q = vec![("q", "trashed = false"), ("fields", LIST_FIELDS), ("pageSize", size.as_str()), ("spaces", "drive")];
        let Some(t) = page_token else { return self.json("/files", &q).await.map(Some) };
        q.push(("pageToken", t));
        match self.json_or_refused("/files", &q).await? {
            Ok(page) => Ok(Some(page)),
            Err(refused) => {
                tracing::info!(refused = ?refused, "Files import: Google refused the saved page token; listing the Drive again from the top");
                Ok(None)
            }
        }
    }

    /// The bytes of a file: downloaded, or exported.
    async fn content(&self, id: &str, plan: Plan) -> Result<Result<reqwest::Response, Refused>, Fail> {
        match plan {
            Plan::Export { mime, .. } => self.get(&format!("/files/{id}/export"), &[("mimeType", mime)]).await,
            _ => self.get(&format!("/files/{id}"), &[("alt", "media")]).await,
        }
    }
}

/// A response body as a stream of chunks.
fn body(resp: reqwest::Response) -> impl Stream<Item = Result<Bytes, reqwest::Error>> + Unpin {
    Box::pin(futures::stream::unfold(Some(resp), |r| async move {
        let mut r = r?;
        match r.chunk().await {
            Ok(Some(b)) => Some((Ok(b), Some(r))),
            Ok(None) => None,
            Err(e) => Some((Err(e), None)),
        }
    }))
}

// ---------------------------------------------------------------------------
// The run
// ---------------------------------------------------------------------------

/// The connected Google account of the job's address now (its id may have
/// changed by a reconnect) and whether its grant holds the scope (`None`:
/// not known, the API answers).
fn account_now(c: &Connection, email: &str) -> Result<Option<(i64, Option<bool>)>, String> {
    c.query_row("SELECT id, scopes FROM google_accounts WHERE lower(email) = lower(?1)", [email], |r| {
        Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?))
    })
    .optional()
    .map(|o| o.map(|(id, scopes)| (id, scopes.as_deref().map(|s| has_drive_scope(Some(s))))))
    .map_err(|e| e.to_string())
}

pub async fn run(env: &Env, user: &str, job: &db::Job, rs: &mut RunState, stop: &AtomicBool) -> Result<Outcome, Fail> {
    let email = job.account_email.clone().unwrap_or_default();
    let e2 = email.clone();
    let (account, scoped) = dbq(env, user, move |c| account_now(c, &e2))
        .await?
        .ok_or_else(|| Fail::fatal(codes::SIGN_IN, "The Google account is no longer connected"))?;
    if scoped == Some(false) {
        return Err(Fail::fatal(codes::NEEDS_SCOPE, "Google has not granted access to Drive"));
    }
    let api = Api { env, user, account };
    let id = job.id;
    let now = super::now();
    dbq(env, user, move |c| db::set_wait(c, id, None, None, now)).await?;

    if job.phase == phase::LIST
        && let Some(o) = list_all(&api, job, rs, stop).await?
    {
        return Ok(o);
    }
    let job = dbq(env, user, move |c| db::job(c, id)).await?.ok_or_else(|| Fail::transient("the job is gone"))?;
    bring(&api, &job, rs, stop).await
}

pub(super) fn stopped(env: &Env, user: &str, stop: &AtomicBool) -> bool {
    stop.load(Ordering::Relaxed) || env.pools.gate().is_closed(user)
}

/// Read the whole Drive into the ledger (from where the listing stood),
/// then tell My Drive from Shared with me.
async fn list_all(api: &Api<'_>, job: &db::Job, rs: &mut RunState, stop: &AtomicBool) -> Result<Option<Outcome>, Fail> {
    let (env, user, id, run) = (api.env, api.user, job.id, job.run);
    let root = match &job.drive_root {
        Some(r) => r.clone(),
        None => {
            let r = api.root().await?;
            let (r2, now) = (r.clone(), super::now());
            dbq(env, user, move |c| db::set_listing(c, id, None, Some(&r2), now)).await?;
            r
        }
    };
    let mut token = job.page_token.clone();
    let mut started_over = false;
    loop {
        if stopped(env, user, stop) || still_running(env, user, id).await? != Some(true) {
            return Ok(Some(Outcome::Stopped));
        }
        let Some(page) = api.list(token.as_deref()).await? else {
            // Once a run: a token from this very listing refused too is
            // Google's trouble, waited out like a failure.
            if started_over {
                return Err(Fail::transient("Google Drive refused a page token of a new listing"));
            }
            started_over = true;
            // The ledger takes what was listed before again without doubles.
            token = None;
            let now = super::now();
            dbq(env, user, move |c| db::set_listing(c, id, None, None, now)).await?;
            continue;
        };
        rs.throttles = 0;
        rs.failures = 0;
        let items: Vec<Listed> = page.files.into_iter().filter(|f| valid_id(&f.id)).map(listed).collect();
        let (next, now) = (page.next_page_token, super::now());
        let n2 = next.clone();
        dbq(env, user, move |c| {
            db::upsert_listed(c, id, run, &items, now)?;
            db::set_listing(c, id, n2.as_deref(), None, now)
        })
        .await?;
        match next {
            Some(t) => token = Some(t),
            None => break,
        }
    }
    let keep_shared = job.shared;
    let now = super::now();
    dbq(env, user, move |c| {
        let all = db::listed(c, id, run)?;
        let shared = outside(&all, &root);
        let left = db::mark_shared(c, id, &shared, keep_shared)?;
        db::set_shared_left_out(c, id, left)?;
        db::set_phase(c, id, phase::FILES, now)
    })
    .await?;
    Ok(None)
}

pub(super) async fn still_running(env: &Env, user: &str, id: i64) -> Result<Option<bool>, Fail> {
    Ok(dbq(env, user, move |c| db::job(c, id)).await?.map(|j| j.state == db::state::RUNNING))
}

/// The items not in My Drive: no chain of parents up to its top (`root`).
pub fn outside(items: &[Item], root: &str) -> Vec<String> {
    let parent: HashMap<&str, Option<&str>> = items.iter().map(|i| (i.item_id.as_str(), i.parent_item.as_deref())).collect();
    let mut known: HashMap<&str, bool> = HashMap::new();
    let mut out = Vec::new();
    for it in items {
        let mut chain = Vec::new();
        let mut at = it.item_id.as_str();
        let inside = loop {
            if let Some(&k) = known.get(at) {
                break k;
            }
            chain.push(at);
            match parent.get(at).copied().flatten() {
                Some(p) if p == root => break true,
                Some(p) if parent.contains_key(p) && chain.len() < MAX_LEVELS && !chain.contains(&p) => at = p,
                _ => break false,
            }
        };
        for c in chain {
            known.insert(c, inside);
        }
        if !inside {
            out.push(it.item_id.clone());
        }
    }
    out
}

/// Make the folders (parents first) and bring the pending files.
async fn bring(api: &Api<'_>, job: &db::Job, rs: &mut RunState, stop: &AtomicBool) -> Result<Outcome, Fail> {
    let (env, user, id) = (api.env, api.user, job.id);
    let (j, now) = (job.clone(), super::now());
    let (made, root, shared_root) = dbq(env, user, move |c| {
        fdb::tx(c, |c| {
            let (root, shared_root) = super::ensure_roots(c, &j, j.shared, now)?;
            let made = make_folders(c, &j, root, shared_root, now)?;
            Ok((made, root, shared_root))
        })
        .map_err(|e| format!("{e:?}"))
    })
    .await?;
    let mut sink = Sink::open(env, user).await?;
    if !made.is_empty() {
        super::publish(env, user, vec![0, root], made).await;
    }
    let roots = Roots { root, shared: shared_root };
    loop {
        let batch = dbq(env, user, move |c| db::pending_files(c, id, BATCH)).await?;
        if batch.is_empty() {
            break;
        }
        for it in batch {
            if stopped(env, user, stop) || still_running(env, user, id).await? != Some(true) {
                sink.flush().await;
                return Ok(Outcome::Stopped);
            }
            if let Err(f) = one(api, &mut sink, job, &roots, it).await {
                sink.flush().await;
                return Err(f);
            }
            rs.throttles = 0;
            rs.failures = 0;
        }
    }
    sink.flush().await;
    let now = super::now();
    dbq(env, user, move |c| db::set_state(c, id, db::state::DONE, now)).await?;
    let counts = dbq(env, user, move |c| db::counts(c, id)).await?;
    tracing::info!(job = id, imported = counts.done, skipped = counts.skipped, failed = counts.failed, "Files import: Google Drive done");
    Ok(Outcome::Done)
}

#[derive(Debug, Clone, Copy)]
struct Roots {
    root: i64,
    shared: Option<i64>,
}

impl Roots {
    fn top(&self, shared: bool) -> i64 {
        if shared { self.shared.unwrap_or(self.root) } else { self.root }
    }
}

/// Make the folders that have none here yet (or whose folder here is gone),
/// each in its parent's, parents first. Returns the folders made.
fn make_folders(c: &Connection, job: &db::Job, root: i64, shared_root: Option<i64>, now: i64) -> Result<Vec<i64>, FilesError> {
    let folders = db::items_of_kind(c, job.id, db::FOLDER).map_err(FilesError::Db)?;
    let by_id: HashMap<&str, &Item> = folders.iter().map(|f| (f.item_id.as_str(), f)).collect();
    let mut local: HashMap<String, i64> = HashMap::new();
    let mut made = Vec::new();
    let roots = Roots { root, shared: shared_root };
    for f in &folders {
        if f.state == item::LEFT_OUT {
            continue;
        }
        // The chain of folders to make, from this one up to one that has its folder.
        let mut chain: Vec<&Item> = Vec::new();
        let mut seen = HashSet::new();
        let mut at = Some(f);
        let mut base = None;
        while let Some(it) = at {
            if let Some(&id) = local.get(&it.item_id) {
                base = Some(id);
                break;
            }
            let live = it.local_id.filter(|&id| fdb::live_folder(c, Some(id)).is_ok());
            if let Some(id) = live {
                local.insert(it.item_id.clone(), id);
                base = Some(id);
                break;
            }
            if !seen.insert(it.item_id.as_str()) || chain.len() >= MAX_LEVELS || it.state == item::LEFT_OUT {
                break;
            }
            chain.push(it);
            at = it.parent_item.as_deref().and_then(|p| by_id.get(p).copied());
        }
        let mut parent = base.unwrap_or_else(|| roots.top(chain.last().map(|i| i.shared).unwrap_or(f.shared)));
        for it in chain.into_iter().rev() {
            let id = super::new_folder(c, Some(parent), &it.name, &format!("gdrive:{}", it.item_id), now)?;
            c.execute(
                "UPDATE files_import_items SET state = 'done', reason = NULL, local_id = ?3, updated_at = ?4 WHERE job_id = ?1 AND item_id = ?2",
                params![job.id, it.item_id, id, now],
            )?;
            local.insert(it.item_id.clone(), id);
            made.push(id);
            parent = id;
        }
    }
    // Folders already there stay done.
    c.execute("UPDATE files_import_items SET state = 'done' WHERE job_id = ?1 AND kind = 'folder' AND state = 'pending' AND local_id IS NOT NULL", [job.id])?;
    Ok(made)
}

/// The folder here a file goes into: its parent's, else the top.
fn parent_here(c: &Connection, job: i64, it: &Item, roots: Roots) -> Result<i64, FilesError> {
    if let Some(p) = it.parent_item.as_deref() {
        let local: Option<i64> = c
            .query_row("SELECT local_id FROM files_import_items WHERE job_id = ?1 AND item_id = ?2 AND kind = 'folder'", params![job, p], |r| r.get(0))
            .optional()?
            .flatten();
        if let Some(id) = local.filter(|&id| fdb::live_folder(c, Some(id)).is_ok()) {
            return Ok(id);
        }
    }
    Ok(roots.top(it.shared))
}

/// Whether the file an earlier run brought is still as it brought it.
#[derive(Debug, PartialEq)]
enum Here {
    /// Not brought before.
    New,
    /// Unchanged since: a change at the source becomes a new version.
    Unchanged(i64, i64),
    /// Edited here, or removed (the reason's code).
    Not(&'static str),
}

fn here(c: &Connection, it: &Item) -> Result<Here, FilesError> {
    let (Some(local), Some(version)) = (it.local_id, it.local_version_id) else { return Ok(Here::New) };
    match fdb::get(c, local) {
        Ok(f) if f.trashed_at.is_some() => Ok(Here::Not("removed_here")),
        Ok(f) if f.current_version_id == Some(version) => Ok(Here::Unchanged(local, version)),
        Ok(_) => Ok(Here::Not("local_changes")),
        Err(FilesError::NotFound) => Ok(Here::Not("removed_here")),
        Err(e) => Err(e),
    }
}

async fn settle(api: &Api<'_>, job: i64, item_id: &str, s: Settle) -> Result<(), Fail> {
    let (item_id, now) = (item_id.to_string(), super::now());
    dbq(api.env, api.user, move |c| db::settle(c, job, &item_id, &s, now)).await
}

fn skipped(reason: &str) -> Settle {
    Settle { state: item::SKIPPED, reason: Some(reason.to_string()), ..Settle::default() }
}

/// One file: skip it, record why, or bring it.
async fn one(api: &Api<'_>, sink: &mut Sink<'_>, job: &db::Job, roots: &Roots, it: Item) -> Result<(), Fail> {
    let id = job.id;
    let plan = plan(&it.mime);
    if let Plan::Skip(reason) = plan {
        return settle(api, id, &it.item_id, skipped(reason)).await;
    }
    let it2 = it.clone();
    let before = dbq(api.env, api.user, move |c| here(c, &it2).map_err(|e| format!("{e:?}"))).await?;
    if let Here::Not(reason) = before {
        return settle(api, id, &it.item_id, skipped(reason)).await;
    }
    if it.size.is_some_and(|s| s > sink.max) {
        return settle(api, id, &it.item_id, skipped("too_large")).await;
    }
    let resp = match api.content(&it.item_id, plan).await? {
        Ok(r) => r,
        Err(Refused::Fail(f)) => return Err(f),
        Err(Refused::Skip(reason)) => return settle(api, id, &it.item_id, skipped(reason)).await,
        Err(Refused::Gone) => return settle(api, id, &it.item_id, skipped("gone")).await,
        Err(Refused::Item(why)) => return failed_try(api, id, &it.item_id, why).await,
    };
    let name = local_name(&it.name, plan);
    let mime = match plan {
        Plan::Export { mime, .. } => mime.to_string(),
        _ => crate::files::kinds::mime_for(&crate::files::names::sanitize(&name, "file"), Some(&it.mime)),
    };
    let source = format!("gdrive:{}", it.item_id);
    let (quota, roots, it2, job_id) = (sink.quota, *roots, it.clone(), id);
    let written = sink
        .write(body(resp), mime, source, move |c, content| {
            let now = super::now();
            let imported = Some((it2.modified.clone(), it2.md5.clone()));
            let (f, version) = match here(c, &it2)? {
                Here::New => {
                    let parent = parent_here(c, job_id, &it2, roots)?;
                    let name = crate::files::names::sanitize(&name, "file");
                    let (f, _) = fdb::add_file(c, Some(parent), &name, content, OnExisting::Rename, quota, now)?;
                    let v = f.current_version_id;
                    (f, v)
                }
                Here::Unchanged(local, version) => {
                    let (f, v) = fdb::add_version(c, local, content, Some(version), false, quota, now)?;
                    (f, Some(v))
                }
                // Changed here while it downloaded: kept as it is.
                Here::Not(reason) => {
                    db::settle(c, job_id, &it2.item_id, &skipped(reason), now).map_err(FilesError::Db)?;
                    return Ok(None);
                }
            };
            super::keep_modified(c, f.id, it2.modified_at)?;
            let s = Settle { state: item::DONE, reason: None, local_id: Some(f.id), local_version_id: version, imported, bytes: content.size };
            db::settle(c, job_id, &it2.item_id, &s, now).map_err(FilesError::Db)?;
            Ok(Some((f.parent_id, f.id)))
        })
        .await;
    match written {
        Ok(Wrote::Ok(Some((parent, fid)))) => sink.touched(parent, fid).await,
        Ok(Wrote::Ok(None)) => {}
        Ok(Wrote::TooLarge) => settle(api, id, &it.item_id, skipped(if matches!(plan, Plan::Export { .. }) { "export_too_large" } else { "too_large" })).await?,
        Ok(Wrote::Refused(e)) => {
            settle(api, id, &it.item_id, Settle { state: item::FAILED, reason: Some(super::short(&format!("{e:?}"))), ..Settle::default() }).await?
        }
        Err(f) if f.kind == FailKind::Transient && f.code == codes::FAILED => {
            let tries = {
                let iid = it.item_id.clone();
                dbq(api.env, api.user, move |c| db::add_try(c, id, &iid)).await?
            };
            if tries >= MAX_TRIES {
                let s = Settle { state: item::FAILED, reason: Some(super::short(&f.message)), ..Settle::default() };
                settle(api, id, &it.item_id, s).await?;
            } else {
                return Err(f);
            }
        }
        Err(f) => return Err(f),
    }
    Ok(())
}

/// A file Google refused for a reason of its own: tried again a few times
/// (at the next runs), then recorded as failed.
async fn failed_try(api: &Api<'_>, job: i64, item_id: &str, why: String) -> Result<(), Fail> {
    let iid = item_id.to_string();
    let tries = dbq(api.env, api.user, move |c| db::add_try(c, job, &iid)).await?;
    if tries >= MAX_TRIES.min(3) {
        return settle(api, job, item_id, Settle { state: item::FAILED, reason: Some(super::short(&why)), ..Settle::default() }).await;
    }
    Err(Fail::transient(why))
}
