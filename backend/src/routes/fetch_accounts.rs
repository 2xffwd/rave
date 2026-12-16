//! Settings → Accounts → Connected accounts, the Mail service (see `crate::fetch`).
//!
//! - `GET /api/fetch-accounts`: the accounts (never their passwords) with status;
//!   `?time_zone=` (the browser's IANA zone) sets the day "fetched today" counts
//! - `GET /api/fetch-accounts/autoconfig?email=`: find the IMAP server of an address
//! - `POST /api/fetch-accounts/test`: log in and list folders, without saving
//! - `POST /api/fetch-accounts`, `PUT /api/fetch-accounts/{id}`: a new account
//!   also gets its sender identity (and, with `send`, sends through itself)
//! - `DELETE /api/fetch-accounts/{id}?identity=keep|delete&calendar=keep|disconnect`:
//!   never touches local mail
//! - `PUT /api/fetch-accounts/{id}/send`: send as the account's address through
//!   its own SMTP server (the server is derived here, see `smtp::identity::account_smtp`)
//! - `POST /api/fetch-accounts/{id}/fetch`: fetch now
//! - `POST /api/fetch-accounts/{id}/cleanup`: preview (`execute: false`) or run a cleanup;
//!   also the deletions mirrored to the source when the account has that on
//!   (`mirror_only`: just those)
//! - `GET /api/fetch-accounts/{id}/trash-folders`: the folders at the source
//!   that may be picked as its trash (likely ones first), and the one it
//!   marks `\Trash`; `PUT /api/fetch-accounts/{id}/trash-folder` (`folder`,
//!   null to forget): pick one, for a server that marks none
//! - `POST /api/fetch-accounts/{id}/import/estimate`: what importing the
//!   whole account would take (Gmail only); `GET /api/fetch-accounts/{id}/import`:
//!   its progress; `POST .../import/start`, `POST .../import/stop`
//! - `GET /api/fetch-accounts/{id}/import/source-cleanup`: which imported
//!   messages can be removed at the source, by folder here, and the batch
//!   doing it; `POST .../import/source-cleanup/start` (`folders`, `token`:
//!   the preview's, standing for the messages it showed), `POST .../import/source-cleanup/stop`
//!
//! - `POST /api/fetch-accounts/oauth/{provider}/start`: the provider's sign-in page
//! - `GET /api/fetch-accounts/oauth/microsoft/callback` (and Google's through
//!   `/api/calendar/google/callback`): where the provider returns the browser
//!
//! All answer 404 `FETCH_DISABLED` when the server has the feature off.

use std::sync::Arc;

use axum::extract::Path;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};

use crate::auth::session::SessionState;
use crate::db;
use crate::db::fetch_accounts::{AccountFields, FetchAccount};
use crate::error::AppError;
use crate::fetch::remote::{RemoteLogin, Security};
use crate::fetch::{codes, FetchError, FetchService};
use crate::imap::client::ImapCredentials;

type Fetch = Extension<Option<Arc<FetchService>>>;

fn service(fetch: Option<Arc<FetchService>>) -> Result<Arc<FetchService>, AppError> {
    fetch.ok_or_else(|| AppError::NotFound("Other accounts are turned off on this server".into()).with_code(codes::DISABLED))
}

/// Remember the session's login, for APPEND while no background login is kept.
fn note(svc: &FetchService, session: &SessionState) {
    svc.note_session(
        &session.user_hash,
        ImapCredentials {
            host: session.imap_host.clone(),
            port: session.imap_port,
            tls: session.imap_tls,
            email: session.email.clone(),
            password: session.password.clone(),
        },
    );
}

/// An account as the browser sees it: no password.
#[derive(Debug, Serialize)]
pub struct AccountView {
    pub id: i64,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub security: String,
    pub username: String,
    pub auth: String,
    pub fetch_spam: bool,
    pub enabled: bool,
    pub apply_filters: bool,
    pub cleanup_days: Option<u32>,
    /// Existing mail was asked for and is still being fetched.
    pub backfill_pending: bool,
    pub last_ok_at: Option<i64>,
    pub last_error: Option<String>,
    pub last_error_code: Option<String>,
    pub last_error_at: Option<i64>,
    pub last_cleanup_at: Option<i64>,
    pub last_cleanup_moved: Option<u32>,
    pub fetched_today: u32,
    /// Local folder fetched mail goes into (None: INBOX).
    pub deliver_folder: Option<String>,
    /// Delete at the source too: "off", "deleted" or "trash" (see `fetch::mirror`).
    pub mirror_deletes: String,
    /// Why deletions are not mirrored: "no_trash" (no trash folder at the
    /// source), "trash_missing" (the picked one is gone) or "no_move"
    /// (neither MOVE nor UIDPLUS); `None`: nothing in the way.
    pub mirror_blocked: Option<String>,
    /// The folder at the source picked as its trash (the server marks none).
    pub trash_folder: Option<String>,
    /// The colour of the account's dot on message rows where the inbox mixes
    /// accounts: "auto" (the browser picks one no other account has),
    /// "none" (no dot) or a name in `db::fetch_accounts::colour::NAMED`.
    pub colour: String,
    /// Messages left at the source because they were not delivered here
    /// (refused by the server here, or too large), and the latest reason.
    pub not_delivered: u32,
    pub last_not_delivered: Option<String>,
    /// "Import the whole account": its progress (`None`: never asked for).
    pub import: Option<crate::fetch::import::ImportView>,
    /// Imported mail being (or last) removed at the source: the batch.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_cleanup: Option<db::import_cleanup::Batch>,
    /// The signed-in login's own mailbox (MAIL_PROXY_LOGIN handed on to this
    /// account's login): receiving stays off, only sending.
    pub own_mailbox: bool,
}

/// The `time_zone` query of the requests that answer with "fetched today":
/// the browser's IANA zone (e.g. `America/New_York`).
#[derive(Debug, Default, Deserialize)]
pub struct ZoneQuery {
    #[serde(default)]
    pub time_zone: Option<String>,
}

/// Start of today (Unix seconds) at `now`, in the first zone that parses:
/// the browser's `zone`, then the user's `saved` calendar zone, then server
/// time. The earliest instant of the local date, so a midnight a clock
/// change skips or repeats still starts the day once.
pub fn start_of_day(zone: Option<&str>, saved: Option<&str>, now: chrono::DateTime<chrono::Utc>) -> i64 {
    use chrono::Local;
    let parse = |z: Option<&str>| z.map(str::trim).filter(|z| !z.is_empty()).and_then(|z| z.parse::<chrono_tz::Tz>().ok());
    match parse(zone).or_else(|| parse(saved)) {
        Some(tz) => first_instant(&tz, now.with_timezone(&tz).date_naive()),
        None => first_instant(&Local, now.with_timezone(&Local).date_naive()),
    }
    .unwrap_or_else(|| now.timestamp() - 86_400)
}

/// The earliest instant of `date` in `tz`. A midnight that does not exist
/// (a clock change at 00:00) moves to the first local time that does.
fn first_instant<Tz: chrono::TimeZone>(tz: &Tz, date: chrono::NaiveDate) -> Option<i64> {
    let midnight = date.and_hms_opt(0, 0, 0)?;
    (0..=4 * 60)
        .step_by(15)
        .find_map(|m| tz.from_local_datetime(&(midnight + chrono::Duration::minutes(m))).earliest())
        .map(|d| d.timestamp())
}

/// Start of the day at `now` for the user's browser `zone`, else the zone
/// their calendar saved (see [`start_of_day`]).
fn start_of_today(c: &rusqlite::Connection, zone: Option<&str>, now: chrono::DateTime<chrono::Utc>) -> i64 {
    let saved = match zone.and_then(|z| z.trim().parse::<chrono_tz::Tz>().ok()) {
        Some(_) => None,
        None => db::calendar::saved_time_zone(c),
    };
    start_of_day(zone, saved.as_deref(), now)
}

pub fn view(a: FetchAccount, fetched_today: u32, not_delivered: (u32, Option<String>)) -> AccountView {
    let own_mailbox = crate::fetch::global().is_some_and(|s| s.is_own_mailbox(&a.local_login, &a.username));
    AccountView {
        own_mailbox,
        id: a.id,
        name: a.name,
        host: a.host,
        port: a.port,
        security: a.security,
        username: a.username,
        auth: a.auth,
        fetch_spam: a.fetch_spam,
        enabled: a.enabled,
        apply_filters: a.apply_filters,
        cleanup_days: a.cleanup_days,
        backfill_pending: a.backfill_days.is_some(),
        last_ok_at: a.last_ok_at,
        last_error: a.last_error,
        last_error_code: a.last_error_code,
        last_error_at: a.last_error_at,
        last_cleanup_at: a.last_cleanup_at,
        last_cleanup_moved: a.last_cleanup_moved,
        fetched_today,
        deliver_folder: a.deliver_folder,
        mirror_deletes: a.mirror_deletes,
        mirror_blocked: a.mirror_blocked,
        trash_folder: a.trash_folder,
        colour: a.colour.unwrap_or_else(|| db::fetch_accounts::colour::AUTO.to_string()),
        not_delivered: not_delivered.0,
        last_not_delivered: not_delivered.1,
        import: None,
        source_cleanup: None,
    }
}

/// The daily download budget of imports (FETCH_IMPORT_DAILY_MB), when the feature is on.
fn daily_bytes() -> u64 {
    crate::fetch::global().map(|s| s.import_daily_bytes).unwrap_or(crate::fetch::import::DEFAULT_DAILY_BYTES)
}

/// The user's accounts with today's counts; `zone`: the browser's time
/// zone, whose midnight starts "today" (see [`start_of_day`]).
pub async fn list_views(dbm: &db::pool::DbPoolManager, user_hash: &str, zone: Option<String>) -> Result<Vec<AccountView>, String> {
    let (daily, now) = (daily_bytes(), crate::fetch::now());
    db::pool::with_user_db(dbm, user_hash, move |c| {
        let since = start_of_today(c, zone.as_deref(), chrono::Utc::now());
        Ok(db::fetch_accounts::list_accounts(c)?
            .into_iter()
            .map(|a| {
                let n = db::fetch_accounts::fetched_since(c, a.id, since);
                let nd = db::fetch_accounts::not_delivered(c, a.id);
                let import = crate::fetch::import::view(c, a.id, daily, now).unwrap_or(None);
                let source_cleanup = db::import_cleanup::get(c, a.id).unwrap_or(None);
                AccountView { import, source_cleanup, ..view(a, n, nd) }
            })
            .collect())
    })
    .await
}

#[derive(Debug, Serialize)]
pub struct ListResponse {
    pub accounts: Vec<AccountView>,
    /// Fetched mail is delivered over LMTP (the server's filters run).
    pub lmtp: bool,
    /// Unencrypted IMAP is allowed (test servers only).
    pub allow_plain: bool,
    /// OAuth sign-in offered: "google", "microsoft".
    pub oauth: Vec<&'static str>,
}

/// `GET /api/fetch-accounts`. In DEMO_MODE (where the feature is off) the
/// demo's example accounts, read-only: nothing fetches them.
pub async fn list(
    Extension(session): Extension<SessionState>,
    Extension(fetch): Fetch,
    services: super::AppServices,
    axum::extract::Query(zone): axum::extract::Query<ZoneQuery>,
) -> Result<Response, AppError> {
    if fetch.is_none() && services.config.demo.mode {
        let accounts = list_views(&services.db_pool_manager, &session.user_hash, zone.time_zone).await.map_err(AppError::InternalError)?;
        return Ok(Json(ListResponse { accounts, lmtp: false, allow_plain: false, oauth: Vec::new() }).into_response());
    }
    let svc = service(fetch)?;
    note(&svc, &session);
    let accounts = list_views(&svc.db, &session.user_hash, zone.time_zone).await.map_err(AppError::InternalError)?;
    let oauth = svc.oauth.iter().map(|p| p.id).collect();
    Ok(Json(ListResponse { accounts, lmtp: svc.lmtp.is_some(), allow_plain: svc.allow_plain, oauth }).into_response())
}

/// What the settings form sends.
#[derive(Debug, Deserialize)]
pub struct AccountInput {
    #[serde(default)]
    pub name: String,
    pub host: String,
    pub port: u16,
    #[serde(default = "default_security")]
    pub security: String,
    pub username: String,
    /// Required for a new account; omitted to keep the stored one.
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub fetch_spam: bool,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default = "yes")]
    pub apply_filters: bool,
    #[serde(default)]
    pub cleanup_days: Option<u32>,
    /// Also fetch existing mail from the last N days.
    #[serde(default)]
    pub backfill_days: Option<u32>,
    /// Local folder fetched mail goes into (empty / None: INBOX).
    #[serde(default)]
    pub deliver_folder: Option<String>,
    /// Delete at the source too: "off", "deleted" or "trash"; omitted keeps
    /// the saved level (off for a new account).
    #[serde(default)]
    pub mirror_deletes: Option<String>,
    /// New accounts: also send through the account as its address.
    #[serde(default)]
    pub send: bool,
    /// New accounts: the sender name of the account's identity.
    #[serde(default)]
    pub sender_name: String,
    /// New accounts: "Import the whole account" was chosen; the card offers
    /// it with the estimate (it is not started before that).
    #[serde(default)]
    pub import_whole: bool,
}

fn default_security() -> String {
    "tls".into()
}
fn yes() -> bool {
    true
}

fn invalid(field: &str) -> AppError {
    FetchError::new(codes::INVALID, "Check this field").with_detail(field).into()
}

/// Check and tidy the form; the security mode must be allowed here.
fn fields(svc: &FetchService, input: &AccountInput, local_login: &str) -> Result<AccountFields, AppError> {
    let host = input.host.trim().to_ascii_lowercase();
    if host.is_empty() || host.len() > 253 || host.chars().any(|c| c.is_whitespace() || c == '/' || c == '@') {
        return Err(invalid("host"));
    }
    if input.port == 0 {
        return Err(invalid("port"));
    }
    let security = Security::parse(&input.security).ok_or_else(|| invalid("security"))?;
    if security == Security::Plain && !svc.allow_plain {
        return Err(FetchError::new(codes::PLAIN_NOT_ALLOWED, "Unencrypted IMAP is not allowed").into());
    }
    let username = input.username.trim().to_string();
    if username.is_empty() || username.len() > 320 {
        return Err(invalid("username"));
    }
    let name = match input.name.trim() {
        "" => username.clone(),
        n if n.chars().count() > 100 => return Err(invalid("name")),
        n => n.to_string(),
    };
    if input.cleanup_days.is_some_and(|d| d == 0 || d > 3650) {
        return Err(invalid("cleanup_days"));
    }
    if input.backfill_days.is_some_and(|d| d == 0 || d > 365) {
        return Err(invalid("backfill_days"));
    }
    let deliver_folder = deliver_folder(input.deliver_folder.as_deref()).ok_or_else(|| invalid("deliver_folder"))?;
    if input.mirror_deletes.as_deref().is_some_and(|l| !db::fetch_accounts::mirror::valid(l)) {
        return Err(invalid("mirror_deletes"));
    }
    let own_mailbox = svc.is_own_mailbox(local_login, &username);
    Ok(AccountFields {
        name,
        host,
        port: input.port,
        security: security.as_str().into(),
        username,
        auth: "password".into(),
        fetch_spam: input.fetch_spam,
        // Never for the login's own mailbox (it would fetch into itself).
        enabled: input.enabled && !own_mailbox,
        apply_filters: input.apply_filters,
        cleanup_days: input.cleanup_days,
        backfill_days: input.backfill_days,
        local_login: local_login.to_string(),
        deliver_folder,
        mirror_deletes: input.mirror_deletes.clone(),
    })
}

/// A "deliver to folder" as given: `Some(None)` for INBOX, `None` when it
/// cannot be a folder name.
pub fn deliver_folder(given: Option<&str>) -> Option<Option<String>> {
    let f = given.unwrap_or("").trim();
    if f.is_empty() || f.eq_ignore_ascii_case("INBOX") {
        return Some(None);
    }
    let ok = f.chars().count() <= 200 && !f.chars().any(|c| c.is_control() || c == '*' || c == '%') && !f.starts_with(['/', '.']);
    ok.then(|| Some(f.to_string()))
}

/// No more accounts than FETCH_MAX_ACCOUNTS per user.
async fn check_limit(svc: &FetchService, user_hash: &str) -> Result<(), FetchError> {
    let count = db::pool::with_user_db(&svc.db, user_hash, |c| Ok(db::fetch_accounts::list_accounts(c)?.len()))
        .await
        .map_err(|e| FetchError::new(codes::PROTOCOL, &e))?;
    if count as u32 >= svc.max_accounts {
        return Err(FetchError::new(codes::TOO_MANY, "You have as many other accounts as this server allows")
            .with_detail(svc.max_accounts.to_string()));
    }
    Ok(())
}

/// What a connection test found.
#[derive(Debug, Serialize)]
pub struct TestResult {
    pub ok: bool,
    pub folders: usize,
    /// The folder spam would be fetched from, if any.
    pub spam_folder: Option<String>,
    /// Where cleanup would move mail (`None`: deleted).
    pub trash_folder: Option<String>,
    /// Cleanup would look at All Mail (Gmail) rather than INBOX and Sent.
    pub all_mail: bool,
}

async fn try_login(svc: &FetchService, login: &RemoteLogin) -> Result<TestResult, FetchError> {
    let mut s = svc.connector.connect(login).await?;
    let folders = s.list_folders().await;
    s.logout().await;
    let folders = folders?;
    let (sources, trash) = crate::fetch::cleanup::cleanup_folders(&folders);
    Ok(TestResult {
        ok: true,
        folders: folders.len(),
        spam_folder: crate::fetch::cycle::folder_for(&folders, crate::fetch::deliver::Role::Spam),
        trash_folder: trash,
        all_mail: folders.iter().any(|f| f.has("\\All") && sources.contains(&f.name)),
    })
}

#[derive(Debug, Deserialize)]
pub struct TestInput {
    #[serde(flatten)]
    pub account: AccountInput,
    /// Test a saved account's stored password when none is given.
    #[serde(default)]
    pub id: Option<i64>,
}

/// The login for a form: its password, else the saved account's, but the
/// stored password only goes to the stored server and login: with any of
/// host, port, security or username changed it must be typed again, so a
/// stolen session cannot send it to a server of its choosing.
async fn login_from(svc: &FetchService, user_hash: &str, input: &AccountInput, id: Option<i64>, local: &str) -> Result<RemoteLogin, AppError> {
    let f = fields(svc, input, local)?;
    let password = match (input.password.as_deref().filter(|p| !p.is_empty()), id) {
        (Some(p), _) => p.to_string(),
        (None, Some(id)) => {
            let account = svc.load(user_hash, id).await?;
            if account.auth != "password" {
                // OAuth: always the provider's own server.
                return Ok(svc.login_for(user_hash, &account).await?);
            }
            let same = f.host.eq_ignore_ascii_case(&account.host)
                && f.port == account.port
                && f.security == account.security
                && f.username == account.username;
            if !same {
                return Err(FetchError::new(codes::PASSWORD_REQUIRED, "Enter the password again: the server or login changed").into());
            }
            svc.login_for(user_hash, &account).await?.password
        }
        (None, None) => return Err(invalid("password")),
    };
    Ok(RemoteLogin {
        host: f.host,
        port: f.port,
        security: Security::parse(&f.security).unwrap_or(Security::Tls),
        username: f.username,
        password,
        xoauth2: false,
    })
}

/// `POST /api/fetch-accounts/test`
pub async fn test_connection(
    Extension(session): Extension<SessionState>,
    Extension(fetch): Fetch,
    Json(input): Json<TestInput>,
) -> Result<Response, AppError> {
    let svc = service(fetch)?;
    let login = login_from(&svc, &session.user_hash, &input.account, input.id, &session.email).await?;
    Ok(Json(try_login(&svc, &login).await?).into_response())
}

/// `POST /api/fetch-accounts`: the login is tried before the account is saved.
pub async fn create(
    Extension(session): Extension<SessionState>,
    Extension(fetch): Fetch,
    Extension(config): Extension<Arc<crate::config::AppConfig>>,
    Extension(smtp): Extension<Arc<dyn crate::smtp::client::SmtpClient>>,
    Json(input): Json<AccountInput>,
) -> Result<Response, AppError> {
    let svc = service(fetch)?;
    note(&svc, &session);
    let f = fields(&svc, &input, &session.email)?;
    check_limit(&svc, &session.user_hash).await?;
    let login = login_from(&svc, &session.user_hash, &input, None, &session.email).await?;
    try_login(&svc, &login).await?;
    let seal = svc.sealer(&session.user_hash);
    let password = login.password.clone();
    let now = crate::fetch::now();
    let id = db::pool::with_user_db(&svc.db, &session.user_hash, move |c| {
        db::fetch_accounts::insert_account_sealed(c, &f, |id| seal(id, password.as_bytes()), now)
    })
        .await
        .map_err(AppError::InternalError)?;
    let account = svc.load(&session.user_hash, id).await?;
    link_new_account(&svc.db, &session.user_hash, &account, &input.sender_name).await.map_err(AppError::InternalError)?;
    if input.import_whole {
        db::pool::with_user_db(&svc.db, &session.user_hash, move |c| db::fetch_import::offer(c, id, now))
            .await
            .map_err(AppError::InternalError)?;
    }
    // Sending is tried before it is turned on; a refusal leaves the account
    // added with sending off, and says why.
    let mut send_error = None;
    if input.send
        && let Err(e) = set_send(&svc, &session, &config, &smtp, &account, true, None).await
    {
        let detail = match &e {
            AppError::Coded { detail, .. } => detail.clone(),
            _ => None,
        };
        send_error = Some(serde_json::json!({ "code": e.error_code(), "message": e.message(), "detail": detail }));
    }
    svc.accounts_changed(&session.user_hash).await;
    let import = db::pool::with_user_db(&svc.db, &session.user_hash, move |c| crate::fetch::import::view(c, id, daily_bytes(), now))
        .await
        .unwrap_or(None);
    let mut body = serde_json::to_value(AccountView { import, ..view(account, 0, (0, None)) }).unwrap_or_default();
    body["send_error"] = send_error.unwrap_or(serde_json::Value::Null);
    Ok((axum::http::StatusCode::CREATED, Json(body)).into_response())
}

/// A new connected account: the identity of its address (created, or an
/// unlinked one with that address taken over) and a Google calendar
/// connection with the same address are linked to it.
pub async fn link_new_account(
    dbm: &db::pool::DbPoolManager,
    user_hash: &str,
    account: &FetchAccount,
    sender_name: &str,
) -> Result<Option<i64>, String> {
    let (id, email, name) = (account.id, account.username.clone(), sender_name.trim().chars().take(100).collect::<String>());
    let account_name = account.name.clone();
    let identity = db::pool::with_user_db(dbm, user_hash, move |c| {
        db::fetch_accounts::link_calendars(c)?;
        // Inbox mail addressed to it may be among the direct mail
        // (per-account inbox): classified again.
        crate::fetch::source::reclassify(c, &[&account_name])?;
        if !email.contains('@') {
            return Ok(None);
        }
        db::identities::ensure_account_identity(c, id, &email, &name).map(Some)
    })
    .await?;
    crate::realtime::sync::restart_source_backfill(user_hash);
    Ok(identity)
}

/// The SMTP settings for sending as `account`: its provider's server, else
/// one in the account's own domain (the autoconfig lookup's, or the IMAP
/// host with smtp. in front), checked by `account_smtp`.
pub async fn account_send_settings(
    account: &FetchAccount,
    identity_id: i64,
    asked: Option<(String, u16, String)>,
) -> Result<crate::smtp::identity::Settings, AppError> {
    // Providers (and OAuth sign-ins) have their server fixed: no lookup.
    let fixed = crate::smtp::identity::account_smtp(account, "", 0, "tls").ok();
    let guess = match (asked, fixed) {
        (_, Some(f)) => f,
        (Some(a), None) => a,
        (None, None) => {
            let looked_up = if account.auth == "password" && account.username.contains('@') {
                crate::fetch::autoconfig::lookup(&account.username).await.and_then(|r| r.smtp)
            } else {
                None
            };
            match looked_up {
                Some(s) => (s.host, s.port, s.security.to_string()),
                None => {
                    let host = account.host.strip_prefix("imap.").map(|h| format!("smtp.{h}")).unwrap_or_else(|| account.host.clone());
                    (host, 465, "tls".to_string())
                }
            }
        }
    };
    let security = if guess.2 == "starttls" { "starttls" } else { "tls" };
    let (host, port, security) = crate::smtp::identity::account_smtp(account, &guess.0, guess.1, security)?;
    Ok(crate::smtp::identity::Settings {
        identity_id,
        mode: "account".into(),
        account_id: Some(account.id),
        host,
        port,
        security,
        username: String::new(),
        password_enc: None,
    })
}

/// What turning an account's Send switch changed.
#[derive(Debug, Default, Serialize)]
pub struct SendOutcome {
    /// Addresses that now send through the account.
    pub updated: Vec<String>,
    /// The account's own addresses left alone because they already send
    /// another way (a custom server, another account): never overwritten.
    pub skipped: Vec<SkippedAddress>,
    /// Turning off: the addresses that sent through the account and now have
    /// no route of their own (the default server, if there is one).
    pub unrouted: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct SkippedAddress {
    pub email: String,
    /// The server it keeps sending through.
    pub via: String,
}

/// The account's Send switch: "this account's login may be used for
/// sending". On (tried first): the account's own addresses that have no
/// route yet (the default server), or already go through it, send through
/// it; an address with a route of its own (a custom server, another account)
/// is never overwritten, only reported. The identity of its address is made
/// when it has none. Off: every route through the account is removed (its own
/// addresses and any other routed through it); they are reported, so the UI
/// can ask first and flag them.
async fn set_send(
    svc: &Arc<FetchService>,
    session: &SessionState,
    config: &crate::config::AppConfig,
    smtp: &Arc<dyn crate::smtp::client::SmtpClient>,
    account: &FetchAccount,
    on: bool,
    asked: Option<(String, u16, String)>,
) -> Result<SendOutcome, AppError> {
    let user = session.user_hash.clone();
    let id = account.id;
    if !on {
        return db::pool::with_user_db(&svc.db, &user, move |c| {
            let routed = db::identities::routed_through(c, id)?;
            c.execute("DELETE FROM identity_smtp WHERE mode = 'account' AND account_id = ?1", [id])
                .map_err(|e| e.to_string())?;
            Ok(SendOutcome { unrouted: routed.into_iter().map(|r| r.email).collect(), ..Default::default() })
        })
        .await
        .map_err(AppError::InternalError);
    }
    if !config.identity_smtp_enabled {
        return Err(AppError::NotFound("Sending through other servers is turned off".into())
            .with_code(crate::smtp::identity::codes::DISABLED));
    }
    let mut own = db::pool::with_user_db(&svc.db, &user, move |c| db::identities::account_identity_routes(c, id))
        .await
        .map_err(AppError::InternalError)?;
    if own.is_empty() {
        link_new_account(&svc.db, &user, account, "").await.map_err(AppError::InternalError)?;
        own = db::pool::with_user_db(&svc.db, &user, move |c| db::identities::account_identity_routes(c, id))
            .await
            .map_err(AppError::InternalError)?;
        if own.is_empty() {
            return Err(invalid("username"));
        }
    }
    let mut outcome = SendOutcome::default();
    let mut identities = Vec::new();
    for (identity_id, email, route) in own {
        match route {
            Some((mode, via, host)) if !(mode == "account" && via == Some(id)) => {
                outcome.skipped.push(SkippedAddress { email, via: host });
            }
            _ => {
                identities.push(identity_id);
                outcome.updated.push(email);
            }
        }
    }
    let Some(&first) = identities.first() else {
        return Ok(outcome);
    };
    let settings = account_send_settings(account, first, asked).await?;
    // Log in once before it is saved.
    let ip = crate::smtp::identity::check_server(&settings.host, settings.port, config.fetch_allow_private_hosts).await?;
    let mut creds = crate::smtp::identity::credentials_from(&settings, &user, Some(svc.as_ref())).await?;
    crate::smtp::identity::pin(&mut creds, ip)?;
    smtp.test_login(&creds).await.map_err(super::send::send_error)?;
    db::pool::with_user_db(&svc.db, &user, move |c| {
        for identity_id in identities {
            let s = crate::smtp::identity::Settings { identity_id, ..settings.clone() };
            crate::smtp::identity::set(c, identity_id, Some(&s))?;
        }
        Ok(())
    })
    .await
    .map_err(AppError::InternalError)?;
    Ok(outcome)
}

#[derive(Debug, Deserialize)]
pub struct SendInput {
    pub enabled: bool,
    /// The outgoing server to try (e.g. from the autoconfig lookup); it is
    /// only used when it is the account's own (see `account_smtp`).
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub security: Option<String>,
}

/// `PUT /api/fetch-accounts/{id}/send`
pub async fn send(
    Extension(session): Extension<SessionState>,
    Extension(fetch): Fetch,
    Extension(config): Extension<Arc<crate::config::AppConfig>>,
    Extension(smtp): Extension<Arc<dyn crate::smtp::client::SmtpClient>>,
    Path(id): Path<i64>,
    Json(input): Json<SendInput>,
) -> Result<Response, AppError> {
    let svc = service(fetch)?;
    let account = svc.load(&session.user_hash, id).await?;
    let asked = input.host.filter(|h| !h.trim().is_empty()).map(|h| {
        let security = input.security.unwrap_or_else(|| "tls".into());
        let port = input.port.unwrap_or(if security == "starttls" { 587 } else { 465 });
        (h, port, security)
    });
    let outcome = set_send(&svc, &session, &config, &smtp, &account, input.enabled, asked).await?;
    Ok(Json(serde_json::json!({
        "send": input.enabled,
        "updated": outcome.updated,
        "skipped": outcome.skipped,
        "unrouted": outcome.unrouted,
    }))
    .into_response())
}

/// `PUT /api/fetch-accounts/{id}`: a new password or server is tried first.
/// `?time_zone=` as for the list, so the answer counts today the same way.
pub async fn update(
    Extension(session): Extension<SessionState>,
    Extension(fetch): Fetch,
    Path(id): Path<i64>,
    axum::extract::Query(zone): axum::extract::Query<ZoneQuery>,
    Json(input): Json<AccountInput>,
) -> Result<Response, AppError> {
    let svc = service(fetch)?;
    note(&svc, &session);
    let old = svc.load(&session.user_hash, id).await?;
    let mut f = fields(&svc, &input, &session.email)?;
    let mut new_password = input.password.as_deref().filter(|p| !p.is_empty()).map(str::to_string);
    if old.auth != "password" {
        // Signed in with OAuth: the server and login come from the provider.
        (f.host, f.port, f.security, f.username, f.auth) = (old.host.clone(), old.port, old.security.clone(), old.username.clone(), old.auth.clone());
        new_password = None;
    }
    let login_changed = new_password.is_some()
        || f.host != old.host
        || f.port != old.port
        || f.security != old.security
        || f.username != old.username;
    if login_changed {
        let login = login_from(&svc, &session.user_hash, &input, Some(id), &session.email).await?;
        try_login(&svc, &login).await?;
    }
    let sealed = new_password.map(|p| svc.seal_secret(&session.user_hash, id, p.as_bytes()));
    let now = crate::fetch::now();
    // Renamed: the cached mail it delivered follows (per-account inbox).
    let renamed = (crate::fetch::deliver::fetched_from_value(&old.name), crate::fetch::deliver::fetched_from_value(&f.name));
    // A new address or folder: the mail classified by its recipients is
    // classified again (after the rename, under the new name).
    let readdressed = !f.username.eq_ignore_ascii_case(&old.username)
        || f.deliver_folder.as_deref().filter(|d| !d.is_empty()) != old.deliver_folder.as_deref().filter(|d| !d.is_empty());
    // One write: the settings and the cached mail that follows them.
    db::pool::with_user_db(&svc.db, &session.user_hash, move |c| {
        db::write_atomic(c, |c| {
            db::fetch_accounts::update_account(c, id, &f, sealed.as_deref(), now)?;
            db::messages::rename_fetched_from(c, &renamed.0, &renamed.1)?;
            if readdressed {
                crate::fetch::source::reclassify(c, &[&renamed.1])?;
            }
            Ok(())
        })
    })
        .await
        .map_err(AppError::InternalError)?;
    if readdressed {
        crate::realtime::sync::restart_source_backfill(&session.user_hash);
    }
    svc.accounts_changed(&session.user_hash).await;
    let account = svc.load(&session.user_hash, id).await?;
    let daily = daily_bytes();
    let (today, nd, import, source_cleanup) = db::pool::with_user_db(&svc.db, &session.user_hash, move |c| {
        Ok((
            db::fetch_accounts::fetched_since(c, id, start_of_today(c, zone.time_zone.as_deref(), chrono::Utc::now())),
            db::fetch_accounts::not_delivered(c, id),
            crate::fetch::import::view(c, id, daily, now).unwrap_or(None),
            db::import_cleanup::get(c, id).unwrap_or(None),
        ))
    })
    .await
    .unwrap_or((0, (0, None), None, None));
    Ok(Json(AccountView { import, source_cleanup, ..view(account, today, nd) }).into_response())
}

/// `POST /api/fetch-accounts/{id}/import/estimate`: messages, size and days.
/// Gmail: All Mail (`kind` gmail; `FETCH_IMPORT_NO_ALL_MAIL` when it is
/// hidden); any other IMAP server: its folders, each with where it goes
/// here, its messages and whether it is chosen (`kind` folders).
pub async fn import_estimate(
    Extension(session): Extension<SessionState>,
    Extension(fetch): Fetch,
    Path(id): Path<i64>,
) -> Result<Response, AppError> {
    let svc = service(fetch)?;
    note(&svc, &session);
    Ok(Json(crate::fetch::import::estimate(&svc, &session.user_hash, id).await?).into_response())
}

/// `GET /api/fetch-accounts/{id}/import`: the import's progress (`null`: none).
pub async fn import_status(
    Extension(session): Extension<SessionState>,
    Extension(fetch): Fetch,
    Path(id): Path<i64>,
) -> Result<Response, AppError> {
    let svc = service(fetch)?;
    svc.load(&session.user_hash, id).await?;
    let (daily, now) = (svc.import_daily_bytes, crate::fetch::now());
    let v = db::pool::with_user_db(&svc.db, &session.user_hash, move |c| crate::fetch::import::view(c, id, daily, now))
        .await
        .map_err(AppError::InternalError)?;
    Ok(Json(v).into_response())
}

/// What `import/start` may say (an empty body: resume as it was).
#[derive(Debug, Deserialize, Default)]
pub struct ImportStartBody {
    /// Any IMAP server but Gmail: the source folders (as the estimate
    /// listed them) and whether each is to be imported; makes the job a
    /// folders import.
    #[serde(default)]
    pub folders: Option<Vec<ImportFolderChoice>>,
    /// Where the source's own folders go here (a folder name; none: at the top).
    #[serde(default)]
    pub prefix: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ImportFolderChoice {
    pub name: String,
    pub chosen: bool,
}

/// Most folders one start may list, and the longest prefix.
const MAX_IMPORT_FOLDERS: usize = 10_000;
const MAX_IMPORT_PREFIX: usize = 200;

/// `POST /api/fetch-accounts/{id}/import/start`: start, or resume after Stop;
/// with `folders`, the import of those folders (any IMAP server).
pub async fn import_start(
    Extension(session): Extension<SessionState>,
    Extension(fetch): Fetch,
    Path(id): Path<i64>,
    body: axum::body::Bytes,
) -> Result<Response, AppError> {
    let svc = service(fetch)?;
    note(&svc, &session);
    let body: ImportStartBody = if body.iter().all(u8::is_ascii_whitespace) {
        ImportStartBody::default()
    } else {
        serde_json::from_slice(&body).map_err(|_| AppError::BadRequest("Invalid request body".into()))?
    };
    let folders = match body.folders {
        Some(list) => {
            let prefix = body.prefix.map(|p| p.trim().to_string()).filter(|p| !p.is_empty());
            if list.len() > MAX_IMPORT_FOLDERS
                || list.iter().any(|f| f.name.is_empty() || f.name.len() > 1000 || f.name.chars().any(char::is_control))
                || prefix.as_ref().is_some_and(|p| p.len() > MAX_IMPORT_PREFIX || p.chars().any(char::is_control))
            {
                return Err(invalid("folders"));
            }
            Some(db::fetch_import::FolderChoices { folders: list.into_iter().map(|f| (f.name, f.chosen)).collect(), prefix })
        }
        None => None,
    };
    match folders {
        Some(f) => svc.import_start_with(&session.user_hash, id, Some(f)).await?,
        None => svc.import_start(&session.user_hash, id).await?,
    }
    import_status(Extension(session), Extension(Some(svc)), Path(id)).await
}

/// `POST /api/fetch-accounts/{id}/import/stop`: what was imported stays.
pub async fn import_stop(
    Extension(session): Extension<SessionState>,
    Extension(fetch): Fetch,
    Path(id): Path<i64>,
) -> Result<Response, AppError> {
    let svc = service(fetch)?;
    svc.load(&session.user_hash, id).await?;
    svc.import_stop(&session.user_hash, id).await?;
    import_status(Extension(session), Extension(Some(svc)), Path(id)).await
}

#[derive(Debug, Deserialize, Default)]
pub struct RemoveQuery {
    /// "keep" (default): the account's identity stays as an address of the
    /// mailbox here; "delete": it goes too.
    #[serde(default)]
    pub identity: Option<String>,
    /// "keep" (default): the Google calendar connection stays on its own;
    /// "disconnect": it is disconnected too.
    #[serde(default)]
    pub calendar: Option<String>,
    /// With `calendar=disconnect`: "keep" (default) keeps its Google task
    /// lists in Rave as lists of its own, "remove" forgets them in Rave.
    #[serde(default)]
    pub tasks: Option<String>,
    /// The same for its Google contacts.
    #[serde(default)]
    pub contacts: Option<String>,
}

/// `DELETE /api/fetch-accounts/{id}`: the ledger goes with it; mail already
/// fetched stays here.
pub async fn remove(
    Extension(session): Extension<SessionState>,
    Extension(fetch): Fetch,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Path(id): Path<i64>,
    axum::extract::Query(q): axum::extract::Query<RemoveQuery>,
) -> Result<Response, AppError> {
    let svc = service(fetch)?;
    let identities = match q.identity.as_deref() {
        None | Some("keep") => db::fetch_accounts::IdentityChoice::Keep,
        Some("delete") => db::fetch_accounts::IdentityChoice::Delete,
        Some(_) => return Err(invalid("identity")),
    };
    let disconnect = match q.calendar.as_deref() {
        None | Some("keep") => false,
        Some("disconnect") => true,
        Some(_) => return Err(invalid("calendar")),
    };
    let keep_tasks = match q.tasks.as_deref() {
        None | Some("keep") => true,
        Some("remove") => false,
        Some(_) => return Err(invalid("tasks")),
    };
    let keep_contacts = match q.contacts.as_deref() {
        None | Some("keep") => true,
        Some("remove") => false,
        Some(_) => return Err(invalid("contacts")),
    };
    let gone = svc.load(&session.user_hash, id).await?.name;
    if disconnect {
        let calendars = db::pool::with_user_db(&svc.db, &session.user_hash, move |c| {
            let mut st = c.prepare("SELECT id FROM google_accounts WHERE fetch_account_id = ?1").map_err(|e| e.to_string())?;
            let ids = st.query_map([id], |r| r.get::<_, i64>(0)).map_err(|e| e.to_string())?;
            ids.collect::<Result<Vec<i64>, _>>().map_err(|e| e.to_string())
        })
        .await
        .map_err(AppError::InternalError)?;
        if let Some(g) = crate::calendar::google::global() {
            for cal in calendars {
                // The mail sign-in goes too, so the grant may be revoked.
                let keep = crate::calendar::google::Keep { tasks: keep_tasks, contacts: keep_contacts };
                g.disconnect_keeping(&pool, &session.user_hash, cal, id, keep).await.map_err(AppError::InternalError)?;
            }
        }
    }
    let (deleted, unrouted) = db::pool::with_user_db(&svc.db, &session.user_hash, move |c| {
        // Addresses that send through the account and stay: they lose their
        // route (the default server, if this server has one).
        let unrouted: Vec<String> = db::identities::routed_through(c, id)?
            .into_iter()
            .filter(|r| !(identities == db::fetch_accounts::IdentityChoice::Delete && r.owner == Some(id) && !r.is_default))
            .map(|r| r.email)
            .collect();
        // A Microsoft calendar borrows the account's sign-in: it goes too.
        crate::calendar::graph_accounts::delete_for_account(c, id)?;
        let deleted = db::fetch_accounts::delete_account_with(c, id, identities)?;
        // Its inbox mail is classified again: what Rave fetched keeps the
        // account through its header, the rest becomes direct mail (or
        // another account's).
        if deleted {
            crate::fetch::source::reclassify(c, &[&gone])?;
        }
        Ok((deleted, unrouted))
    })
    .await
    .map_err(AppError::InternalError)?;
    if !deleted {
        return Err(AppError::NotFound("No such account".into()));
    }
    crate::realtime::sync::restart_source_backfill(&session.user_hash);
    svc.accounts_changed(&session.user_hash).await;
    Ok(Json(serde_json::json!({ "deleted": true, "unrouted": unrouted })).into_response())
}

/// `POST /api/fetch-accounts/{id}/fetch`
pub async fn fetch_now(
    Extension(session): Extension<SessionState>,
    Extension(fetch): Fetch,
    Path(id): Path<i64>,
) -> Result<Response, AppError> {
    let svc = service(fetch)?;
    note(&svc, &session);
    let report = svc.fetch_now(&session.user_hash, id).await?;
    Ok(Json(report).into_response())
}

#[derive(Debug, Deserialize)]
pub struct CleanupInput {
    /// Keep this many days (default: the account's setting, else 7).
    #[serde(default)]
    pub days: Option<u32>,
    /// Move the messages; false only previews.
    #[serde(default)]
    pub execute: bool,
    /// Only the deletions mirrored to the source, not the cleanup by age.
    #[serde(default)]
    pub mirror_only: bool,
}

/// `POST /api/fetch-accounts/{id}/cleanup`
pub async fn cleanup(
    Extension(session): Extension<SessionState>,
    Extension(fetch): Fetch,
    Path(id): Path<i64>,
    Json(input): Json<CleanupInput>,
) -> Result<Response, AppError> {
    let svc = service(fetch)?;
    note(&svc, &session);
    let account = svc.load(&session.user_hash, id).await?;
    let days = input.days.or(account.cleanup_days).unwrap_or(7);
    if days == 0 || days > 3650 {
        return Err(invalid("days"));
    }
    let days = (!input.mirror_only).then_some(days);
    let plan = svc.cleanup_now(&session.user_hash, id, days, input.execute).await?;
    Ok(Json(plan).into_response())
}

/// `GET /api/fetch-accounts/{id}/trash-folders`: lists the folders at the source.
pub async fn trash_folders(
    Extension(session): Extension<SessionState>,
    Extension(fetch): Fetch,
    Path(id): Path<i64>,
) -> Result<Response, AppError> {
    let svc = service(fetch)?;
    note(&svc, &session);
    Ok(Json(svc.trash_choices(&session.user_hash, id).await?).into_response())
}

#[derive(Debug, Deserialize)]
pub struct TrashFolderInput {
    /// The folder's IMAP name at the source; null forgets the pick.
    #[serde(default)]
    pub folder: Option<String>,
}

/// `PUT /api/fetch-accounts/{id}/trash-folder`
pub async fn set_trash_folder(
    Extension(session): Extension<SessionState>,
    Extension(fetch): Fetch,
    Path(id): Path<i64>,
    Json(input): Json<TrashFolderInput>,
) -> Result<Response, AppError> {
    let svc = service(fetch)?;
    note(&svc, &session);
    let folder = input.folder.filter(|f| !f.is_empty());
    if folder.as_ref().is_some_and(|f| f.len() > 1000 || f.chars().any(char::is_control)) {
        return Err(invalid("folder"));
    }
    let picked = svc.pick_trash(&session.user_hash, id, folder).await?;
    Ok(Json(serde_json::json!({ "trash_folder": picked })).into_response())
}

#[derive(Debug, Deserialize)]
pub struct ColourInput {
    /// "auto", "none" or a colour name (see `AccountView::colour`).
    pub colour: String,
}

/// `PUT /api/fetch-accounts/{id}/colour`: the colour of the account's dot in the inbox.
pub async fn set_colour(
    Extension(session): Extension<SessionState>,
    Extension(fetch): Fetch,
    services: super::AppServices,
    Path(id): Path<i64>,
    Json(input): Json<ColourInput>,
) -> Result<Response, AppError> {
    // Only the database: also the public demo's example accounts (fetching off there).
    if !services.config.demo.mode {
        service(fetch)?;
    }
    if !db::fetch_accounts::colour::valid(&input.colour) {
        return Err(invalid("colour"));
    }
    let value = input.colour.clone();
    let found = db::pool::with_user_db(&services.db_pool_manager, &session.user_hash, move |c| db::fetch_accounts::set_colour(c, id, &value))
        .await
        .map_err(|e| AppError::InternalError(format!("Database error: {e}")))?;
    if !found {
        return Err(FetchError::new(codes::INVALID, "No such account").into());
    }
    Ok(Json(serde_json::json!({ "colour": input.colour })).into_response())
}

/// `GET /api/fetch-accounts/{id}/import/source-cleanup`: the preview (changes nothing).
pub async fn source_cleanup_view(
    Extension(session): Extension<SessionState>,
    Extension(fetch): Fetch,
    Path(id): Path<i64>,
) -> Result<Response, AppError> {
    let svc = service(fetch)?;
    Ok(Json(crate::fetch::source_cleanup::view(&svc, &session.user_hash, id).await?).into_response())
}

#[derive(Debug, Deserialize)]
pub struct SourceCleanupInput {
    /// Folders here whose verified imported messages go at the source.
    pub folders: Vec<String>,
    /// The preview's `token`: the verified messages the user saw.
    pub token: String,
}

/// `POST /api/fetch-accounts/{id}/import/source-cleanup/start`: the confirmed batch.
pub async fn source_cleanup_start(
    Extension(session): Extension<SessionState>,
    Extension(fetch): Fetch,
    Path(id): Path<i64>,
    Json(input): Json<SourceCleanupInput>,
) -> Result<Response, AppError> {
    let svc = service(fetch)?;
    note(&svc, &session);
    if input.folders.is_empty() || input.folders.len() > 1000 {
        return Err(invalid("folders"));
    }
    if input.token.is_empty() || input.token.len() > 64 {
        return Err(invalid("token"));
    }
    svc.source_cleanup_start(&session.user_hash, id, input.folders, input.token).await?;
    source_cleanup_view(Extension(session), Extension(Some(svc)), Path(id)).await
}

/// `POST /api/fetch-accounts/{id}/import/source-cleanup/stop`: the rest stays at the source.
pub async fn source_cleanup_stop(
    Extension(session): Extension<SessionState>,
    Extension(fetch): Fetch,
    Path(id): Path<i64>,
) -> Result<Response, AppError> {
    let svc = service(fetch)?;
    svc.load(&session.user_hash, id).await?;
    svc.source_cleanup_stop(&session.user_hash, id).await?;
    source_cleanup_view(Extension(session), Extension(Some(svc)), Path(id)).await
}

#[derive(Debug, Deserialize)]
pub struct AutoconfigQuery {
    pub email: String,
}

/// `GET /api/fetch-accounts/autoconfig?email=`
pub async fn autoconfig(
    Extension(fetch): Fetch,
    axum::extract::Query(q): axum::extract::Query<AutoconfigQuery>,
) -> Result<Response, AppError> {
    service(fetch)?;
    let found = crate::fetch::autoconfig::lookup(&q.email).await.ok_or_else(|| invalid("email"))?;
    Ok(Json(found).into_response())
}

const OAUTH_BACK: &str = "#/settings/accounts";

/// `POST /api/fetch-accounts/oauth/{provider}/start`: the sign-in page to open,
/// with the form's options carried in the state.
pub async fn oauth_start(
    Extension(session): Extension<SessionState>,
    Extension(fetch): Fetch,
    Extension(config): Extension<Arc<crate::config::AppConfig>>,
    Path(provider): Path<String>,
    axum::extract::Query(app): axum::extract::Query<super::oauth_bounce::AppQuery>,
    super::SecureCookies(secure): super::SecureCookies,
    Json(options): Json<crate::fetch::oauth::Options>,
) -> Result<Response, AppError> {
    let svc = service(fetch)?;
    note(&svc, &session);
    if options.cleanup_days.is_some_and(|d| d == 0 || d > 3650) || options.backfill_days.is_some_and(|d| d == 0 || d > 365) {
        return Err(invalid("days"));
    }
    if deliver_folder(options.deliver_folder.as_deref()).is_none() {
        return Err(invalid("deliver_folder"));
    }
    let (url, cookie_val) = svc.oauth_start(&provider, &session.user_hash, &session.email, options, app.is_app())?;
    // Lax, so it comes back with the provider's top-level redirect.
    let secure = if secure { " Secure;" } else { "" };
    let base = config.base_path.clone().unwrap_or_default();
    let cookie = format!(
        "{}={cookie_val}; HttpOnly;{secure} SameSite=Lax; Path={base}/api; Max-Age={}",
        crate::fetch::oauth::NONCE_COOKIE,
        crate::fetch::oauth::STATE_TTL_SECS
    );
    let mut res = Json(serde_json::json!({ "url": url })).into_response();
    if let Ok(v) = axum::http::HeaderValue::from_str(&cookie) {
        res.headers_mut().insert(axum::http::header::SET_COOKIE, v);
    }
    Ok(res)
}

#[derive(Deserialize)]
pub struct OAuthCallback {
    pub code: Option<String>,
    pub state: Option<String>,
    pub error: Option<String>,
    /// `1`: the app reloaded this callback in its WebView after a bounce.
    #[serde(default)]
    pub from_app: Option<String>,
}

pub(crate) fn cookie_value(headers: &axum::http::HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(axum::http::header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|kv| kv.trim().strip_prefix(&format!("{name}=")).map(str::to_string))
}

/// Finish a sign-in and send the browser back to Settings → Other accounts
/// with the outcome (`?fetch_oauth=connected|cancelled|expired|failed|imap`).
pub async fn oauth_finish(
    fetch: Option<Arc<FetchService>>,
    config: &crate::config::AppConfig,
    q: OAuthCallback,
    headers: &axum::http::HeaderMap,
    secure: bool,
) -> Response {
    let base = config.base_path.clone().unwrap_or_default();
    let secure = if secure { " Secure;" } else { "" };
    // The nonce and PKCE verifier are single-use: the cookie goes on the way back.
    let clear = format!("{}=; HttpOnly;{secure} SameSite=Lax; Path={base}/api; Max-Age=0", crate::fetch::oauth::NONCE_COOKIE);
    let back = |status: &str| {
        (
            axum::http::StatusCode::SEE_OTHER,
            [
                (axum::http::header::LOCATION, format!("{base}/mail?fetch_oauth={status}{OAUTH_BACK}")),
                (axum::http::header::SET_COOKIE, clear.clone()),
            ],
        )
            .into_response()
    };
    let Some(svc) = fetch else { return back("unavailable") };
    let cookie = cookie_value(headers, crate::fetch::oauth::NONCE_COOKIE);
    // Started in the app and back in its Custom Tab (no cookie of this
    // sign-in here): hand it to the app, which loads it in its WebView.
    // Never when the app already reloaded it (`from_app=1`): no loop.
    if let Some(state) = q.state.as_deref()
        && !super::oauth_bounce::is_from_app(q.from_app.as_deref())
        && svc.oauth_verify_state(state, cookie.as_deref()).is_none()
        && let Some(st) = svc.oauth_open_state(state).filter(|st| st.app)
        && let Some(p) = svc.provider(&st.provider)
    {
        return super::oauth_bounce::bounce(&p.redirect_uri, q.code.as_deref(), q.error.as_deref(), state);
    }
    if q.error.is_some() {
        return back("cancelled");
    }
    let (Some(code), Some(state)) = (q.code, q.state) else { return back("failed") };
    let Some((st, verifier)) = svc.oauth_verify_state(&state, cookie.as_deref()) else { return back("expired") };
    match connect_oauth(&svc, &st, &code, &verifier).await {
        Ok(()) => back("connected"),
        Err(e) => {
            tracing::warn!(provider = %st.provider, error = %e, "Other accounts: OAuth sign-in failed");
            back(match e.code {
                codes::AUTH_FAILED => "imap",
                codes::TOO_MANY => "limit",
                _ => "failed",
            })
        }
    }
}

/// Exchange the code, check that IMAP accepts the token, and save the
/// account (or the new sign-in of one already there).
async fn connect_oauth(svc: &Arc<FetchService>, st: &crate::fetch::oauth::State, code: &str, verifier: &str) -> Result<(), FetchError> {
    let p = svc.provider(&st.provider).ok_or_else(|| FetchError::new(codes::INVALID, "not set up"))?.clone();
    let (email, refresh, access, expires_in) = svc.oauth_exchange(&st.provider, code, verifier, st.options.calendar).await?;
    // Calendar turned on for an account: the sign-in must be that account.
    if st.options.calendar
        && p.id == "microsoft"
        && let Some(hint) = st.options.login_hint.as_deref().filter(|h| h.contains('@'))
        && !hint.trim().eq_ignore_ascii_case(&email)
    {
        return Err(FetchError::new(codes::INVALID, "Signed in as another account than the one Calendar was turned on for"));
    }
    let login = RemoteLogin {
        host: p.imap_host.to_string(),
        port: p.imap_port,
        security: Security::Tls,
        username: email.clone(),
        password: access.clone(),
        xoauth2: true,
    };
    try_login(svc, &login).await?;
    let o = st.options.clone();
    let f = AccountFields {
        name: if o.name.trim().is_empty() { email.clone() } else { o.name.trim().chars().take(100).collect() },
        host: p.imap_host.to_string(),
        port: p.imap_port,
        security: "tls".into(),
        username: email.clone(),
        auth: p.id.to_string(),
        fetch_spam: o.fetch_spam,
        enabled: o.receive && !svc.is_own_mailbox(&st.login, &email),
        apply_filters: o.apply_filters,
        cleanup_days: o.cleanup_days,
        backfill_days: o.backfill_days,
        local_login: st.login.clone(),
        deliver_folder: deliver_folder(o.deliver_folder.as_deref()).flatten(),
        // Off for a new sign-in; one signing in again keeps its settings.
        mirror_deletes: None,
    };
    let seal = svc.sealer(&st.user);
    let now = crate::fetch::now();
    let user = st.user.clone();
    let refresh_for_calendar = refresh.clone();
    let max_accounts = svc.max_accounts;
    let id = db::pool::with_user_db(&svc.db, &user, move |c| {
        let existing = db::fetch_accounts::list_accounts(c)?
            .into_iter()
            .find(|a| a.auth == f.auth && a.username.eq_ignore_ascii_case(&f.username));
        match existing {
            // Signed in again (e.g. after revoking access): keep its settings.
            Some(a) => {
                c.execute(
                    "UPDATE fetch_accounts SET password_enc = ?2, updated_at = ?3 WHERE id = ?1",
                    rusqlite::params![a.id, seal(a.id, refresh.as_bytes()), now],
                )
                .map_err(|e| e.to_string())?;
                Ok(Ok(a.id))
            }
            None if db::fetch_accounts::list_accounts(c)?.len() as u32 >= max_accounts => Ok(Err(())),
            None => db::fetch_accounts::insert_account_sealed(c, &f, |id| seal(id, refresh.as_bytes()), now).map(Ok),
        }
    })
    .await
    .map_err(|e| FetchError::new(codes::PROTOCOL, &e))?
    .map_err(|()| FetchError::new(codes::TOO_MANY, "You have as many other accounts as this server allows").with_detail(max_accounts.to_string()))?;
    svc.cache_token(&user, id, &access, expires_in);
    tracing::info!(provider = p.id, "Other accounts: account signed in with OAuth");
    if o.import_whole {
        db::pool::with_user_db(&svc.db, &user, move |c| db::fetch_import::offer(c, id, now))
            .await
            .map_err(|e| FetchError::new(codes::PROTOCOL, &e))?;
    }
    // The services chosen before signing in: the identity, sending, the calendar.
    let account = svc.load(&user, id).await?;
    let identity = link_new_account(&svc.db, &user, &account, &o.sender_name)
        .await
        .map_err(|e| FetchError::new(codes::PROTOCOL, &e))?;
    if o.send
        && let Some(identity_id) = identity
    {
        // The provider's own server, with the token just checked against IMAP.
        let settings = account_send_settings(&account, identity_id, None)
            .await
            .map_err(|e| FetchError::new(codes::PROTOCOL, &e.to_string()))?;
        db::pool::with_user_db(&svc.db, &user, move |c| crate::smtp::identity::set(c, identity_id, Some(&settings)))
            .await
            .map_err(|e| FetchError::new(codes::PROTOCOL, &e))?;
    }
    if o.calendar
        && p.id == "google"
        && let Some(g) = crate::calendar::google::global()
    {
        let g = Arc::clone(g);
        let tokens = crate::calendar::google::SignInTokens { refresh: refresh_for_calendar, access: access.clone(), expires_in };
        match g.adopt(&svc.db, &user, &email, &tokens, id).await {
            Ok(()) => {
                let (db, user) = (Arc::clone(&svc.db), user.clone());
                tokio::spawn(async move {
                    if let Err(e) = g.sync_user(&db, &user).await {
                        tracing::warn!(error = %e, "First Google calendar sync failed");
                    }
                });
            }
            Err(e) => tracing::warn!(error = %e, "Accounts: keeping the calendar of a Google sign-in failed"),
        }
    }
    // Microsoft: Graph calendar access was granted with this sign-in.
    if o.calendar
        && p.id == "microsoft"
        && let Some(g) = crate::calendar::graph_accounts::global()
        && let Err(e) = g.connect(&user, id, &email).await
    {
        tracing::warn!(error = %e, "Accounts: turning on the Microsoft calendar failed");
    }
    svc.accounts_changed(&user).await;
    Ok(())
}

/// `GET /api/fetch-accounts/oauth/microsoft/callback` (no session: the user
/// comes from the sealed state).
pub async fn oauth_callback(
    Extension(fetch): Fetch,
    Extension(config): Extension<Arc<crate::config::AppConfig>>,
    super::SecureCookies(secure): super::SecureCookies,
    axum::extract::Query(q): axum::extract::Query<OAuthCallback>,
    headers: axum::http::HeaderMap,
) -> Response {
    oauth_finish(fetch, &config, q, &headers, secure).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{DateTime, Utc};
    use db::fetch_accounts::{insert_account, ledger_insert, AccountFields, LedgerEntry};

    fn at(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    fn ts(s: &str) -> i64 {
        at(s).timestamp()
    }

    /// Start of the day at `now` (an RFC 3339 UTC time) in `zone`, nothing saved.
    fn day(zone: &str, now: &str) -> i64 {
        start_of_day(Some(zone), None, at(now))
    }

    /// Server time: what the cutoff falls back to without any zone.
    fn server_day(now: DateTime<Utc>) -> i64 {
        first_instant(&chrono::Local, now.with_timezone(&chrono::Local).date_naive()).unwrap()
    }

    #[test]
    fn east_of_utc_the_day_starts_the_evening_before_in_utc() {
        // Stockholm in January is UTC+1: its midnight is 23:00 UTC.
        assert_eq!(day("Europe/Stockholm", "2026-01-14T23:00:00Z"), ts("2026-01-14T23:00:00Z"));
        assert_eq!(day("Europe/Stockholm", "2026-01-15T22:59:59Z"), ts("2026-01-14T23:00:00Z"));
        // A second before local midnight: still the day before.
        assert_eq!(day("Europe/Stockholm", "2026-01-14T22:59:59Z"), ts("2026-01-13T23:00:00Z"));
        assert_eq!(day("Asia/Tokyo", "2026-01-15T10:00:00Z"), ts("2026-01-14T15:00:00Z"));
    }

    #[test]
    fn west_of_utc_the_day_starts_after_midnight_utc() {
        // New York in January is UTC-5: 7 PM local is already tomorrow in UTC.
        assert_eq!(day("America/New_York", "2026-01-16T00:05:00Z"), ts("2026-01-15T05:00:00Z"));
        assert_eq!(day("America/New_York", "2026-01-16T04:59:59Z"), ts("2026-01-15T05:00:00Z"));
        assert_eq!(day("America/New_York", "2026-01-16T05:00:00Z"), ts("2026-01-16T05:00:00Z"));
    }

    #[test]
    fn a_23_hour_day_when_clocks_go_forward() {
        // New York, 8 March 2026: 02:00 EST becomes 03:00 EDT.
        let start = day("America/New_York", "2026-03-08T12:00:00Z");
        let next = day("America/New_York", "2026-03-09T12:00:00Z");
        assert_eq!(start, ts("2026-03-08T05:00:00Z"));
        assert_eq!(next, ts("2026-03-09T04:00:00Z"));
        assert_eq!(next - start, 23 * 3600);
        // The last second of the short day still belongs to it.
        assert_eq!(day("America/New_York", "2026-03-09T03:59:59Z"), start);
    }

    #[test]
    fn a_25_hour_day_when_clocks_go_back() {
        // New York, 1 November 2026: 02:00 EDT becomes 01:00 EST.
        let start = day("America/New_York", "2026-11-01T12:00:00Z");
        let next = day("America/New_York", "2026-11-02T12:00:00Z");
        assert_eq!(start, ts("2026-11-01T04:00:00Z"));
        assert_eq!(next, ts("2026-11-02T05:00:00Z"));
        assert_eq!(next - start, 25 * 3600);
        assert_eq!(day("America/New_York", "2026-11-02T04:59:59Z"), start);
    }

    #[test]
    fn a_skipped_midnight_starts_the_day_at_the_first_local_time_there_is() {
        // Santiago, 6 September 2026: 00:00 -04 becomes 01:00 -03, so the
        // day starts at 01:00 local.
        assert_eq!(day("America/Santiago", "2026-09-06T12:00:00Z"), ts("2026-09-06T04:00:00Z"));
        assert_eq!(day("America/Santiago", "2026-09-05T12:00:00Z"), ts("2026-09-05T04:00:00Z"));
    }

    #[test]
    fn without_a_usable_zone_the_saved_one_then_server_time() {
        let now = at("2026-01-15T20:00:00Z");
        let tokyo = ts("2026-01-15T15:00:00Z");
        // The browser's zone wins over the saved one.
        assert_eq!(start_of_day(Some("America/New_York"), Some("Asia/Tokyo"), now), ts("2026-01-15T05:00:00Z"));
        // Missing, empty or unknown: the saved zone.
        assert_eq!(start_of_day(None, Some("Asia/Tokyo"), now), tokyo);
        assert_eq!(start_of_day(Some(""), Some("Asia/Tokyo"), now), tokyo);
        assert_eq!(start_of_day(Some("Mars/Olympus"), Some("Asia/Tokyo"), now), tokyo);
        // Nothing usable at all: server time, as before.
        assert_eq!(start_of_day(None, None, now), server_day(now));
        assert_eq!(start_of_day(Some("Mars/Olympus"), None, now), server_day(now));
        assert_eq!(start_of_day(Some("Mars/Olympus"), Some("Not/AZone"), now), server_day(now));
    }

    fn account(c: &rusqlite::Connection) -> i64 {
        let f = AccountFields {
            name: "Work".into(),
            host: "imap.example.com".into(),
            port: 993,
            security: "tls".into(),
            username: "me@example.com".into(),
            auth: "password".into(),
            fetch_spam: false,
            enabled: true,
            apply_filters: true,
            cleanup_days: None,
            backfill_days: None,
            local_login: "me@example.com".into(),
            deliver_folder: None,
            mirror_deletes: None,
        };
        insert_account(c, &f, b"x", 1).unwrap()
    }

    fn fetched(c: &rusqlite::Connection, id: i64, key: &str, at: &str) {
        let e = LedgerEntry {
            account_id: id,
            remote_folder: "INBOX".into(),
            remote_uid: 1,
            uid_validity: 1,
            message_key: key.into(),
            size: 100,
            fetched_at: ts(at),
            result: "append".into(),
        };
        assert!(ledger_insert(c, &e).unwrap());
    }

    #[test]
    fn counts_mail_fetched_since_the_users_midnight() {
        let c = db::pool::open_test_db();
        let id = account(&c);
        // New York in January: local midnight is 05:00 UTC.
        fetched(&c, id, "<before@x>", "2026-01-15T04:59:59Z");
        fetched(&c, id, "<midnight@x>", "2026-01-15T05:00:00Z");
        fetched(&c, id, "<evening@x>", "2026-01-16T00:05:00Z");
        let count = |zone: Option<&str>, now: &str| db::fetch_accounts::fetched_since(&c, id, start_of_today(&c, zone, at(now)));
        // 7:05 PM local, after midnight UTC: the day has not turned yet.
        assert_eq!(count(Some("America/New_York"), "2026-01-16T00:10:00Z"), 2);
        // Just after local midnight: a new day.
        assert_eq!(count(Some("America/New_York"), "2026-01-16T05:00:01Z"), 0);
        // No zone from the browser: the one the calendar saved.
        db::calendar::remember_time_zone(&c, Some("America/New_York")).unwrap();
        assert_eq!(count(None, "2026-01-16T00:10:00Z"), 2);
        assert_eq!(count(Some("Mars/Olympus"), "2026-01-16T00:10:00Z"), 2);
        // A browser zone beats the saved one: Tokyo's day began at 15:00 UTC.
        assert_eq!(count(Some("Asia/Tokyo"), "2026-01-16T00:10:00Z"), 1);
    }
}
