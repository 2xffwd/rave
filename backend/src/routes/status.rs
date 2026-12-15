//! Settings → Account → Status: read-only state of the user's sync, push and
//! storage on the server, and the Rave version. Administrators also see
//! which *Sign in with Google / Microsoft* the server offers, and why not
//! (names of missing variables, never their values).
//!
//! - `GET /api/status`
//! - `POST /api/search/rebuild`: rebuild the search index (from the cache,
//!   bodies no longer cached fetched again by the deep indexer).
//! - `POST /api/status/reclaim`: give the space of dropped message bodies back
//!   to the disk (see `crate::body_cache`).

use std::path::Path;
use std::sync::Arc;

use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};

use crate::auth::session::SessionState;
use crate::config::AppConfig;
use crate::db;
use crate::error::AppError;
use crate::realtime::idle::IdleState;
use crate::search::engine::SearchEngine;

#[derive(Debug, Serialize)]
pub struct StatusResponse {
    pub version: &'static str,
    pub sync: SyncStatus,
    pub background: BackgroundStatus,
    pub push: PushStatus,
    pub storage: StorageStatus,
    /// Other accounts mail is fetched from; `None` when the feature is off.
    pub other_accounts: Option<Vec<OtherAccountStatus>>,
    pub search: SearchStatus,
    /// The server's copy of this login's mailbox from the server it is handed
    /// on to (`rave-admin mail-backup`); `None` when there is none for it.
    pub mail_backup: Option<MailBackupStatus>,
    /// Sign in with Google / Microsoft as set up on the server; only for
    /// administrators (`None` for everyone else).
    pub sign_in: Option<Vec<crate::fetch::oauth::SignInSetup>>,
    /// Files (`FILES_ENABLED`): what the user's files take and their quota;
    /// `None` when Files are off.
    pub files: Option<crate::routes::files::FilesUsage>,
}

/// `DATA_DIR/mail-backup.json`, written by `rave-admin mail-backup` (as root)
/// after every copy and when it is switched on or off. Read only for the
/// login it names.
pub const MAIL_BACKUP_FILE: &str = "mail-backup.json";

#[derive(Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct MailBackupStatus {
    /// The hourly copy is switched on.
    pub enabled: bool,
    /// The last copy that worked (Unix seconds) and the messages in it.
    pub last_ok_at: Option<i64>,
    pub messages: Option<u64>,
    /// The last failure since that copy, if any.
    pub last_error: Option<String>,
    pub last_error_at: Option<i64>,
}

#[derive(Deserialize)]
struct MailBackupFile {
    login: String,
    #[serde(flatten)]
    status: MailBackupStatus,
}

/// The mail backup status in `data_dir` for `login`, if the file is there,
/// readable and for that login.
pub fn read_mail_backup(data_dir: &Path, login: &str) -> Option<MailBackupStatus> {
    let path = data_dir.join(MAIL_BACKUP_FILE);
    // A small file written by rave-admin; anything larger is not it.
    if std::fs::metadata(&path).ok()?.len() > 64 * 1024 {
        return None;
    }
    let file: MailBackupFile = serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
    let login = login.trim();
    (!login.is_empty() && file.login.trim().eq_ignore_ascii_case(login)).then_some(file.status)
}

#[derive(Debug, Serialize)]
pub struct SearchStatus {
    /// The optional Tika server: "off" (no TIKA_URL: nothing missing, Rave
    /// reads documents itself), "connected" or "unreachable" (only the few
    /// types Rave does not read wait for it).
    pub tika: &'static str,
    /// Rave reads documents (PDF, Office, OpenDocument, RTF, text) itself.
    pub builtin_text: bool,
    /// How far attachment indexing has come; `None` when nothing reads
    /// attachments.
    pub attachments: Option<db::attachment_index::Progress>,
    /// Files (`FILES_ENABLED`): the user's files and those whose text is
    /// still to be read for the Files search; `None` without Files, without
    /// readers or before the first file.
    pub files_text: Option<crate::search::files::Progress>,
    /// Scanned pages and images are read (built-in OCR, or TIKA_OCR).
    pub ocr: bool,
    /// By Rave itself (the built-in OCR), not Tika.
    pub builtin_ocr: bool,
    /// The built-in OCR's languages (Tesseract codes, `eng+swe`).
    pub ocr_langs: Option<String>,
    /// After the Tika setup changed: messages checked for attachments to
    /// read again, while that runs.
    pub recheck: Option<db::attachment_index::RecheckProgress>,
    /// SERVER_SEARCH: "auto", "always" or "off".
    pub server_search: &'static str,
    /// Rave's own index covers the mailbox (bodies and attachments): with
    /// `auto`, search no longer asks the IMAP server.
    pub index_complete: bool,
}

#[derive(Debug, Serialize)]
pub struct OtherAccountStatus {
    pub id: i64,
    pub name: String,
    pub enabled: bool,
    pub last_ok_at: Option<i64>,
    pub last_error: Option<String>,
    pub last_error_code: Option<String>,
    pub last_error_at: Option<i64>,
    pub fetched_today: u32,
    /// Left at the source, not delivered here (refused, too large).
    pub not_delivered: u32,
    pub last_not_delivered: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct SyncStatus {
    /// The live IMAP connection (IDLE on INBOX): "connected", "connecting",
    /// "error" or "off" (no Rave window open and no background watch).
    pub idle: &'static str,
    /// Connected since / failed at (Unix seconds).
    pub idle_since: Option<i64>,
    pub idle_error: Option<String>,
    /// Whether the sync worker is running.
    pub worker_running: bool,
    /// Last sync that finished without error, since the server started.
    pub last_sync: Option<i64>,
    pub last_error: Option<String>,
    pub last_error_at: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct BackgroundStatus {
    /// BACKGROUND_WATCH is on for this server.
    pub enabled: bool,
    /// The login is kept for watching without an open window.
    pub remembered: bool,
    /// It is being watched now (push, vacation responder or snoozed mail).
    pub watching: bool,
    /// Last time a Rave window was connected (Unix seconds).
    pub last_client: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct PushStatus {
    /// Web Push is set up on the server.
    pub available: bool,
    pub devices: usize,
    /// Last push delivered to one of the devices, since the server started.
    pub last_sent: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct StorageStatus {
    /// The user's SQLite database (with its WAL), in bytes.
    pub database_bytes: u64,
    pub search_index_bytes: u64,
    pub messages_cached: u64,
    pub bodies_cached: u64,
    /// Documents in the search index.
    pub indexed: u64,
    /// Messages indexed so far while a rebuild runs.
    pub rebuild_progress: Option<u64>,
    pub body_cache: BodyCacheStatus,
}

/// The message body cache (`crate::body_cache`).
#[derive(Debug, Serialize)]
pub struct BodyCacheStatus {
    /// BODY_CACHE_DAYS (`None`: every body is kept) and BODY_CACHE_RECENT_OPEN_DAYS.
    pub recent_days: Option<u32>,
    pub open_days: u32,
    #[serde(flatten)]
    pub stats: crate::body_cache::CacheStats,
    /// Disk space a full VACUUM needs while it runs (with auto_vacuum "none").
    pub reclaim_needs_bytes: u64,
    /// The last (or running) reclaim since the server started.
    pub reclaim: Option<crate::body_cache::ReclaimState>,
}

/// Total size of the files under `path` (0 when it does not exist).
fn dir_size(path: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else { return 0 };
    if meta.is_file() {
        return meta.len();
    }
    if !meta.is_dir() {
        return 0;
    }
    std::fs::read_dir(path)
        .map(|entries| entries.flatten().map(|e| dir_size(&e.path())).sum())
        .unwrap_or(0)
}

/// `GET /api/status`; `?time_zone=` (the browser's IANA zone) sets the day
/// the connected accounts' "fetched today" counts.
pub async fn get_status(
    Extension(session): Extension<SessionState>,
    services: crate::routes::AppServices,
    axum::extract::Query(zone): axum::extract::Query<crate::routes::fetch_accounts::ZoneQuery>,
) -> Result<Response, AppError> {
    let crate::routes::AppServices { config, db_pool_manager, sync_worker_manager, search_engine, fetch, server_db, .. } = services;
    let user = session.user_hash.clone();
    let files = crate::routes::files::status_usage(&config, &server_db, &db_pool_manager, &user).await;
    let other_accounts = match fetch {
        Some(_) => Some(
            crate::routes::fetch_accounts::list_views(&db_pool_manager, &user, zone.time_zone)
                .await
                .map_err(AppError::InternalError)?
                .into_iter()
                .map(|a| OtherAccountStatus {
                    id: a.id,
                    name: a.name,
                    enabled: a.enabled,
                    last_ok_at: a.last_ok_at,
                    last_error: a.last_error,
                    last_error_code: a.last_error_code,
                    last_error_at: a.last_error_at,
                    fetched_today: a.fetched_today,
                    not_delivered: a.not_delivered,
                    last_not_delivered: a.last_not_delivered,
                })
                .collect(),
        ),
        None => None,
    };

    let (idle, idle_since, idle_error) = match crate::realtime::idle::idle_state(&user) {
        Some(IdleState::Connected { since }) => ("connected", Some(since), None),
        Some(IdleState::Connecting) => ("connecting", None, None),
        Some(IdleState::Failed { at, error }) => ("error", Some(at), Some(error)),
        None => ("off", None, None),
    };
    let sync = crate::realtime::worker::sync_state(&user);
    let watch = crate::realtime::background::global().and_then(|w| w.status(&user));
    let push = crate::web_push::global();

    let uh = user.clone();
    let (devices, (messages_cached, bodies_cached), cache_stats, vacuum) = db::pool::with_user_db(&db_pool_manager, &user, move |c| {
        crate::folder_kind::load_flags(&uh, c);
        Ok((
            db::push::count_subscriptions(c)?,
            db::messages::cache_counts(c)?,
            crate::body_cache::stats(c)?,
            crate::body_cache::vacuum_estimate(c)?,
        ))
    })
    .await
    .map_err(AppError::InternalError)?;
    let policy = crate::body_cache::policy();

    let user_dir = Path::new(&config.data_dir).join(&user);
    let (database_bytes, search_index_bytes) = {
        let dir = user_dir.clone();
        tokio::task::spawn_blocking(move || {
            let db: u64 = ["db.sqlite", "db.sqlite-wal", "db.sqlite-shm"]
                .iter()
                .map(|f| dir_size(&dir.join(f)))
                .sum();
            (db, dir_size(&dir.join("tantivy")))
        })
        .await
        .unwrap_or((0, 0))
    };
    let indexed = search_engine.open_user_index(&user).map(|ix| ix.num_docs()).unwrap_or(0);

    let extractor = crate::search::extract::global();
    let tika_state = match extractor.and_then(|x| x.tika.as_ref()) {
        None => "off",
        Some(t) if t.reachable().await => "connected",
        Some(_) => "unreachable",
    };
    let (attachments, recheck) = match extractor {
        Some(_) => {
            let uh = user.clone();
            let (progress, recheck) = db::pool::with_user_db(&db_pool_manager, &user, move |c| {
                crate::folder_kind::load_flags(&uh, c);
                Ok((db::attachment_index::progress(c)?, db::attachment_index::recheck_progress(c)?))
            })
            .await
            .map_err(AppError::InternalError)?;
            (Some(progress), recheck)
        }
        None => (None, None),
    };
    let files_text = match extractor {
        Some(_) if config.files_enabled => crate::files::text::progress(&search_engine, &user).await,
        _ => None,
    };
    let search = SearchStatus {
        tika: tika_state,
        builtin_text: extractor.is_some_and(|x| x.builtin.is_some()),
        attachments,
        files_text,
        ocr: extractor.is_some_and(|x| x.ocr_on()),
        builtin_ocr: extractor.is_some_and(|x| x.ocr.is_some()),
        ocr_langs: extractor.and_then(|x| x.ocr.as_ref()).map(|o| o.langs()),
        recheck,
        server_search: match config.server_search_mode() {
            crate::config::ServerSearchMode::Auto => "auto",
            crate::config::ServerSearchMode::Always => "always",
            crate::config::ServerSearchMode::Off => "off",
        },
        index_complete: crate::routes::search::rave_index_complete(&db_pool_manager, &user).await,
    };

    let mail_backup = {
        let (dir, login) = (std::path::PathBuf::from(&config.data_dir), session.email.clone());
        tokio::task::spawn_blocking(move || read_mail_backup(&dir, &login)).await.unwrap_or(None)
    };

    // Administrators: named in RAVE_ADMINS (or the first-run administrator)
    // and signed in to the configured mail server.
    let admin = config.is_admin(&session.email) && config.is_configured_server(&session.imap_host, session.imap_port, session.imap_tls);
    let sign_in = admin.then(|| crate::fetch::oauth::sign_in_setup(&config));

    let status = StatusResponse {
        files,
        version: env!("CARGO_PKG_VERSION"),
        sync: SyncStatus {
            idle,
            idle_since,
            idle_error,
            worker_running: sync_worker_manager.is_running(&user),
            last_sync: sync.last_ok,
            last_error_at: sync.last_error.as_ref().map(|(at, _)| *at),
            last_error: sync.last_error.map(|(_, e)| e),
        },
        background: BackgroundStatus {
            enabled: config.background_watch && crate::realtime::background::global().is_some(),
            remembered: watch.is_some(),
            watching: watch.is_some_and(|w| w.watching),
            last_client: watch.map(|w| w.last_seen as i64),
        },
        push: PushStatus {
            available: push.is_some(),
            devices,
            last_sent: push.and_then(|p| p.last_sent(&user)),
        },
        storage: StorageStatus {
            database_bytes,
            search_index_bytes,
            messages_cached,
            bodies_cached,
            indexed,
            rebuild_progress: crate::search::rebuild::progress(&user),
            body_cache: BodyCacheStatus {
                recent_days: policy.recent_days,
                open_days: policy.open_days,
                reclaim_needs_bytes: if cache_stats.auto_vacuum == "incremental" { 0 } else { vacuum.needs_bytes },
                stats: cache_stats,
                reclaim: crate::body_cache::reclaim_state(&user),
            },
        },
        other_accounts,
        search,
        mail_backup,
        sign_in,
    };
    Ok(Json(status).into_response())
}

/// `POST /api/search/rebuild`: clear the user's search index and index the
/// messages again, in the background (`search::rebuild`). 409 while one is running.
pub async fn rebuild_search_index(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Extension(search_engine): Extension<Arc<SearchEngine>>,
) -> Response {
    if crate::search::rebuild::start(search_engine, db_pool_manager, session.user_hash.clone(), true) {
        (axum::http::StatusCode::ACCEPTED, Json(serde_json::json!({ "status": "started" }))).into_response()
    } else {
        (axum::http::StatusCode::CONFLICT, Json(serde_json::json!({ "status": "running" }))).into_response()
    }
}

/// `POST /api/status/reclaim`: give the free space in the user's database
/// back to the disk, in the background. 202 with the expected savings; 409
/// while one runs; 503 when the disk has no room for the one-time VACUUM.
pub async fn reclaim_space(
    Extension(session): Extension<SessionState>,
    Extension(config): Extension<Arc<AppConfig>>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
) -> Result<Response, AppError> {
    use crate::body_cache::ReclaimRefused;
    match crate::body_cache::reclaim(db_pool_manager, config.data_dir.clone(), session.user_hash.clone()).await {
        Ok(estimate) => Ok((
            axum::http::StatusCode::ACCEPTED,
            Json(serde_json::json!({ "status": "started", "reclaimable_bytes": estimate.free_bytes_in_file })),
        )
            .into_response()),
        Err(ReclaimRefused::Running) => Ok((axum::http::StatusCode::CONFLICT, Json(serde_json::json!({ "status": "running" }))).into_response()),
        Err(ReclaimRefused::NoRoom(e)) => Err(AppError::ServiceUnavailable(e)),
    }
}

#[cfg(test)]
mod mail_backup_tests {
    use super::*;

    fn write(dir: &Path, body: &str) {
        std::fs::write(dir.join(MAIL_BACKUP_FILE), body).unwrap();
    }

    #[test]
    fn only_for_the_login_it_names() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read_mail_backup(dir.path(), "anna@own.example"), None);
        write(
            dir.path(),
            r#"{"login":"Anna@Own.example","enabled":true,"last_ok_at":1700000000,"messages":1234,"last_error":"no answer","last_error_at":1700003600,"extra":1}"#,
        );
        let s = read_mail_backup(dir.path(), "anna@own.example").unwrap();
        assert_eq!(
            s,
            MailBackupStatus {
                enabled: true,
                last_ok_at: Some(1_700_000_000),
                messages: Some(1234),
                last_error: Some("no answer".into()),
                last_error_at: Some(1_700_003_600),
            }
        );
        assert_eq!(read_mail_backup(dir.path(), "bob@own.example"), None);
        assert_eq!(read_mail_backup(dir.path(), ""), None);
    }

    #[test]
    fn nothing_yet_and_broken_files() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), r#"{"login":"anna@own.example","enabled":true,"last_ok_at":null,"messages":null,"last_error":null,"last_error_at":null}"#);
        let s = read_mail_backup(dir.path(), "anna@own.example").unwrap();
        assert!(s.enabled && s.last_ok_at.is_none() && s.last_error.is_none());
        write(dir.path(), "not json");
        assert_eq!(read_mail_backup(dir.path(), "anna@own.example"), None);
        write(dir.path(), &format!(r#"{{"login":"anna@own.example","enabled":true,"last_error":"{}"}}"#, "x".repeat(70_000)));
        assert_eq!(read_mail_backup(dir.path(), "anna@own.example"), None);
    }
}
