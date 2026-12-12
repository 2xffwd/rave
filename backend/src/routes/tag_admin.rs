//! Tag administration (Settings → Tags) and the tag jobs: show tags in the
//! sidebar or not, merge one tag into another, archive a folder as tags,
//! restore a tag as a folder, and the jobs' progress (see `crate::tag_jobs`).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use axum::extract::Path;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::auth::session::SessionState;
use crate::config::AppConfig;
use crate::db;
use crate::db::filters::UpdateFilterRule;
use crate::db::tag_jobs::{self as store, state, TagJob};
use crate::error::{codes, AppError};
use crate::folder_cipher::{FolderCipher, FolderId};
use crate::routes::AppServices;
use crate::sieve::script::{RuleData, RuleEdit};
use crate::sieve::server_mode;
use crate::tag_jobs::{self, ArchiveStep, JobCtx, JobPlan};

/// Most tags one folder of an archive plan may get.
const MAX_TAGS_PER_FOLDER: usize = 10;
/// Longest tag name.
const MAX_TAG_NAME: usize = 100;

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct SidebarBody {
    pub ids: Vec<String>,
    pub show: bool,
}

#[derive(Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct MergeBody {
    /// The tag that stays.
    pub into: String,
}

/// A job started.
#[derive(Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct JobStarted {
    pub job_id: String,
    /// Filter rules changed to tag and archive instead of filing into the folders.
    pub filters_rewritten: u32,
    /// Tags made for the plan.
    pub tags_created: u32,
}

#[derive(Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct TagJobsResponse {
    pub jobs: Vec<TagJob>,
}

/// A folder of the subtree being archived.
#[derive(Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct PreviewFolder {
    pub id: FolderId,
    pub name: String,
    /// Decoded names from the archived folder down: `[Car, Service]`.
    pub path: Vec<String>,
    /// Messages in it (from the cache).
    pub messages: u32,
}

/// A filter rule that files mail into one of the folders.
#[derive(Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct AffectedFilter {
    pub id: String,
    pub name: String,
    pub folders: Vec<String>,
    /// False for rules kept as Sieve text: Rave cannot rewrite those.
    pub rewritable: bool,
}

/// Another account whose mail is delivered into one of the folders.
#[derive(Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct AffectedFetchAccount {
    pub id: i64,
    pub name: String,
    pub folder: String,
}

/// `GET /api/folders/{folder}/archive-as-tags`
#[derive(Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct ArchivePreview {
    pub folder: String,
    pub delimiter: String,
    /// The folder itself first, then its subfolders.
    pub folders: Vec<PreviewFolder>,
    /// Standard folders below it, left out of the plan.
    pub skipped: Vec<String>,
    /// The archive folder; None when there is none (it can be created).
    pub archive: Option<String>,
    /// The folder is a standard one (or holds the archive folder): it cannot be archived as tags.
    pub refused: bool,
    pub filters: Vec<AffectedFilter>,
    /// The Sieve filters could not be read.
    pub filters_unavailable: bool,
    pub fetch_accounts: Vec<AffectedFetchAccount>,
}

#[derive(Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct ArchiveEntry {
    pub folder: FolderId,
    /// Tag names (made when missing); `/` makes a tag tree.
    pub tags: Vec<String>,
}

#[derive(Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct ArchiveBody {
    pub entries: Vec<ArchiveEntry>,
    /// Tags made for the plan are not listed in the sidebar.
    #[serde(default)]
    pub hide_new_tags: bool,
    /// Change filter rules that file into the folders to tag and archive.
    #[serde(default)]
    pub rewrite_filters: bool,
    /// Create the archive folder ("Archive") when there is none.
    #[serde(default)]
    pub create_archive: bool,
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// The Sieve script on the server (server-side Sieve mode).
async fn open_script(config: &AppConfig, session: &SessionState) -> Result<crate::sieve::ServerScript, AppError> {
    crate::sieve::ServerScript::open(config, &session.imap_endpoint(), &session.email, &session.password).await.map_err(|e| {
        AppError::ServiceUnavailable(format!("Could not read the Sieve script: {e}"))
            .with_code(codes::SIEVE_UNAVAILABLE)
            .with_detail(e)
    })
}

pub(crate) fn db_err(e: String) -> AppError {
    AppError::InternalError(format!("Database error: {e}"))
}

pub(crate) fn busy() -> AppError {
    AppError::Status { status: StatusCode::CONFLICT, code: codes::TAG_JOB_BUSY, message: "A tag job is running already".into() }
}

fn not_archivable(folder: &str) -> AppError {
    AppError::BadRequest(format!("'{folder}' cannot be archived as tags"))
        .with_code(codes::FOLDER_NOT_ARCHIVABLE)
        .with_detail(crate::imap_utf7::decode(folder))
}

/// What a job started from this session needs.
pub(crate) fn job_ctx(services: &AppServices, session: &SessionState) -> Result<JobCtx, AppError> {
    Ok(JobCtx {
        imap: services.imap_client.clone(),
        creds: crate::routes::messages::build_creds(session),
        db: services.db_pool_manager.clone(),
        user_hash: session.user_hash.clone(),
        events: Some(services.event_bus.clone()),
        search: Some(services.search_engine.clone()),
    })
}

/// Record a job and start it; 409 when one runs already.
pub(crate) async fn start_job(ctx: JobCtx, kind: &str, title: &str, plan: &JobPlan, total: u32) -> Result<String, AppError> {
    if tag_jobs::running(&ctx.user_hash).is_some() {
        return Err(busy());
    }
    let id = Uuid::new_v4().to_string();
    let plan = serde_json::to_string(plan).map_err(|e| AppError::InternalError(e.to_string()))?;
    let inserted = db::pool::with_user_db(&ctx.db, &ctx.user_hash, {
        let (id, kind, title) = (id.clone(), kind.to_string(), title.to_string());
        move |conn| {
            if store::running_job(conn)?.is_some() {
                return Ok(false);
            }
            store::insert_job(conn, &id, &kind, &title, &plan, total)?;
            Ok(true)
        }
    })
    .await
    .map_err(db_err)?;
    if !inserted {
        // One left running by a restart: it goes on first.
        tag_jobs::resume_pending(ctx).await;
        return Err(busy());
    }
    if !tag_jobs::spawn(ctx, id.clone()) {
        return Err(busy());
    }
    Ok(id)
}

fn valid_tag_name(name: &str) -> Result<String, AppError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(AppError::BadRequest("Tag name is required".into()).with_code(codes::NAME_REQUIRED));
    }
    if name.chars().count() > MAX_TAG_NAME || name.chars().any(char::is_control) {
        return Err(AppError::BadRequest("Tag name is too long".into()).with_code(codes::NAME_TOO_LONG));
    }
    Ok(name.to_string())
}

// ---------------------------------------------------------------------------
// Sidebar, merge, restore
// ---------------------------------------------------------------------------

/// `PUT /api/tags/sidebar`: show or hide tags in the sidebar.
pub async fn sidebar_handler(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Json(body): Json<SidebarBody>,
) -> Result<Response, AppError> {
    let db_pool_manager = db_pool_manager.as_ref();
    let changed = db::pool::with_user_db(db_pool_manager, &session.user_hash, move |conn| {
        db::tags::set_show_in_sidebar(conn, &body.ids, body.show)
    })
    .await
    .map_err(db_err)?;
    Ok(Json(serde_json::json!({ "changed": changed })).into_response())
}

/// `POST /api/tags/{id}/merge`: every message with the tag gets `into`, then
/// the tag is deleted (a background job).
pub async fn merge_handler(
    Extension(session): Extension<SessionState>,
    services: AppServices,
    Path(id): Path<String>,
    Json(body): Json<MergeBody>,
) -> Result<Response, AppError> {
    let db_pool_manager = &services.db_pool_manager;
    if body.into == id {
        return Err(AppError::BadRequest("A tag cannot be merged into itself".into()));
    }
    let tags = db::pool::with_user_db(db_pool_manager, &session.user_hash, db::tags::list_tags).await.map_err(db_err)?;
    let source = tags.iter().find(|t| t.id == id).ok_or_else(|| AppError::NotFound(format!("Tag '{id}' not found")))?;
    let target = tags.iter().find(|t| t.id == body.into).ok_or_else(|| AppError::NotFound(format!("Tag '{}' not found", body.into)))?;
    let ctx = job_ctx(&services, &session)?;
    let plan = JobPlan::Merge { source_id: source.id.clone(), target_id: target.id.clone(), folders_done: Vec::new() };
    let title = format!("{} → {}", source.name, target.name);
    let job_id = start_job(ctx, tag_jobs::kind::MERGE, &title, &plan, source.message_count.max(0) as u32).await?;
    Ok(Json(JobStarted { job_id, filters_rewritten: 0, tags_created: 0 }).into_response())
}

/// `POST /api/tags/{id}/restore`: archived messages with the tag move back
/// into a folder named like the tag (`/` as the server's delimiter), made
/// when missing (a background job). The undo of archiving a folder as tags.
pub async fn restore_handler(
    Extension(session): Extension<SessionState>,
    services: AppServices,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let db_pool_manager = &services.db_pool_manager;
    let (tag, folders) = db::pool::with_user_db(db_pool_manager, &session.user_hash, {
        let id = id.clone();
        move |conn| Ok((db::tags::get_tag(conn, &id)?, db::folders::get_all_folders(conn)?))
    })
    .await
    .map_err(db_err)?;
    let tag = tag.ok_or_else(|| AppError::NotFound(format!("Tag '{id}' not found")))?;
    let archive = tag_jobs::find_archive(&folders)
        .ok_or_else(|| AppError::BadRequest("There is no archive folder".into()).with_code(codes::ARCHIVE_FOLDER_MISSING))?;
    let delimiter = folders.iter().find(|f| f.name == archive).and_then(|f| f.delimiter.clone()).unwrap_or_else(|| "/".into());
    let folder = tag
        .name
        .split('/')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| crate::imap_utf7::encode(&s.replace(delimiter.as_str(), "_")))
        .collect::<Vec<_>>()
        .join(&delimiter);
    let flags = folders.iter().find(|f| f.name == folder).map(|f| f.flags.clone()).unwrap_or_default();
    if folder.is_empty() || tag_jobs::is_special_folder(&folder, &flags, Some(&archive)) {
        return Err(not_archivable(&folder));
    }
    let ctx = job_ctx(&services, &session)?;
    let plan = JobPlan::Restore { tag_id: tag.id.clone(), archive, folder };
    let job_id = start_job(ctx, tag_jobs::kind::RESTORE, &tag.name, &plan, 0).await?;
    Ok(Json(JobStarted { job_id, filters_rewritten: 0, tags_created: 0 }).into_response())
}

// ---------------------------------------------------------------------------
// Archive a folder as tags
// ---------------------------------------------------------------------------

/// The folder, its delimiter, the cached folders and the archive folder.
struct Subtree {
    root: db::folders::CachedFolder,
    delimiter: String,
    folders: Vec<db::folders::CachedFolder>,
    archive: Option<String>,
}

impl Subtree {
    async fn load(db_pool_manager: &db::pool::DbPoolManager, user_hash: &str, root: String) -> Result<Self, AppError> {
        let folders = db::pool::with_user_db(db_pool_manager, user_hash, db::folders::get_all_folders).await.map_err(db_err)?;
        let root = folders.iter().find(|f| f.name == root).cloned().ok_or_else(|| AppError::NotFound(format!("Folder '{root}' not found")))?;
        let delimiter = root.delimiter.clone().filter(|d| !d.is_empty()).unwrap_or_else(|| "/".into());
        let archive = tag_jobs::find_archive(&folders);
        Ok(Self { root, delimiter, folders, archive })
    }

    /// The folder is a standard one, or the archive folder is below it.
    fn refused(&self) -> bool {
        let prefix = format!("{}{}", self.root.name, self.delimiter);
        tag_jobs::is_special_folder(&self.root.name, &self.root.flags, self.archive.as_deref())
            || self.archive.as_ref().is_some_and(|a| a.starts_with(&prefix))
    }

    /// (folders in the plan, standard folders left out)
    fn members(&self) -> (Vec<&db::folders::CachedFolder>, Vec<&db::folders::CachedFolder>) {
        tag_jobs::subtree(&self.folders, &self.root.name, &self.delimiter)
            .into_iter()
            .partition(|f| f.name == self.root.name || !tag_jobs::is_special_folder(&f.name, &f.flags, self.archive.as_deref()))
    }
}

/// Filter rules that file into `names`: from the Sieve script on the server,
/// or Rave's own. `None` when the script cannot be read.
async fn affected_filters(
    config: &AppConfig,
    session: &SessionState,
    db_pool_manager: &db::pool::DbPoolManager,
    names: &HashSet<String>,
) -> Option<Vec<(db::filters::FilterRule, Vec<String>)>> {
    let rules = if server_mode(config) {
        let s = open_script(config, session).await.ok()?;
        let rules = s.script.rules();
        s.close().await;
        rules
    } else {
        db::pool::with_user_db(db_pool_manager, &session.user_hash, db::filters::list_filters).await.ok()?
    };
    Some(
        rules
            .into_iter()
            .filter_map(|r| {
                let targets = tag_jobs::rule_targets(&r, names);
                (!targets.is_empty()).then_some((r, targets))
            })
            .collect(),
    )
}

/// `GET /api/folders/{folder}/archive-as-tags`: what archiving the folder
/// as tags would cover: its subfolders with their message counts, the archive
/// folder, and the filters and other accounts that file mail into them.
pub async fn archive_preview_handler(
    Extension(session): Extension<SessionState>,
    services: AppServices,
    Path(folder_id): Path<FolderId>,
) -> Result<Response, AppError> {
    let (config, db_pool_manager) = (&services.config, &services.db_pool_manager);
    let cipher = FolderCipher::new(&session.folder_key);
    let root = cipher.decrypt(&folder_id)?;
    let tree = Subtree::load(db_pool_manager, &session.user_hash, root).await?;
    let (members, skipped) = tree.members();
    let names: HashSet<String> = members.iter().map(|f| f.name.clone()).collect();

    let filters = affected_filters(config, &session, db_pool_manager, &names).await;
    let fetch_accounts = db::pool::with_user_db(db_pool_manager, &session.user_hash, db::fetch_accounts::list_accounts)
        .await
        .unwrap_or_default()
        .into_iter()
        .filter_map(|a| {
            let folder = a.deliver_folder.filter(|f| names.contains(f))?;
            Some(AffectedFetchAccount { id: a.id, name: a.name, folder })
        })
        .collect();

    Ok(Json(ArchivePreview {
        folder: tree.root.name.clone(),
        delimiter: tree.delimiter.clone(),
        folders: members
            .iter()
            .map(|f| PreviewFolder {
                id: cipher.encrypt(&f.name),
                name: f.name.clone(),
                path: tag_jobs::relative_path(&tree.root.name, &f.name, &tree.delimiter),
                messages: f.total_count,
            })
            .collect(),
        skipped: skipped.iter().map(|f| f.name.clone()).collect(),
        archive: tree.archive.clone(),
        refused: tree.refused(),
        filters_unavailable: filters.is_none(),
        filters: filters
            .unwrap_or_default()
            .into_iter()
            .map(|(r, folders)| AffectedFilter { rewritable: r.raw.is_none(), id: r.id, name: r.name, folders })
            .collect(),
        fetch_accounts,
    })
    .into_response())
}

/// Rewrite the rules that file into the plan's folders: tag with the
/// folder's tags and file into the archive. Returns how many changed.
async fn rewrite_filters(
    config: &Arc<AppConfig>,
    session: &SessionState,
    db_pool_manager: &db::pool::DbPoolManager,
    plan: &[(String, Vec<db::tags::MessageTag>)],
    archive: &str,
) -> Result<u32, AppError> {
    let names: HashSet<String> = plan.iter().map(|(f, _)| f.clone()).collect();
    if server_mode(config) {
        // The script tags with keywords.
        let targets: HashMap<String, Vec<String>> =
            plan.iter().map(|(f, tags)| (f.clone(), tags.iter().map(|t| t.keyword.clone()).collect())).collect();
        let mut s = open_script(config, session).await?;
        let mut changed = 0;
        for rule in s.script.rules() {
            if rule.raw.is_some() || tag_jobs::rule_targets(&rule, &names).is_empty() {
                continue;
            }
            let Some(actions) = tag_jobs::rewrite_actions(&rule.actions, &targets, archive) else { continue };
            let data = RuleData {
                enabled: rule.enabled,
                match_mode: rule.match_mode,
                conditions: rule.conditions,
                actions,
                stop_processing: rule.stop_processing,
            };
            s.script.update(&rule.id, RuleEdit::Structured { name: rule.name, data }).map_err(AppError::BadRequest)?;
            changed += 1;
        }
        if changed > 0 {
            s.save().await.map_err(|e| {
                AppError::BadRequest(format!("The server rejected the filters: {e}"))
                    .with_code(codes::SIEVE_REJECTED)
                    .with_detail(e)
            })?;
        } else {
            s.close().await;
        }
        return Ok(changed);
    }
    // Rave's own rules tag with tag ids.
    let targets: HashMap<String, Vec<String>> =
        plan.iter().map(|(f, tags)| (f.clone(), tags.iter().map(|t| t.id.clone()).collect())).collect();
    let archive = archive.to_string();
    let (changed, rules) = db::pool::with_user_db(db_pool_manager, &session.user_hash, move |conn| {
        let mut changed = 0;
        for rule in db::filters::list_filters(conn)? {
            let Some(actions) = tag_jobs::rewrite_actions(&rule.actions, &targets, &archive) else { continue };
            let update = UpdateFilterRule {
                name: None,
                enabled: None,
                priority: None,
                conditions: None,
                match_mode: None,
                actions: Some(actions),
                stop_processing: None,
            };
            db::filters::update_filter(conn, &rule.id, &update)?;
            changed += 1;
        }
        Ok((changed, db::filters::list_filters(conn)?))
    })
    .await
    .map_err(db_err)?;
    if changed > 0 && config.sieve_host.is_some() {
        // Rave's rules are also pushed to ManageSieve (as the filter routes do).
        let (config, email, password, imap) = (Arc::clone(config), session.email.clone(), session.password.clone(), session.imap_endpoint());
        tokio::spawn(async move { crate::sieve::push_filters(&config, &imap, &email, &password, &rules).await });
    }
    Ok(changed)
}

/// `POST /api/folders/{folder}/archive-as-tags`: tag every message of the
/// folder and the chosen subfolders, move them to the archive folder and
/// delete the emptied folders (a background job, see `crate::tag_jobs`).
pub async fn archive_start_handler(
    Extension(session): Extension<SessionState>,
    services: AppServices,
    Path(folder_id): Path<FolderId>,
    Json(body): Json<ArchiveBody>,
) -> Result<Response, AppError> {
    let (config, db_pool_manager) = (&services.config, &services.db_pool_manager);
    let cipher = FolderCipher::new(&session.folder_key);
    let root = cipher.decrypt(&folder_id)?;
    let tree = Subtree::load(db_pool_manager, &session.user_hash, root).await?;
    if tree.refused() {
        return Err(not_archivable(&tree.root.name));
    }
    if tag_jobs::running(&session.user_hash).is_some() {
        return Err(busy());
    }
    let (members, _) = tree.members();
    let by_name: HashMap<&str, &db::folders::CachedFolder> = members.iter().map(|f| (f.name.as_str(), *f)).collect();

    // The plan: each folder once, with 1..=MAX_TAGS_PER_FOLDER tag names.
    let mut entries: Vec<(String, Vec<String>)> = Vec::new();
    for e in &body.entries {
        let name = cipher.decrypt(&e.folder)?;
        if !by_name.contains_key(name.as_str()) {
            return Err(not_archivable(&name));
        }
        let mut tags: Vec<String> = Vec::new();
        for t in &e.tags {
            let t = valid_tag_name(t)?;
            if !tags.iter().any(|x| x.to_lowercase() == t.to_lowercase()) {
                tags.push(t);
            }
        }
        if tags.is_empty() || tags.len() > MAX_TAGS_PER_FOLDER {
            return Err(AppError::BadRequest(format!("Give {name} one to {MAX_TAGS_PER_FOLDER} tags")).with_code(codes::NAME_REQUIRED));
        }
        if entries.iter().any(|(n, _)| *n == name) {
            return Err(AppError::BadRequest(format!("{name} is in the plan twice")));
        }
        entries.push((name, tags));
    }
    if entries.is_empty() {
        return Err(AppError::BadRequest("Nothing to archive".into()));
    }

    let ctx = job_ctx(&services, &session)?;
    let archive = match tree.archive.clone() {
        Some(a) => a,
        None if body.create_archive => {
            ctx.imap.create_folder(&ctx.creds, "Archive").await.map_err(|e| {
                AppError::ServiceUnavailable(format!("Creating the archive folder failed: {e}"))
                    .with_code(crate::error::imap_error_code(&e, codes::FOLDER_CREATE_FAILED))
                    .with_detail(e.to_string())
            })?;
            db::pool::with_user_db(db_pool_manager, &session.user_hash, |conn| {
                db::folders::insert_folder_if_new(conn, "Archive", None, "\\Archive")
            })
            .await
            .map_err(db_err)?;
            "Archive".to_string()
        }
        None => return Err(AppError::BadRequest("There is no archive folder".into()).with_code(codes::ARCHIVE_FOLDER_MISSING)),
    };

    // Tags: existing ones by name, the others made (and hidden if asked).
    let names: Vec<Vec<String>> = entries.iter().map(|(_, t)| t.clone()).collect();
    let hide = body.hide_new_tags;
    let (resolved, created) = db::pool::with_user_db(db_pool_manager, &session.user_hash, move |conn| {
        let mut created = Vec::new();
        let mut out = Vec::new();
        for tags in names {
            let mut row = Vec::new();
            for name in tags {
                let (tag, new) = db::tags::ensure_tag_named(conn, &name, crate::tag_keywords::DEFAULT_TAG_COLOR)?;
                if new {
                    created.push(tag.id.clone());
                }
                row.push(tag);
            }
            out.push(row);
        }
        if hide {
            db::tags::set_show_in_sidebar(conn, &created, false)?;
        }
        Ok((out, created.len() as u32))
    })
    .await
    .map_err(db_err)?;
    let plan_tags: Vec<(String, Vec<db::tags::MessageTag>)> =
        entries.iter().map(|(f, _)| f.clone()).zip(resolved).collect();

    let filters_rewritten = if body.rewrite_filters {
        rewrite_filters(config, &session, db_pool_manager, &plan_tags, &archive).await?
    } else {
        0
    };

    let steps: Vec<ArchiveStep> = plan_tags
        .iter()
        .map(|(folder, tags)| ArchiveStep {
            folder: folder.clone(),
            tag_ids: tags.iter().map(|t| t.id.clone()).collect(),
            estimate: by_name.get(folder.as_str()).map_or(0, |f| f.total_count),
            depth: folder.matches(tree.delimiter.as_str()).count(),
            counted: false,
            done: false,
            kept: false,
        })
        .collect();
    let total = steps.iter().map(|s| s.estimate).sum();
    let title = crate::imap_utf7::decode(&tree.root.name);
    let job_id = start_job(ctx, tag_jobs::kind::ARCHIVE_FOLDER, &title, &JobPlan::ArchiveFolder { archive, steps }, total).await?;
    Ok(Json(JobStarted { job_id, filters_rewritten, tags_created: created }).into_response())
}

// ---------------------------------------------------------------------------
// Jobs
// ---------------------------------------------------------------------------

/// `GET /api/tag-jobs`: running and recent jobs. A job a restart cut short
/// resumes here (with this session's login).
pub async fn list_jobs_handler(
    Extension(session): Extension<SessionState>,
    services: AppServices,
) -> Result<Response, AppError> {
    let db_pool_manager = &services.db_pool_manager;
    let jobs = db::pool::with_user_db(db_pool_manager, &session.user_hash, store::list_jobs).await.map_err(db_err)?;
    if jobs.iter().any(|j| j.state == state::RUNNING) && tag_jobs::running(&session.user_hash).is_none() {
        let ctx = job_ctx(&services, &session)?;
        tag_jobs::resume_pending(ctx).await;
    }
    Ok(Json(TagJobsResponse { jobs }).into_response())
}

/// `POST /api/tag-jobs/{id}/cancel`: stop after the current batch (what is
/// done stays done).
pub async fn cancel_job_handler(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let db_pool_manager = db_pool_manager.as_ref();
    let ok = db::pool::with_user_db(db_pool_manager, &session.user_hash, move |conn| store::request_cancel(conn, &id))
        .await
        .map_err(db_err)?;
    if !ok {
        return Err(AppError::NotFound("No such job running".into()));
    }
    Ok(Json(serde_json::json!({ "status": "cancelling" })).into_response())
}

/// `POST /api/tag-jobs/{id}/resume`: go on with a job that stopped on an
/// error (a lost connection, a timeout).
pub async fn resume_job_handler(
    Extension(session): Extension<SessionState>,
    services: AppServices,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let db_pool_manager = &services.db_pool_manager;
    if tag_jobs::running(&session.user_hash).is_some() {
        return Err(busy());
    }
    let ok = db::pool::with_user_db(db_pool_manager, &session.user_hash, {
        let id = id.clone();
        move |conn| {
            if store::running_job(conn)?.is_some() {
                return Ok(None);
            }
            let Some(row) = store::get_job(conn, &id)? else { return Ok(Some(false)) };
            if row.job.state != state::FAILED {
                return Ok(Some(false));
            }
            store::set_state(conn, &id, state::RUNNING, None)?;
            Ok(Some(true))
        }
    })
    .await
    .map_err(db_err)?;
    match ok {
        None => Err(busy()),
        Some(false) => Err(AppError::NotFound("No such job to resume".into())),
        Some(true) => {
            let ctx = job_ctx(&services, &session)?;
            if !tag_jobs::spawn(ctx, id) {
                return Err(busy());
            }
            Ok(Json(serde_json::json!({ "status": "running" })).into_response())
        }
    }
}

/// `DELETE /api/tag-jobs/{id}`: forget a job that has ended.
pub async fn delete_job_handler(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let db_pool_manager = db_pool_manager.as_ref();
    let ok = db::pool::with_user_db(db_pool_manager, &session.user_hash, move |conn| store::delete_job(conn, &id))
        .await
        .map_err(db_err)?;
    if !ok {
        return Err(AppError::NotFound("No such finished job".into()));
    }
    Ok(Json(serde_json::json!({ "status": "deleted" })).into_response())
}
