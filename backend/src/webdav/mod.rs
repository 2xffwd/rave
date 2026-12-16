//! Files over WebDAV (issue #119): `/dav/files/` is the top of the user's
//! *My files*, for Finder, Explorer, GNOME Files, Dolphin, davfs2, rclone and
//! the file apps of phones. Class 1 and 2 (`DAV: 1, 2`).
//!
//! - **Off** (404) unless `FILES_ENABLED`, and always in `DEMO_MODE`.
//! - **Auth:** HTTP Basic, the user name is the Rave login and the password an
//!   app password (an app token with [`SCOPE_FILES_WEBDAV`], made in
//!   Settings → Security → *Files on your computer*), never the account
//!   password, so two-step verification holds. Failures count in the app
//!   tokens' per-address limiter (429 once over). No cookies, so no CSRF.
//! - **Files' rules hold:** names (`files::names`), the quota (507), the
//!   largest upload (413), the user's upload slots (503), `FILES_DIR`. A save
//!   is a new version; `If-Match` with an older etag keeps the save as a
//!   conflict version and answers 412, as the web app's save does. DELETE
//!   puts in the trash. A move or copy over an existing file is a new version
//!   of it (desktop apps save by moving a temporary file over the original).
//!   Clients' scratch files ([`scratch`]: `.DS_Store`, `._x`, `~$x`, fresh
//!   `*.tmp`) keep no versions and skip the trash.
//! - **ETags** are the files' version etags; folders have none.
//! - **Locks** ([`locks`]) are in memory, per user; the `If` header is
//!   evaluated (412) and a write to a locked resource without its token is 423.
//! - Dead properties are not stored: PROPPATCH answers 200 for properties
//!   outside `DAV:` (Windows sets its file times) and 403 for `DAV:` ones.
//!
//! [`SCOPE_FILES_WEBDAV`]: crate::auth::app_tokens::SCOPE_FILES_WEBDAV

pub mod locks;
pub mod path;
pub mod scratch;
pub mod xml;


use std::net::IpAddr;
use std::sync::Arc;
use std::time::Instant;

use axum::body::Body;
use axum::extract::Request;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::Extension;
use base64::Engine;
use rusqlite::Connection;

use crate::auth::app_tokens::{self, AppTokenState, BearerRefusal, VerifiedToken};
use crate::auth::session::SessionState;
use crate::files::db::{self as fdb, FileRow, FilesError, NewContent, OnExisting};
use crate::files::{kinds, names, store};
use crate::routes::{AppServices, ClientIp};
use locks::{List, Lock};
use xml::{Name, Propfind};

/// Who made a version over WebDAV (`file_versions.created_by`).
pub const CREATED_BY: &str = "webdav";
/// The realm in the Basic challenge.
const REALM: &str = "Basic realm=\"Rave Files\", charset=\"UTF-8\"";
/// Largest XML request body (PROPFIND, PROPPATCH, LOCK).
const MAX_XML: usize = 256 * 1024;
/// A PROPFIND answer with more entries than this is sent in parts as it is
/// written (chunked), so a large folder's answer is never one string.
const STREAM_BATCH: usize = 200;
/// Most bytes a PROPFIND answer may spend writing again the names of
/// properties not found (once per entry): over it, 507. A client asking for
/// a dozen unknown names in a folder of 100 000 files stays below it.
const MAX_ECHO: usize = 64 * 1024 * 1024;
const ALLOW: &str = "OPTIONS, GET, HEAD, PUT, DELETE, PROPFIND, PROPPATCH, MKCOL, COPY, MOVE, LOCK, UNLOCK";
/// What sandboxes anything served here, should a browser render it.
const SANDBOX: &str = "default-src 'none'; sandbox";

/// Whether `path` (below `BASE_PATH`) is WebDAV's.
pub fn is_dav_path(path: &str) -> bool {
    path == "/dav" || path.starts_with("/dav/")
}

/// Every request below `/dav`.
pub async fn handle(
    services: AppServices,
    Extension(tokens): Extension<Arc<AppTokenState>>,
    ClientIp(ip): ClientIp,
    req: Request,
) -> Response {
    let mut res = dispatch(services, tokens, ip, req).await;
    let h = res.headers_mut();
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(SANDBOX));
    if !h.contains_key(header::CACHE_CONTROL) {
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-cache"));
    }
    res
}

async fn dispatch(services: AppServices, tokens: Arc<AppTokenState>, ip: IpAddr, req: Request) -> Response {
    let config = services.config.clone();
    if !config.files_enabled || config.demo.mode {
        return StatusCode::NOT_FOUND.into_response();
    }
    let path = req.uri().path().to_string();
    if req.method() == Method::OPTIONS {
        return options();
    }
    let token = match authenticate(&services, &tokens, ip, req.headers()).await {
        Ok(t) => t,
        Err(res) => return res,
    };
    let session = session_for(&token, &services.config);
    let base = config.base_path.as_deref().unwrap_or_default().trim_end_matches('/').to_string();
    let Some(names) = path::segments(&path) else {
        // `/dav/` itself: one collection, `files/`, so a client pointed here finds it.
        if (path == "/dav" || path == "/dav/") && req.method().as_str() == "PROPFIND" {
            return dav_root(&base, req.headers());
        }
        return StatusCode::NOT_FOUND.into_response();
    };
    let ctx = Ctx { services, session, base, names };
    if let Err(e) = crate::routes::files::store_for(&ctx.services, &ctx.session).await {
        return e.into_response();
    }
    let result = match req.method().as_str() {
        "PROPFIND" => ctx.propfind(req).await,
        "PROPPATCH" => ctx.proppatch(req).await,
        "GET" | "HEAD" => ctx.get(req).await,
        "PUT" => ctx.put(req).await,
        "MKCOL" => ctx.mkcol(req).await,
        "DELETE" => ctx.delete(req).await,
        "COPY" => ctx.copy_move(req, false).await,
        "MOVE" => ctx.copy_move(req, true).await,
        "LOCK" => ctx.lock(req).await,
        "UNLOCK" => ctx.unlock(req).await,
        _ => Err(Fail::new(StatusCode::METHOD_NOT_ALLOWED)),
    };
    result.unwrap_or_else(Fail::into_response)
}

fn options() -> Response {
    let mut res = StatusCode::OK.into_response();
    let h = res.headers_mut();
    h.insert("dav", HeaderValue::from_static("1, 2"));
    h.insert("ms-author-via", HeaderValue::from_static("DAV"));
    h.insert(header::ALLOW, HeaderValue::from_static(ALLOW));
    h.insert(header::CONTENT_LENGTH, HeaderValue::from_static("0"));
    res
}

fn challenge() -> Response {
    let mut res = StatusCode::UNAUTHORIZED.into_response();
    res.headers_mut().insert(header::WWW_AUTHENTICATE, HeaderValue::from_static(REALM));
    res
}

/// `(user, password)` of a Basic `Authorization` header.
fn basic(headers: &HeaderMap) -> Option<(String, String)> {
    let raw = headers.get(header::AUTHORIZATION)?.to_str().ok()?.trim();
    let (scheme, rest) = raw.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("basic") || rest.len() > 1024 {
        return None;
    }
    let bytes = base64::engine::general_purpose::STANDARD.decode(rest.trim()).ok()?;
    let text = String::from_utf8(bytes).ok()?;
    let (user, pass) = text.split_once(':')?;
    Some((user.to_string(), pass.to_string()))
}

/// The app password of a request: genuine, a WebDAV one, for the user named.
/// A request without credentials is a client asking for the challenge (not
/// counted as a failure); a wrong or unparsable one counts.
async fn authenticate(services: &AppServices, state: &AppTokenState, ip: IpAddr, headers: &HeaderMap) -> Result<VerifiedToken, Response> {
    if !headers.contains_key(header::AUTHORIZATION) {
        return Err(challenge());
    }
    let creds = basic(headers);
    let password = creds.as_ref().map(|(_, p)| p.trim()).filter(|p| !p.is_empty());
    let token = match app_tokens::verify_token(password, ip, state, &services.server_db, &services.db_pool_manager).await {
        Ok(t) => t,
        Err(BearerRefusal::RateLimited) => {
            let mut res = StatusCode::TOO_MANY_REQUESTS.into_response();
            res.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from_static("600"));
            return Err(res);
        }
        Err(_) => return Err(challenge()),
    };
    // Genuine, but not an app password (a badge or agent token): refused, not counted.
    if !app_tokens::is_webdav(&token.scope) {
        return Err(challenge());
    }
    // The user name must be the token's login: a password typed for another
    // account is a mistake to tell, not to let through.
    let user = creds.map(|(u, _)| u).unwrap_or_default();
    if !user.trim().eq_ignore_ascii_case(token.login.trim()) {
        state.limiter.fail(ip);
        return Err(challenge());
    }
    // Never create a database for a user directory that is not there.
    if !services.db_pool_manager.has_user_db(&token.user_hash) {
        return Err(StatusCode::FORBIDDEN.into_response());
    }
    crate::routes::badge::touch(&services.server_db, &token.id).await;
    Ok(token)
}

/// The account id of the session a WebDAV request runs as.
pub const ACCOUNT_PREFIX: &str = "dav:";

fn session_for(token: &VerifiedToken, config: &crate::config::AppConfig) -> SessionState {
    SessionState {
        account_id: format!("{ACCOUNT_PREFIX}{}", token.id),
        email: token.login.clone(),
        password: String::new(),
        user_hash: token.user_hash.clone(),
        imap_host: config.imap_host.clone().unwrap_or_default(),
        imap_port: config.imap_port,
        imap_tls: config.tls_enabled,
        smtp_host: config.smtp_host.clone().unwrap_or_default(),
        smtp_port: config.smtp_port,
        smtp_tls: config.tls_enabled,
        last_accessed: Instant::now(),
        timeout_override: None,
        // Folder names of mail are never shown here.
        folder_key: [0u8; 32],
        // An app password is not a sign-in: never counts as two-step verified.
        auth_method: crate::auth::session::AuthMethod::Password,
    }
}

fn dav_root(base: &str, headers: &HeaderMap) -> Response {
    let depth = headers.get("depth").and_then(|v| v.to_str().ok()).unwrap_or("1").trim().to_string();
    let collection = "<D:resourcetype><D:collection/></D:resourcetype>".to_string();
    let mut responses = vec![xml::Response { href: format!("{base}/dav/"), found: vec![collection.clone()], missing: vec![], other: vec![] }];
    if depth != "0" {
        responses.push(xml::Response {
            href: format!("{base}{}/", path::FILES),
            found: vec![collection, "<D:displayname>files</D:displayname>".into()],
            missing: vec![],
            other: vec![],
        });
    }
    multistatus(xml::multistatus(&responses))
}

fn multistatus(body: String) -> Response {
    let mut res = (StatusCode::MULTI_STATUS, body).into_response();
    res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/xml; charset=utf-8"));
    res
}

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

/// A refusal: a status, and an XML `error` body for a precondition.
#[derive(Debug)]
struct Fail {
    status: StatusCode,
    body: Option<String>,
    retry_after: bool,
    /// `body` is plain text, not an XML `error`.
    plain: bool,
}

impl Fail {
    fn new(status: StatusCode) -> Self {
        Fail { status, body: None, retry_after: false, plain: false }
    }

    fn with(status: StatusCode, body: String) -> Self {
        Fail { status, body: Some(body), retry_after: false, plain: false }
    }

    /// A refusal with a plain-text explanation.
    fn text(status: StatusCode, text: &'static str) -> Self {
        Fail { status, body: Some(text.to_string()), retry_after: false, plain: true }
    }

    fn into_response(self) -> Response {
        let mut res = match self.body {
            Some(b) => {
                let mut r = (self.status, b).into_response();
                let ct = if self.plain { "text/plain; charset=utf-8" } else { "application/xml; charset=utf-8" };
                r.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(ct));
                r
            }
            None => self.status.into_response(),
        };
        if self.retry_after {
            res.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from_static("5"));
        }
        res
    }
}

impl From<FilesError> for Fail {
    fn from(e: FilesError) -> Self {
        Fail::new(match e {
            FilesError::NotFound | FilesError::Trashed => StatusCode::NOT_FOUND,
            FilesError::BadName(_) => StatusCode::BAD_REQUEST,
            FilesError::Exists(_) => StatusCode::CONFLICT,
            FilesError::NotAFolder => StatusCode::CONFLICT,
            FilesError::Cycle => StatusCode::FORBIDDEN,
            FilesError::NotInTrash => StatusCode::CONFLICT,
            FilesError::OverQuota => StatusCode::INSUFFICIENT_STORAGE,
            FilesError::TooLarge => StatusCode::PAYLOAD_TOO_LARGE,
            FilesError::Db(e) => {
                tracing::warn!(error = %e, "WebDAV: database error");
                StatusCode::INTERNAL_SERVER_ERROR
            }
        })
    }
}

impl From<crate::error::AppError> for Fail {
    fn from(e: crate::error::AppError) -> Self {
        Fail::new(e.into_response().status())
    }
}

type Res = Result<Response, Fail>;

// ---------------------------------------------------------------------------
// Resolving paths
// ---------------------------------------------------------------------------

/// What a path names.
#[derive(Debug, Clone)]
enum Node {
    /// The top of My files.
    Root,
    Item(FileRow),
    /// Nothing there yet; its folder is `parent` (`None`: the top).
    Missing { parent: Option<i64>, name: String },
    /// A folder on the way is missing, or is a file.
    NoParent,
}

impl Node {
    fn etag(&self) -> Option<String> {
        match self {
            Node::Item(f) if !f.is_folder() => Some(f.etag.clone()),
            _ => None,
        }
    }

    fn exists(&self) -> bool {
        matches!(self, Node::Root | Node::Item(_))
    }
}

fn resolve(c: &Connection, names: &[String]) -> fdb::R<Node> {
    let mut at = None;
    for (i, n) in names.iter().enumerate() {
        let last = i + 1 == names.len();
        match fdb::child_named(c, at, n)? {
            Some(f) if last => return Ok(Node::Item(f)),
            Some(f) if f.is_folder() => at = Some(f.id),
            Some(_) => return Ok(Node::NoParent),
            None if last => return Ok(Node::Missing { parent: at, name: n.clone() }),
            None => return Ok(Node::NoParent),
        }
    }
    Ok(Node::Root)
}

fn header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok()).map(str::trim)
}

/// The etag in an `If-Match` (`*` as is).
fn if_match(headers: &HeaderMap) -> Option<String> {
    let raw = header(headers, "if-match")?;
    let raw = raw.strip_prefix("W/").unwrap_or(raw);
    Some(raw.trim_matches('"').to_string()).filter(|s| !s.is_empty())
}

fn http_date(ts: i64) -> String {
    chrono::DateTime::from_timestamp(ts, 0).unwrap_or_default().format("%a, %d %b %Y %H:%M:%S GMT").to_string()
}

fn parse_http_date(raw: &str) -> Option<i64> {
    chrono::NaiveDateTime::parse_from_str(raw.trim(), "%a, %d %b %Y %H:%M:%S GMT").ok().map(|d| d.and_utc().timestamp())
}

async fn read_xml(body: Body) -> Result<Vec<u8>, Fail> {
    axum::body::to_bytes(body, MAX_XML).await.map(|b| b.to_vec()).map_err(|_| Fail::new(StatusCode::PAYLOAD_TOO_LARGE))
}

/// A request's `Depth` (`None`: absent).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Depth {
    Zero,
    One,
    Infinity,
}

fn depth(headers: &HeaderMap) -> Result<Option<Depth>, Fail> {
    match header(headers, "depth") {
        None => Ok(None),
        Some("0") => Ok(Some(Depth::Zero)),
        Some("1") => Ok(Some(Depth::One)),
        Some(d) if d.eq_ignore_ascii_case("infinity") => Ok(Some(Depth::Infinity)),
        Some(_) => Err(Fail::new(StatusCode::BAD_REQUEST)),
    }
}

// ---------------------------------------------------------------------------
// A request
// ---------------------------------------------------------------------------

struct Ctx {
    services: AppServices,
    session: SessionState,
    /// `BASE_PATH` without a trailing `/` (empty without one).
    base: String,
    /// The request path's names below the files root.
    names: Vec<String>,
}

/// One entry of a PROPFIND answer.
struct Entry {
    href: String,
    /// `None`: the files root.
    row: Option<FileRow>,
}

impl Ctx {
    fn user(&self) -> &str {
        &self.session.user_hash
    }

    async fn db<T: Send + 'static>(&self, f: impl FnOnce(&Connection) -> fdb::R<T> + Send + 'static) -> Result<T, Fail> {
        crate::db::pool::with_user_db(&self.services.db_pool_manager, &self.session.user_hash, move |c| Ok(f(c)))
            .await
            .map_err(|e| {
                tracing::warn!(error = %e, "WebDAV: database unavailable");
                Fail::new(StatusCode::INTERNAL_SERVER_ERROR)
            })?
            .map_err(Fail::from)
    }

    async fn resolve(&self, names: &[String]) -> Result<Node, Fail> {
        let names = names.to_vec();
        self.db(move |c| resolve(c, &names)).await
    }

    fn href(&self, names: &[String], collection: bool) -> String {
        path::href(&self.base, names, collection)
    }

    fn key(&self) -> String {
        path::key(&self.names)
    }

    async fn publish(&self, folders: Vec<i64>, ids: Vec<i64>) {
        crate::routes::files::publish(&self.services, &self.session, folders, ids).await;
    }

    /// The `If` header checked (412 when it does not hold), and its lists
    /// (for the lock tokens it submits).
    async fn check_if(&self, headers: &HeaderMap, node: &Node) -> Result<Vec<List>, Fail> {
        let Some(raw) = header(headers, "if") else { return Ok(Vec::new()) };
        let lists = locks::parse_if(raw).map_err(|_| Fail::new(StatusCode::BAD_REQUEST))?;
        let mut any = false;
        for list in &lists {
            let state = match &list.resource {
                None => locks::State { etag: node.etag(), tokens: self.tokens_on(&self.key()) },
                Some(uri) => {
                    let names = path::local_path(uri, &self.base).and_then(path::segments);
                    match names {
                        Some(names) => {
                            let n = self.resolve(&names).await?;
                            locks::State { etag: n.etag(), tokens: self.tokens_on(&path::key(&names)) }
                        }
                        None => locks::State::default(),
                    }
                }
            };
            if locks::holds(list, &state) {
                any = true;
                break;
            }
        }
        if !any {
            return Err(Fail::new(StatusCode::PRECONDITION_FAILED));
        }
        Ok(lists)
    }

    fn tokens_on(&self, key: &str) -> Vec<String> {
        locks::global().covering(self.user(), key).into_iter().map(|l| l.token).collect()
    }

    /// A write to `names` (and below it with `tree`) needs the tokens of the
    /// locks on it in `If`; a change of what a folder holds (`member`) also
    /// those of a depth-0 lock on the folder. 423 otherwise.
    fn check_locks(&self, names: &[String], tree: bool, member: bool, lists: &[List]) -> Result<(), Fail> {
        let key = path::key(names);
        let all = locks::global();
        let mut held = if tree { all.in_tree(self.user(), &key) } else { all.covering(self.user(), &key) };
        if member && !names.is_empty() {
            let parent = path::key(&names[..names.len() - 1]);
            held.extend(all.covering(self.user(), &parent).into_iter().filter(|l| l.key == parent && !l.infinite));
        }
        let submitted = locks::submitted(lists);
        if let Some(l) = held.iter().find(|l| !submitted.contains(&l.token)) {
            return Err(Fail::with(StatusCode::LOCKED, xml::error("lock-token-submitted", std::slice::from_ref(&l.root))));
        }
        Ok(())
    }

    // -----------------------------------------------------------------------
    // PROPFIND, PROPPATCH
    // -----------------------------------------------------------------------

    async fn propfind(&self, req: Request) -> Res {
        let depth = match depth(req.headers())? {
            Some(Depth::Infinity) => return Err(Fail::with(StatusCode::FORBIDDEN, xml::error("propfind-finite-depth", &[]))),
            Some(d) => d,
            // RFC 4918 says infinity; clients that leave it out mean one level.
            None => Depth::One,
        };
        let body = read_xml(req.into_body()).await?;
        let wanted = xml::propfind(&body).map_err(|e| match e {
            xml::BadPropfind::Invalid => Fail::new(StatusCode::BAD_REQUEST),
            xml::BadPropfind::TooMany => Fail::text(StatusCode::BAD_REQUEST, "Too many properties: a PROPFIND may ask for at most 100\n"),
        })?;
        let node = self.resolve(&self.names).await?;
        let mut entries = Vec::new();
        let parent_id = match &node {
            Node::Root => {
                entries.push(Entry { href: self.href(&[], true), row: None });
                Some(None)
            }
            Node::Item(f) => {
                entries.push(Entry { href: self.href(&self.names, f.is_folder()), row: Some(f.clone()) });
                f.is_folder().then_some(Some(f.id))
            }
            _ => return Err(Fail::new(StatusCode::NOT_FOUND)),
        };
        if depth == Depth::One
            && let Some(parent) = parent_id
        {
            let children = self.db(move |c| children(c, parent)).await?;
            for f in children {
                let mut names = self.names.clone();
                names.push(f.name.clone());
                entries.push(Entry { href: self.href(&names, f.is_folder()), row: Some(f) });
            }
        }
        // Each name asked for may come back empty in every entry's 404
        // propstat: bound what that may add up to.
        let echoed: usize = match &wanted {
            Propfind::Props(list) | Propfind::All(list) => list.iter().map(|n| n.empty().len()).sum(),
            Propfind::Names => 0,
        };
        if echoed.saturating_mul(entries.len()) > MAX_ECHO {
            return Err(Fail::text(StatusCode::INSUFFICIENT_STORAGE, "The answer would be too large: ask for fewer properties, or with Depth: 0\n"));
        }
        let quota = match &wanted {
            Propfind::Props(p) if p.iter().any(|n| n.is_dav() && n.local.starts_with("quota-")) => Some(self.quota().await?),
            _ => None,
        };
        let (user, base) = (self.user().to_string(), self.base.clone());
        let write = move |out: &mut String, e: &Entry| {
            let key = path::key(&e.href_names(&base));
            let held = locks::global().covering(&user, &key);
            xml::write_response(out, &props(e, &wanted, &held, quota));
        };
        if entries.len() <= STREAM_BATCH {
            let mut out = String::from(xml::MULTISTATUS_OPEN);
            for e in &entries {
                write(&mut out, e);
            }
            out.push_str(xml::MULTISTATUS_CLOSE);
            return Ok(multistatus(out));
        }
        // A large folder: written a batch of entries at a time, as the
        // client reads it.
        use futures::StreamExt;
        let parts = futures::stream::iter(entries).chunks(STREAM_BATCH).map(move |batch| {
            let mut out = String::new();
            for e in &batch {
                write(&mut out, e);
            }
            out
        });
        let body = futures::stream::once(async { xml::MULTISTATUS_OPEN.to_string() })
            .chain(parts)
            .chain(futures::stream::once(async { xml::MULTISTATUS_CLOSE.to_string() }))
            .map(|s| Ok::<_, std::convert::Infallible>(axum::body::Bytes::from(s)));
        let mut res = (StatusCode::MULTI_STATUS, Body::from_stream(body)).into_response();
        res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/xml; charset=utf-8"));
        Ok(res)
    }

    /// `(used, available)` bytes; available `None` without a quota.
    async fn quota(&self) -> Result<(u64, Option<u64>), Fail> {
        let quota = crate::routes::files::quota(&self.services, &self.session).await?;
        let used = self.db(|c| fdb::usage(c).map(|u| u.used)).await?;
        Ok((used, quota.map(|q| q.saturating_sub(used))))
    }

    async fn proppatch(&self, req: Request) -> Res {
        let node = self.resolve(&self.names).await?;
        if !node.exists() {
            return Err(Fail::new(StatusCode::NOT_FOUND));
        }
        let lists = self.check_if(req.headers(), &node).await?;
        self.check_locks(&self.names, false, false, &lists)?;
        let body = read_xml(req.into_body()).await?;
        let names = xml::proppatch(&body).map_err(|_| Fail::new(StatusCode::BAD_REQUEST))?;
        // Nothing is stored. A DAV: property is protected (403) and then
        // every other fails with it (424: PROPPATCH is all or nothing);
        // others are taken and dropped (Windows sets its file times).
        let (protected, rest): (Vec<Name>, Vec<Name>) = names.into_iter().partition(Name::is_dav);
        let other = if protected.is_empty() {
            vec![("HTTP/1.1 200 OK", rest)]
        } else {
            vec![("HTTP/1.1 403 Forbidden", protected), ("HTTP/1.1 424 Failed Dependency", rest)]
        };
        let is_folder = matches!(&node, Node::Root) || matches!(&node, Node::Item(f) if f.is_folder());
        let r = xml::Response { href: self.href(&self.names, is_folder), found: vec![], missing: vec![], other };
        Ok(multistatus(xml::multistatus(&[r])))
    }

    // -----------------------------------------------------------------------
    // GET, HEAD
    // -----------------------------------------------------------------------

    async fn get(&self, req: Request) -> Res {
        let head = req.method() == Method::HEAD;
        let node = self.resolve(&self.names).await?;
        let f = match node {
            Node::Item(f) if !f.is_folder() => f,
            Node::Root | Node::Item(_) => return self.listing(&node, head).await,
            _ => return Err(Fail::new(StatusCode::NOT_FOUND)),
        };
        let headers = req.headers();
        if let Some(m) = if_match(headers)
            && m != "*"
            && m != f.etag
        {
            return Err(Fail::new(StatusCode::PRECONDITION_FAILED));
        }
        let not_modified = match header(headers, "if-none-match") {
            Some(inm) => crate::routes::files::etag_listed(inm, &f.etag, true),
            None => header(headers, "if-modified-since").and_then(parse_http_date).is_some_and(|since| f.modified_at <= since),
        };
        if not_modified {
            let mut res = StatusCode::NOT_MODIFIED.into_response();
            set_etag(res.headers_mut(), &f.etag);
            return Ok(res);
        }
        let store = crate::routes::files::store_for(&self.services, &self.session).await?;
        let (id, vid) = (f.id, f.current_version_id);
        let v = self.db(move |c| fdb::version(c, id, vid.ok_or(FilesError::NotFound)?)).await?;
        let path = store.blob_path(&v.sha256);
        let range_ok = match header(headers, "if-range") {
            Some(ir) => ir.starts_with('"') && crate::routes::files::etag_listed(ir, &f.etag, false),
            None => true,
        };
        let mut inner = Request::builder().method(if head { Method::HEAD } else { Method::GET }).uri("/");
        if range_ok && let Some(range) = headers.get(header::RANGE) {
            inner = inner.header(header::RANGE, range);
        }
        let inner = inner.body(Body::empty()).map_err(|_| Fail::new(StatusCode::INTERNAL_SERVER_ERROR))?;
        let res = tower::ServiceExt::oneshot(tower_http::services::ServeFile::new(&path), inner).await.unwrap_or_else(|e| match e {});
        if res.status() == StatusCode::NOT_FOUND {
            tracing::error!(file = id, "WebDAV: a version's blob is missing");
            return Err(Fail::new(StatusCode::INTERNAL_SERVER_ERROR));
        }
        let mut res = res.map(Body::new);
        let h = res.headers_mut();
        let ct = HeaderValue::from_str(&f.mime).ok().filter(|_| !f.mime.is_empty()).unwrap_or(HeaderValue::from_static("application/octet-stream"));
        h.insert(header::CONTENT_TYPE, ct);
        if let Ok(v) = HeaderValue::from_str(&http_date(f.modified_at)) {
            h.insert(header::LAST_MODIFIED, v);
        }
        if let Ok(v) = HeaderValue::from_str(&crate::routes::messages::inline_image::disposition("attachment", &f.name)) {
            h.insert(header::CONTENT_DISPOSITION, v);
        }
        set_etag(h, &f.etag);
        Ok(res)
    }

    /// A folder's names as plain text (a browser that opens the URL).
    async fn listing(&self, node: &Node, head: bool) -> Res {
        let parent = match node {
            Node::Item(f) => Some(f.id),
            _ => None,
        };
        let items = self.db(move |c| children(c, parent)).await?;
        let text: String = items.iter().map(|f| format!("{}{}\n", f.name, if f.is_folder() { "/" } else { "" })).collect();
        let len = text.len();
        let mut res = if head { Body::empty().into_response() } else { text.into_response() };
        res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain; charset=utf-8"));
        res.headers_mut().insert(header::CONTENT_LENGTH, HeaderValue::from(len));
        Ok(res)
    }

    // -----------------------------------------------------------------------
    // PUT
    // -----------------------------------------------------------------------

    async fn put(&self, req: Request) -> Res {
        let (parts, body) = req.into_parts();
        let headers = &parts.headers;
        // A partial PUT would replace the file with the part (RFC 7231 §4.3.4).
        if headers.contains_key(header::CONTENT_RANGE) {
            return Err(Fail::new(StatusCode::BAD_REQUEST));
        }
        let node = self.resolve(&self.names).await?;
        match &node {
            Node::Root => return Err(Fail::new(StatusCode::METHOD_NOT_ALLOWED)),
            Node::Item(f) if f.is_folder() => return Err(Fail::new(StatusCode::METHOD_NOT_ALLOWED)),
            Node::NoParent => return Err(Fail::new(StatusCode::CONFLICT)),
            _ => {}
        }
        let lists = self.check_if(headers, &node).await?;
        self.check_locks(&self.names, false, !node.exists(), &lists)?;
        let expected = if_match(headers);
        match &node {
            Node::Item(_) if header(headers, "if-none-match") == Some("*") => return Err(Fail::new(StatusCode::PRECONDITION_FAILED)),
            Node::Missing { .. } if expected.is_some() => return Err(Fail::new(StatusCode::PRECONDITION_FAILED)),
            Node::Missing { name, .. } => {
                names::clean_name(name).map_err(|_| Fail::new(StatusCode::BAD_REQUEST))?;
            }
            _ => {}
        }
        let sent_type = header(headers, "content-type").map(str::to_string);
        let (status, f) = self.save(node, body.into_data_stream(), expected, sent_type.as_deref()).await?;
        let mut res = status.into_response();
        set_etag(res.headers_mut(), &f.etag);
        Ok(res)
    }

    /// Stage `body` and make it the file `node` names: a new file, or a new
    /// version of the one there (a conflict version, and 412, when
    /// `expected` names an older one).
    async fn save<S, E>(&self, node: Node, body: S, expected: Option<String>, sent_type: Option<&str>) -> Result<(StatusCode, FileRow), Fail>
    where
        S: futures::Stream<Item = Result<axum::body::Bytes, E>> + Unpin,
        E: std::fmt::Display,
    {
        let services = &self.services;
        let store = crate::routes::files::store_for(services, &self.session).await?;
        let quota = crate::routes::files::quota(services, &self.session).await?;
        let used = self.db(|c| fdb::usage(c).map(|u| u.used)).await?;
        let room = quota.map(|q| q.saturating_sub(used)).unwrap_or(u64::MAX);
        let Some(mut slot) = store::begin_upload(&store) else {
            return Err(Fail { retry_after: true, ..Fail::new(StatusCode::SERVICE_UNAVAILABLE) });
        };
        let staged = store::stage(&store, body, crate::files::max_upload_bytes(&services.config), room, &mut slot).await.map_err(|e| match e {
            store::StageError::TooLarge => Fail::new(StatusCode::PAYLOAD_TOO_LARGE),
            store::StageError::OverQuota => Fail::new(StatusCode::INSUFFICIENT_STORAGE),
            store::StageError::Body(_) => Fail::new(StatusCode::BAD_REQUEST),
            store::StageError::Io(e) => {
                tracing::error!(error = %e, "WebDAV: could not store an upload");
                Fail::new(StatusCode::INTERNAL_SERVER_ERROR)
            }
        })?;
        let lock = store::lock(self.user());
        let held = lock.lock().await;
        let sha = staged.sha256.clone();
        let size = staged.size;
        crate::routes::files::place(&store, staged).await?;
        let now = crate::files::now();
        let result = match node {
            Node::Item(existing) => {
                let content = NewContent { sha256: sha.clone(), size, mime: existing.mime.clone(), created_by: CREATED_BY.into(), note: None, source: String::new() };
                let id = existing.id;
                let metadata = scratch::kind(&existing.name) == scratch::Scratch::Metadata;
                self.db(move |c| {
                    fdb::tx(c, |c| {
                        let f = fdb::get_live(c, id)?;
                        let conflict = expected.as_deref().is_some_and(|e| e != "*" && e != f.etag);
                        if conflict {
                            let (f, v) = fdb::add_version(c, id, &content, None, true, quota, now)?;
                            if let Some(base) = expected.as_deref().and_then(|e| version_by_etag(c, id, e)) {
                                c.execute("UPDATE file_versions SET base_version_id = ?2 WHERE id = ?1", rusqlite::params![v, base])?;
                            }
                            return Ok((StatusCode::PRECONDITION_FAILED, f, false, Vec::new()));
                        }
                        // A client's scratch file: its content replaced, no history.
                        if metadata && let Some((f, _, gone)) = fdb::replace_all_versions(c, id, &content, CREATED_BY, quota, now)? {
                            return Ok((StatusCode::NO_CONTENT, f, false, gone));
                        }
                        if let Some((f, _)) = fdb::replace_placeholder(c, id, &content, quota, now)? {
                            return Ok((StatusCode::NO_CONTENT, f, false, Vec::new()));
                        }
                        let (f, _) = fdb::add_version(c, id, &content, f.current_version_id, false, quota, now)?;
                        Ok((StatusCode::NO_CONTENT, f, false, Vec::new()))
                    })
                })
                .await
            }
            Node::Missing { parent, name } => {
                let mime = kinds::mime_for(&name, sent_type);
                let content = NewContent { sha256: sha.clone(), size, mime, created_by: CREATED_BY.into(), note: None, source: "upload".into() };
                self.db(move |c| {
                    // Made by another request meanwhile: a new version of it.
                    let (f, new) = fdb::add_file(c, parent, &name, &content, OnExisting::Version, quota, now)?;
                    Ok((if new { StatusCode::CREATED } else { StatusCode::NO_CONTENT }, f, new, Vec::new()))
                })
                .await
            }
            Node::Root | Node::NoParent => Err(Fail::new(StatusCode::CONFLICT)),
        };
        slot.settle();
        let (status, f, new, gone) = match result {
            Ok(r) => r,
            Err(e) => {
                crate::routes::files::forget_unused_blob(services, &self.session, &store, &sha).await;
                return Err(e);
            }
        };
        if !gone.is_empty() {
            let _ = tokio::task::spawn_blocking(move || store::remove_blobs(&store, &gone)).await;
        }
        drop(held);
        let stats = services.db_pool_manager.stats();
        if new {
            stats.file_uploaded(self.user(), size, true);
        } else {
            stats.file_changed(self.user(), false);
        }
        self.publish(vec![f.parent_id.unwrap_or(0)], vec![f.id]).await;
        if status == StatusCode::PRECONDITION_FAILED {
            return Err(Fail::new(StatusCode::PRECONDITION_FAILED));
        }
        Ok((status, f))
    }

    // -----------------------------------------------------------------------
    // MKCOL, DELETE
    // -----------------------------------------------------------------------

    async fn mkcol(&self, req: Request) -> Res {
        let (parts, body) = req.into_parts();
        let node = self.resolve(&self.names).await?;
        let (parent, name) = match node.clone() {
            Node::Missing { parent, name } => (parent, name),
            Node::NoParent => return Err(Fail::new(StatusCode::CONFLICT)),
            _ => return Err(Fail::new(StatusCode::METHOD_NOT_ALLOWED)),
        };
        let lists = self.check_if(&parts.headers, &node).await?;
        self.check_locks(&self.names, false, true, &lists)?;
        // No body types are known: one with a body is refused (RFC 4918 §9.3).
        let bytes = axum::body::to_bytes(body, 1024).await.map_err(|_| Fail::new(StatusCode::UNSUPPORTED_MEDIA_TYPE))?;
        if !bytes.is_empty() {
            return Err(Fail::new(StatusCode::UNSUPPORTED_MEDIA_TYPE));
        }
        let now = crate::files::now();
        let f = self
            .db(move |c| fdb::create_folder(c, parent, &name, now))
            .await
            .map_err(|e| if e.status == StatusCode::CONFLICT { Fail::new(StatusCode::METHOD_NOT_ALLOWED) } else { e })?;
        self.publish(vec![f.parent_id.unwrap_or(0)], vec![f.id]).await;
        Ok(StatusCode::CREATED.into_response())
    }

    async fn delete(&self, req: Request) -> Res {
        let node = self.resolve(&self.names).await?;
        let f = match &node {
            Node::Item(f) => f.clone(),
            Node::Root => return Err(Fail::new(StatusCode::FORBIDDEN)),
            _ => return Err(Fail::new(StatusCode::NOT_FOUND)),
        };
        if f.is_folder() && matches!(depth(req.headers())?, Some(Depth::Zero | Depth::One)) {
            return Err(Fail::new(StatusCode::BAD_REQUEST));
        }
        let lists = self.check_if(req.headers(), &node).await?;
        self.check_locks(&self.names, true, true, &lists)?;
        let (id, now) = (f.id, crate::files::now());
        let kind = if f.is_folder() { scratch::Scratch::No } else { scratch::kind(&f.name) };
        let created_at = f.created_at;
        // Into the trash, with what is inside; a client's scratch file is
        // deleted for good instead.
        let gone = self
            .db(move |c| {
                fdb::tx(c, |c| {
                    if throwaway(c, id, kind, created_at, now)? {
                        return fdb::purge(c, &[id]).map(Some);
                    }
                    fdb::trash(c, id, now).map(|_| None)
                })
            })
            .await?;
        locks::global().forget_tree(self.user(), &self.key());
        let mut touched = vec![f.parent_id.unwrap_or(0)];
        match gone {
            Some(gone) if !gone.is_empty() => {
                let store = crate::routes::files::store_for(&self.services, &self.session).await?;
                let lock = store::lock(self.user());
                let _held = lock.lock().await;
                let _ = tokio::task::spawn_blocking(move || store::remove_blobs(&store, &gone)).await;
            }
            Some(_) => {}
            None => touched.push(crate::routes::files::TRASH),
        }
        self.publish(touched, vec![id]).await;
        Ok(StatusCode::NO_CONTENT.into_response())
    }

    // -----------------------------------------------------------------------
    // COPY, MOVE
    // -----------------------------------------------------------------------

    async fn copy_move(&self, req: Request, moving: bool) -> Res {
        let headers = req.headers();
        let dest_names = header(headers, "destination")
            .ok_or(Fail::new(StatusCode::BAD_REQUEST))
            .and_then(|d| path::local_path(d, &self.base).ok_or(Fail::new(StatusCode::BAD_GATEWAY)))
            .and_then(|p| path::segments(p).ok_or(Fail::new(StatusCode::BAD_GATEWAY)))?;
        let overwrite = match header(headers, "overwrite") {
            None => true,
            Some(o) if o.eq_ignore_ascii_case("T") => true,
            Some(o) if o.eq_ignore_ascii_case("F") => false,
            Some(_) => return Err(Fail::new(StatusCode::BAD_REQUEST)),
        };
        let node = self.resolve(&self.names).await?;
        let src = match &node {
            Node::Item(f) => f.clone(),
            Node::Root => return Err(Fail::new(StatusCode::FORBIDDEN)),
            _ => return Err(Fail::new(StatusCode::NOT_FOUND)),
        };
        let depth = depth(headers)?;
        // A collection moves whole; it copies whole, or without what is in it (depth 0).
        if src.is_folder() && (if moving { depth.is_some_and(|d| d != Depth::Infinity) } else { depth == Some(Depth::One) }) {
            return Err(Fail::new(StatusCode::BAD_REQUEST));
        }
        if dest_names.is_empty() {
            return Err(Fail::new(StatusCode::FORBIDDEN));
        }
        let dest = self.resolve(&dest_names).await?;
        let lists = self.check_if(headers, &node).await?;
        if moving {
            self.check_locks(&self.names, true, true, &lists)?;
        }
        self.check_locks(&dest_names, true, true, &lists)?;
        let now = crate::files::now();
        let name = dest_names.last().cloned().unwrap_or_default();
        let src_id = src.id;
        let (status, touched) = match dest {
            Node::NoParent => return Err(Fail::new(StatusCode::CONFLICT)),
            Node::Root => return Err(Fail::new(StatusCode::FORBIDDEN)),
            // The same item: a move that only changes the case of the name.
            Node::Item(d) if d.id == src_id => {
                if !moving || d.name == name {
                    return Err(Fail::new(StatusCode::FORBIDDEN));
                }
                let f = self.db(move |c| fdb::rename_move(c, src_id, Some(&name), None, now)).await?;
                (StatusCode::CREATED, vec![f.parent_id.unwrap_or(0)])
            }
            Node::Item(_) if !overwrite => return Err(Fail::new(StatusCode::PRECONDITION_FAILED)),
            // A file over a file: a new version of the destination.
            Node::Item(d) if !d.is_folder() && !src.is_folder() => {
                let (dest_id, dest_parent) = (d.id, d.parent_id.unwrap_or(0));
                let gone = self
                    .db(move |c| {
                        fdb::tx(c, |c| {
                            fdb::version_from(c, dest_id, src_id, CREATED_BY, now)?;
                            if moving { fdb::retire_moved(c, src_id, now) } else { Ok(Vec::new()) }
                        })
                    })
                    .await?;
                if !gone.is_empty() {
                    let store = crate::routes::files::store_for(&self.services, &self.session).await?;
                    let lock = store::lock(self.user());
                    let _held = lock.lock().await;
                    let _ = tokio::task::spawn_blocking(move || store::remove_blobs(&store, &gone)).await;
                }
                (StatusCode::NO_CONTENT, vec![dest_parent, src.parent_id.unwrap_or(0), crate::routes::files::TRASH])
            }
            // Anything else over something: that goes to the trash first.
            Node::Item(d) => {
                let parent = d.parent_id;
                let dest_id = d.id;
                let f = self
                    .db(move |c| {
                        fdb::tx(c, |c| {
                            fdb::trash(c, dest_id, now)?;
                            place(c, src_id, parent, &name, moving, depth == Some(Depth::Zero), now)
                        })
                    })
                    .await?;
                (StatusCode::NO_CONTENT, vec![f.parent_id.unwrap_or(0), src.parent_id.unwrap_or(0), crate::routes::files::TRASH])
            }
            Node::Missing { parent, name } => {
                let f = self.db(move |c| place(c, src_id, parent, &name, moving, depth == Some(Depth::Zero), now)).await?;
                (StatusCode::CREATED, vec![f.parent_id.unwrap_or(0), src.parent_id.unwrap_or(0)])
            }
        };
        if moving {
            locks::global().forget_tree(self.user(), &self.key());
        }
        self.publish(touched, vec![src_id]).await;
        Ok(status.into_response())
    }

    // -----------------------------------------------------------------------
    // LOCK, UNLOCK
    // -----------------------------------------------------------------------

    async fn lock(&self, req: Request) -> Res {
        let (parts, body) = req.into_parts();
        let headers = &parts.headers;
        let node = self.resolve(&self.names).await?;
        if matches!(node, Node::NoParent) {
            return Err(Fail::new(StatusCode::CONFLICT));
        }
        let timeout = locks::timeout(header(headers, "timeout"));
        let body = read_xml(body).await?;
        let key = self.key();
        let collection = matches!(&node, Node::Root) || matches!(&node, Node::Item(f) if f.is_folder());
        // No body: a refresh of the lock the If header names.
        if body.iter().all(u8::is_ascii_whitespace) {
            let lists = self.check_if(headers, &node).await?;
            let refreshed = locks::submitted(&lists).iter().find_map(|t| locks::global().refresh(self.user(), &key, t, timeout));
            let Some(lock) = refreshed else {
                return Err(Fail::with(StatusCode::PRECONDITION_FAILED, xml::error("lock-token-matches-request-uri", &[])));
            };
            return Ok(lock_answer(StatusCode::OK, &lock, false));
        }
        let info = xml::lockinfo(&body).map_err(|_| Fail::new(StatusCode::BAD_REQUEST))?;
        let infinite = match depth(headers)? {
            None | Some(Depth::Infinity) => true,
            Some(Depth::Zero) => false,
            Some(Depth::One) => return Err(Fail::new(StatusCode::BAD_REQUEST)),
        };
        let lists = self.check_if(headers, &node).await?;
        // A lock on an unmapped URL makes a file in its folder: a change of
        // what the folder holds, as a PUT there would be.
        if matches!(node, Node::Missing { .. }) {
            self.check_locks(&self.names, false, true, &lists)?;
        }
        let root = self.href(&self.names, collection);
        let lock = match locks::global().lock(
            self.user(),
            locks::NewLock { key: &key, root: &root, infinite: infinite && collection, exclusive: info.exclusive, owner: info.owner, timeout },
        ) {
            Ok(l) => l,
            Err(locks::Refused::Conflict) => {
                return Err(Fail::with(StatusCode::LOCKED, xml::error("no-conflicting-lock", std::slice::from_ref(&root))));
            }
            Err(locks::Refused::TooMany) => return Err(Fail::new(StatusCode::SERVICE_UNAVAILABLE)),
        };
        // A lock on an unmapped URL makes an empty file (RFC 4918 §7.3).
        if let Node::Missing { .. } = node {
            let empty = futures::stream::empty::<Result<axum::body::Bytes, std::io::Error>>();
            if let Err(e) = self.save(node, empty, None, None).await {
                locks::global().unlock(self.user(), &key, &lock.token);
                return Err(e);
            }
            return Ok(lock_answer(StatusCode::CREATED, &lock, true));
        }
        Ok(lock_answer(StatusCode::OK, &lock, true))
    }

    async fn unlock(&self, req: Request) -> Res {
        let token = header(req.headers(), "lock-token")
            .map(|t| t.trim_start_matches('<').trim_end_matches('>').trim().to_string())
            .filter(|t| !t.is_empty())
            .ok_or(Fail::new(StatusCode::BAD_REQUEST))?;
        if locks::global().unlock(self.user(), &self.key(), &token) {
            return Ok(StatusCode::NO_CONTENT.into_response());
        }
        Err(Fail::with(StatusCode::CONFLICT, xml::error("lock-token-matches-request-uri", &[])))
    }
}

impl Entry {
    /// The names of the entry's href (for its lock key).
    fn href_names(&self, base: &str) -> Vec<String> {
        self.href.strip_prefix(base).and_then(path::segments).unwrap_or_default()
    }
}

/// A folder's live items, all of them (`None`: the top).
fn children(c: &Connection, parent: Option<i64>) -> fdb::R<Vec<FileRow>> {
    let mut out = Vec::new();
    loop {
        let (page, total) = fdb::list_children(c, parent, fdb::Sort::Name, false, out.len() as u32, 500)?;
        let done = page.is_empty();
        out.extend(page);
        if done || out.len() as i64 >= total {
            return Ok(out);
        }
    }
}

/// Whether a DELETE of file `id` skips the trash ([`scratch`]): a scratch
/// name, every version made over WebDAV and none pinned; a `*.tmp` also only
/// with one version, made in the last [`scratch::TEMP_SECS`].
fn throwaway(c: &Connection, id: i64, kind: scratch::Scratch, created_at: i64, now: i64) -> fdb::R<bool> {
    if kind == scratch::Scratch::No {
        return Ok(false);
    }
    let (count, kept): (i64, i64) = c.query_row(
        "SELECT COUNT(*), COALESCE(SUM(created_by != ?2 OR pinned), 0) FROM file_versions WHERE file_id = ?1",
        rusqlite::params![id, CREATED_BY],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    Ok(kept == 0 && (kind == scratch::Scratch::Metadata || (count == 1 && now - created_at < scratch::TEMP_SECS)))
}

/// `src` moved (or copied, `shallow`: a folder without what is in it) to
/// `name` in `parent`.
fn place(c: &Connection, src: i64, parent: Option<i64>, name: &str, moving: bool, shallow: bool, now: i64) -> fdb::R<FileRow> {
    if moving {
        return fdb::rename_move(c, src, Some(name), Some(parent), now);
    }
    if shallow && fdb::get_live(c, src)?.is_folder() {
        return fdb::create_folder(c, parent, name, now);
    }
    fdb::copy_item(c, src, parent, name, CREATED_BY, now)
}

/// The version an etag (`<version id>-<sha prefix>`) names, if it is this file's.
fn version_by_etag(c: &Connection, file_id: i64, etag: &str) -> Option<i64> {
    let vid = etag.split_once('-').and_then(|(v, _)| v.parse::<i64>().ok())?;
    let v = fdb::version(c, file_id, vid).ok()?;
    (fdb::etag_for(v.id, &v.sha256) == etag).then_some(v.id)
}

fn set_etag(h: &mut HeaderMap, etag: &str) {
    if etag.is_empty() {
        return;
    }
    if let Ok(v) = HeaderValue::from_str(&format!("\"{etag}\"")) {
        h.insert(header::ETAG, v);
    }
}

fn lock_answer(status: StatusCode, lock: &Lock, with_token: bool) -> Response {
    let body = format!("{}<D:prop xmlns:D=\"DAV:\">{}</D:prop>", xml::HEAD, xml::lockdiscovery(std::slice::from_ref(lock)));
    let mut res = (status, body).into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/xml; charset=utf-8"));
    if with_token && let Ok(v) = HeaderValue::from_str(&format!("<{}>", lock.token)) {
        h.insert("lock-token", v);
    }
    res
}

/// The live properties of an entry, as a PROPFIND asks for them.
fn props(e: &Entry, wanted: &Propfind, held: &[Lock], quota: Option<(u64, Option<u64>)>) -> xml::Response {
    let f = e.row.as_ref();
    let folder = f.is_none_or(FileRow::is_folder);
    let value = |name: &str| -> Option<String> {
        Some(match name {
            "resourcetype" => {
                if folder { "<D:resourcetype><D:collection/></D:resourcetype>".into() } else { "<D:resourcetype/>".into() }
            }
            "displayname" => format!("<D:displayname>{}</D:displayname>", crate::dav::escape(&f?.name)),
            "getcontentlength" if !folder => format!("<D:getcontentlength>{}</D:getcontentlength>", f?.size.max(0)),
            "getcontenttype" if !folder => {
                let m = f?.mime.as_str();
                format!("<D:getcontenttype>{}</D:getcontenttype>", crate::dav::escape(if m.is_empty() { "application/octet-stream" } else { m }))
            }
            "getetag" if !folder => format!("<D:getetag>\"{}\"</D:getetag>", crate::dav::escape(&f?.etag)),
            "getlastmodified" => format!("<D:getlastmodified>{}</D:getlastmodified>", http_date(f?.modified_at)),
            "creationdate" => {
                let at = chrono::DateTime::from_timestamp(f?.created_at, 0)?;
                format!("<D:creationdate>{}</D:creationdate>", at.format("%Y-%m-%dT%H:%M:%SZ"))
            }
            "supportedlock" => xml::SUPPORTEDLOCK.into(),
            "lockdiscovery" => xml::lockdiscovery(held),
            "quota-used-bytes" if folder => format!("<D:quota-used-bytes>{}</D:quota-used-bytes>", quota?.0),
            "quota-available-bytes" if folder => format!("<D:quota-available-bytes>{}</D:quota-available-bytes>", quota?.1?),
            _ => return None,
        })
    };
    const ALL: &[&str] = &["resourcetype", "displayname", "getcontentlength", "getcontenttype", "getetag", "getlastmodified", "creationdate", "supportedlock", "lockdiscovery"];
    let mut r = xml::Response { href: e.href.clone(), found: Vec::new(), missing: Vec::new(), other: Vec::new() };
    match wanted {
        Propfind::Names => {
            r.found = ALL.iter().filter(|n| value(n).is_some()).map(|n| Name::dav(n).empty()).collect();
        }
        Propfind::All(include) => {
            r.found = ALL.iter().filter_map(|n| value(n)).collect();
            for n in include.iter().filter(|n| n.is_dav() && !ALL.contains(&n.local.as_str())) {
                match value(&n.local) {
                    Some(v) => r.found.push(v),
                    None => r.missing.push(n.clone()),
                }
            }
        }
        Propfind::Props(list) => {
            for n in list {
                match n.is_dav().then(|| value(&n.local)).flatten() {
                    Some(v) => r.found.push(v),
                    None => r.missing.push(n.clone()),
                }
            }
        }
    }
    r
}
