//! The Google Drive import against an in-process fake of the Drive API v3:
//! listing in pages, the folder tree (and files in several folders),
//! exports, what is skipped and why, Google's limits and the backoff,
//! resuming, running again (only what is new or changed, never over a file
//! edited here), Shared with me, and the errors that stop a job.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{Path as AxPath, Query as AxQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Json;
use serde_json::{json, Value};

use super::db::{self, item};
use super::drive::{classify, outside, plan, Plan, Refused};
use super::*;
use crate::files::db as fdb;

const USER: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const ROOT: &str = "root0";
const DOCX: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";

#[derive(Clone)]
struct DFile {
    meta: Value,
    content: Vec<u8>,
}

#[derive(Default)]
struct Mock {
    files: BTreeMap<String, DFile>,
    page_size: usize,
    /// Page tokens asked for (None: the first page).
    pages: Vec<Option<String>>,
    /// Content requests per file id.
    downloads: HashMap<String, u32>,
    /// The next answers to content requests: (status, body, Retry-After).
    refuse_next: Vec<(u16, String, Option<i64>)>,
    /// Every listing call answers this (status, body).
    refuse_list: Option<(u16, String)>,
    /// The listing fails on the page with this token (once).
    fail_page: Option<String>,
    /// Page tokens Google no longer takes (400, as for an expired token).
    expired: Vec<String>,
    /// Exports of these ids are over Google's 10 MB.
    export_too_large: Vec<String>,
}

type Shared = Arc<Mutex<Mock>>;

fn file(id: &str, name: &str, mime: &str, parents: &[&str], content: &[u8], modified: &str) -> (String, DFile) {
    let mut meta = json!({ "id": id, "name": name, "mimeType": mime, "parents": parents, "modifiedTime": modified });
    if !mime.starts_with("application/vnd.google-apps.") {
        meta["size"] = json!(content.len().to_string());
        meta["md5Checksum"] = json!(format!("md5-{}", content.len() + content.first().copied().unwrap_or(0) as usize));
    }
    (id.to_string(), DFile { meta, content: content.to_vec() })
}

fn folder(id: &str, name: &str, parents: &[&str]) -> (String, DFile) {
    file(id, name, "application/vnd.google-apps.folder", parents, b"", "2026-01-01T00:00:00Z")
}

fn authorized(h: &HeaderMap) -> bool {
    h.get("authorization").and_then(|v| v.to_str().ok()) == Some("Bearer token")
}

fn refusal(status: u16, body: &str, retry_after: Option<i64>) -> Response {
    let mut r = (StatusCode::from_u16(status).unwrap(), [("content-type", "application/json")], body.to_string()).into_response();
    if let Some(s) = retry_after {
        r.headers_mut().insert("retry-after", s.to_string().parse().unwrap());
    }
    r
}

async fn list(State(st): State<Shared>, h: HeaderMap, AxQuery(q): AxQuery<HashMap<String, String>>) -> Response {
    if !authorized(&h) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let mut st = st.lock().unwrap();
    if let Some((s, b)) = &st.refuse_list {
        return refusal(*s, b, None);
    }
    assert_eq!(q.get("q").map(String::as_str), Some("trashed = false"));
    assert!(q.get("fields").is_some_and(|f| f.contains("nextPageToken") && f.contains("md5Checksum")));
    let token = q.get("pageToken").cloned();
    st.pages.push(token.clone());
    if let Some(at) = token.as_ref().and_then(|t| st.expired.iter().position(|e| e == t)) {
        // Expired once: a new listing gets fresh tokens.
        st.expired.remove(at);
        return refusal(400, r#"{"error":{"code":400,"message":"Invalid Value","errors":[{"reason":"invalid","location":"pageToken"}]}}"#, None);
    }
    if token.is_some() && st.fail_page == token {
        st.fail_page = None;
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let start: usize = token.as_deref().and_then(|t| t.strip_prefix("p")).and_then(|n| n.parse().ok()).unwrap_or(0);
    let all: Vec<Value> = st.files.values().map(|f| f.meta.clone()).collect();
    let page: Vec<Value> = all.iter().skip(start).take(st.page_size).cloned().collect();
    let next = (start + st.page_size < all.len()).then(|| format!("p{}", start + st.page_size));
    Json(json!({ "files": page, "nextPageToken": next })).into_response()
}

async fn one(State(st): State<Shared>, h: HeaderMap, AxPath(id): AxPath<String>, AxQuery(q): AxQuery<HashMap<String, String>>) -> Response {
    if !authorized(&h) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if id == "root" {
        return Json(json!({ "id": ROOT })).into_response();
    }
    assert_eq!(q.get("alt").map(String::as_str), Some("media"));
    content(st, id, None)
}

async fn export(State(st): State<Shared>, h: HeaderMap, AxPath(id): AxPath<String>, AxQuery(q): AxQuery<HashMap<String, String>>) -> Response {
    if !authorized(&h) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    content(st, id, q.get("mimeType").cloned())
}

fn content(st: Shared, id: String, export: Option<String>) -> Response {
    let mut st = st.lock().unwrap();
    *st.downloads.entry(id.clone()).or_default() += 1;
    if !st.refuse_next.is_empty() {
        let (s, b, r) = st.refuse_next.remove(0);
        return refusal(s, &b, r);
    }
    if st.export_too_large.contains(&id) {
        return refusal(403, r#"{"error":{"code":403,"message":"This file is too large to be exported.","errors":[{"domain":"global","reason":"exportSizeLimitExceeded"}]}}"#, None);
    }
    let Some(f) = st.files.get(&id) else { return StatusCode::NOT_FOUND.into_response() };
    let mime = f.meta["mimeType"].as_str().unwrap_or("");
    match (export, mime.starts_with("application/vnd.google-apps.")) {
        (Some(_), true) | (None, false) => f.content.clone().into_response(),
        _ => refusal(403, r#"{"error":{"code":403,"errors":[{"reason":"fileNotDownloadable"}]}}"#, None),
    }
}

async fn serve(mock: Mock) -> (String, Shared) {
    let shared: Shared = Arc::new(Mutex::new(mock));
    let app = axum::Router::new()
        .route("/files", get(list))
        .route("/files/{id}", get(one))
        .route("/files/{id}/export", get(export))
        .with_state(Arc::clone(&shared));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (format!("http://{addr}"), shared)
}

struct Fx {
    _tmp: tempfile::TempDir,
    env: Env,
    mock: Shared,
}

/// My Drive: Work/ (a.txt, Specs/ (b.pdf, Budget sheet, multi.txt also in
/// Work)), Plan (a Google Doc), a shortcut, a form, a large file, a large
/// Google Doc; shared with me: Their folder/ (theirs.txt) and loose.txt.
fn drive() -> Mock {
    let mut m = Mock { page_size: 3, ..Mock::default() };
    let t = "2026-03-04T05:06:07.000Z";
    m.files.extend([
        folder("f1", "Work", &[ROOT]),
        folder("f2", "Specs", &["f1"]),
        file("a", "a.txt", "text/plain", &["f1"], b"alpha", t),
        file("b", "b.pdf", "application/pdf", &["f2"], b"%PDF-1.4 b", t),
        file("c", "Budget", "application/vnd.google-apps.spreadsheet", &["f2"], b"xlsx bytes", t),
        file("d", "multi.txt", "text/plain", &["f2", "f1"], b"in two folders", t),
        file("e", "Plan", "application/vnd.google-apps.document", &[ROOT], b"docx bytes", t),
        file("g", "Link", "application/vnd.google-apps.shortcut", &[ROOT], b"", t),
        file("h", "Survey", "application/vnd.google-apps.form", &[ROOT], b"", t),
        file("i", "big.bin", "application/octet-stream", &[ROOT], &vec![7u8; 2 * 1024 * 1024], t),
        file("j", "Huge doc", "application/vnd.google-apps.document", &[ROOT], b"x", t),
        folder("s1", "Their folder", &["elsewhere"]),
        file("s2", "theirs.txt", "text/plain", &["s1"], b"theirs", t),
        file("s3", "loose.txt", "text/plain", &[], b"loose", t),
    ]);
    m.export_too_large.push("j".into());
    m
}

async fn fixture(mock: Mock, scopes: Option<&str>, change: impl FnOnce(&mut AppConfig)) -> Fx {
    let (api, mock) = serve(mock).await;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_string_lossy().to_string();
    crate::auth::user_data::provision_user_data(&dir, USER).unwrap();
    let pools = Arc::new(crate::db::pool::DbPoolManager::new(dir.clone(), 2, Duration::from_secs(600), 10));
    let scopes = scopes.map(str::to_string);
    crate::db::pool::with_user_db(&pools, USER, move |c| {
        c.execute(
            "INSERT INTO google_accounts (id, email, refresh_token_enc, access_token, access_expires, scopes) VALUES (1, 'alice@example.com', x'00', 'token', 9999999999, ?1)",
            [scopes],
        )
        .map(|_| ())
        .map_err(|e| e.to_string())
    })
    .await
    .unwrap();
    let mut config: AppConfig = figment::Figment::new().extract().unwrap();
    config.data_dir = dir.clone();
    config.files_enabled = true;
    config.files_max_upload_mb = 1;
    change(&mut config);
    let env = Env {
        config: Arc::new(config),
        pools,
        server_db: Arc::new(crate::db::server::ServerDb::open(&dir).unwrap()),
        events: Arc::new(EventBus::new()),
        google: Some(Arc::new(crate::calendar::google::GoogleCalendar::for_tests("http://127.0.0.1:9"))),
        drive_api: api,
        http: reqwest::Client::new(),
    };
    Fx { _tmp: tmp, env, mock }
}

const ALL: &str = "openid email https://www.googleapis.com/auth/calendar https://www.googleapis.com/auth/drive.readonly";

impl Fx {
    async fn q<T: Send + 'static>(&self, f: impl FnOnce(&Connection) -> Result<T, String> + Send + 'static) -> T {
        crate::db::pool::with_user_db(&self.env.pools, USER, f).await.unwrap()
    }

    async fn start(&self, shared: bool) -> i64 {
        let now = now();
        self.q(move |c| db::start_drive(c, 1, "alice@example.com", shared, ("Google Drive (imported 2026-12-14)", "Shared with me"), now)).await.unwrap().id
    }

    async fn run(&self, id: i64) -> Outcome {
        run_once(&self.env, USER, id, &mut RunState::default(), &AtomicBool::new(false)).await
    }

    async fn job(&self, id: i64) -> db::Job {
        self.q(move |c| db::job(c, id)).await.unwrap()
    }

    async fn view(&self, id: i64) -> FilesImportView {
        self.q(move |c| view(c, &db::job(c, id)?.unwrap())).await
    }

    /// Every live item in Files by its path.
    async fn tree(&self) -> BTreeMap<String, fdb::FileRow> {
        let rows = self.q(|c| fdb::all(c).map_err(|e| format!("{e:?}"))).await;
        let by_id: HashMap<i64, fdb::FileRow> = rows.iter().map(|r| (r.id, r.clone())).collect();
        rows.into_iter()
            .filter(|r| r.trashed_at.is_none())
            .map(|r| {
                let mut parts = vec![r.name.clone()];
                let mut up = r.parent_id;
                while let Some(p) = up.and_then(|id| by_id.get(&id)) {
                    parts.push(p.name.clone());
                    up = p.parent_id;
                }
                parts.reverse();
                (parts.join("/"), r)
            })
            .collect()
    }

    async fn bytes_of(&self, id: i64) -> Vec<u8> {
        let row = self.q(move |c| fdb::get(c, id).map_err(|e| format!("{e:?}"))).await;
        let v = self.q(move |c| fdb::versions(c, id).map_err(|e| format!("{e:?}"))).await;
        let sha = v.iter().find(|v| Some(v.id) == row.current_version_id).unwrap().sha256.clone();
        let store = crate::files::store::Store::for_user(&self.env.config.data_dir, USER).unwrap();
        std::fs::read(store.blob_path(&sha)).unwrap()
    }

    fn downloads(&self, id: &str) -> u32 {
        self.mock.lock().unwrap().downloads.get(id).copied().unwrap_or(0)
    }
}

const TOP: &str = "Google Drive (imported 2026-12-14)";

#[tokio::test]
async fn imports_the_tree_with_exports_and_records_what_it_skips() {
    let fx = fixture(drive(), Some(ALL), |_| {}).await;
    let id = fx.start(false).await;
    assert_eq!(fx.run(id).await, Outcome::Done);
    let tree = fx.tree().await;
    let paths: Vec<&str> = tree.keys().map(String::as_str).collect();
    let p = |s: &str| format!("{TOP}/{s}");
    for want in ["Work", "Work/a.txt", "Work/Specs", "Work/Specs/b.pdf", "Work/Specs/Budget.xlsx", "Work/Specs/multi.txt", "Plan.docx"] {
        assert!(tree.contains_key(&p(want)), "{want} missing in {paths:?}");
    }
    // A file in two folders lands in the first only; shared items are left out.
    assert!(!tree.contains_key(&p("Work/multi.txt")));
    assert!(!paths.iter().any(|p| p.contains("theirs") || p.contains("loose") || p.contains("Shared")), "{paths:?}");
    // The pages were read in turn.
    let pages = fx.mock.lock().unwrap().pages.clone();
    assert_eq!(pages, [None, Some("p3".into()), Some("p6".into()), Some("p9".into()), Some("p12".into())]);
    // Exports: a docx with its type; modification times kept; source and size.
    let plan = &tree[&p("Plan.docx")];
    assert_eq!((plan.mime.as_str(), plan.source.as_str()), (DOCX, "gdrive:e"));
    assert_eq!(fx.bytes_of(plan.id).await, b"docx bytes");
    let a = &tree[&p("Work/a.txt")];
    assert_eq!(a.modified_at, chrono::DateTime::parse_from_rfc3339("2026-03-04T05:06:07Z").unwrap().timestamp());
    assert_eq!(fx.bytes_of(a.id).await, b"alpha");
    assert_eq!(tree[&p("Work")].source, "gdrive:f1");
    // The large file was never downloaded.
    assert_eq!(fx.downloads("i"), 0);
    let v = fx.view(id).await;
    assert_eq!(v.state, "done");
    assert_eq!((v.counts.done, v.counts.skipped, v.counts.failed, v.counts.pending), (5, 4, 0, 0));
    let reasons: Vec<(&str, i64)> = v.reasons.iter().map(|(k, n)| (k.as_str(), *n)).collect();
    assert_eq!(reasons, [("export_too_large", 1), ("form", 1), ("shortcut", 1), ("too_large", 1)]);
    assert_eq!(v.shared_left_out, 3);
    assert_eq!(v.root_name.as_deref(), Some(TOP));
    assert!(v.not_imported.iter().any(|n| n.name == "big.bin" && n.reason == "too_large"));
}

#[tokio::test]
async fn shared_with_me_goes_into_a_folder_of_its_own_when_chosen() {
    let fx = fixture(drive(), Some(ALL), |_| {}).await;
    let id = fx.start(false).await;
    assert_eq!(fx.run(id).await, Outcome::Done);
    // Run again with Shared with me: only those come, nothing else again.
    let before = fx.downloads("a");
    assert_eq!(fx.start(true).await, id);
    assert_eq!(fx.run(id).await, Outcome::Done);
    let tree = fx.tree().await;
    for want in ["Shared with me/Their folder/theirs.txt", "Shared with me/loose.txt"] {
        assert!(tree.contains_key(&format!("{TOP}/{want}")), "{want} missing in {:?}", tree.keys());
    }
    assert_eq!(fx.downloads("a"), before);
    assert_eq!(fx.view(id).await.shared_left_out, 0);
}

#[tokio::test]
async fn google_limits_back_off_and_the_import_goes_on() {
    let mut m = drive();
    m.refuse_next.push((429, "{}".into(), Some(7)));
    m.refuse_next.push((403, r#"{"error":{"code":403,"errors":[{"domain":"usageLimits","reason":"userRateLimitExceeded"}]}}"#.into(), None));
    m.refuse_next.push((503, "".into(), None));
    let fx = fixture(m, Some(ALL), |_| {}).await;
    let id = fx.start(false).await;
    let mut rs = RunState::default();
    let stop = AtomicBool::new(false);
    let t0 = now();
    match run_once(&fx.env, USER, id, &mut rs, &stop).await {
        Outcome::Wait { until, reason } => {
            assert_eq!(reason, "rate_limited");
            assert!((t0 + 7..=t0 + 9).contains(&until), "Retry-After is followed: {until} vs {t0}");
        }
        other => panic!("{other:?}"),
    }
    match run_once(&fx.env, USER, id, &mut rs, &stop).await {
        Outcome::Wait { until, reason } => assert_eq!((reason, until - now() >= THROTTLE_FIRST * 2 - 2), ("rate_limited", true), "doubles"),
        other => panic!("{other:?}"),
    }
    match run_once(&fx.env, USER, id, &mut rs, &stop).await {
        Outcome::Wait { reason, .. } => assert_eq!(reason, "backoff"),
        other => panic!("{other:?}"),
    }
    assert_eq!(fx.job(id).await.last_error_code.as_deref(), Some(codes::FAILED));
    assert_eq!(run_once(&fx.env, USER, id, &mut rs, &stop).await, Outcome::Done);
    let v = fx.view(id).await;
    assert_eq!((v.counts.done, v.counts.failed), (5, 0));
}

#[tokio::test]
async fn a_listing_that_breaks_off_resumes_at_its_page_and_stop_holds() {
    let mut m = drive();
    m.fail_page = Some("p6".into());
    let fx = fixture(m, Some(ALL), |_| {}).await;
    let id = fx.start(false).await;
    assert!(matches!(fx.run(id).await, Outcome::Wait { reason: "backoff", .. }));
    let j = fx.job(id).await;
    assert_eq!((j.phase.as_str(), j.page_token.as_deref()), ("list", Some("p6")));
    // Stopped: nothing runs; resumed: from the page it stood at.
    let now = now();
    fx.q(move |c| db::stop(c, id, now)).await;
    assert_eq!(fx.run(id).await, Outcome::Stopped);
    assert_eq!(fx.job(id).await.state, "stopped");
    assert!(fx.q(move |c| db::resume(c, id, now)).await);
    assert_eq!(fx.run(id).await, Outcome::Done);
    let pages = fx.mock.lock().unwrap().pages.clone();
    assert_eq!(pages.iter().filter(|p| p.is_none()).count(), 1, "the first page was read once: {pages:?}");
    assert_eq!(fx.view(id).await.counts.done, 5);
}

#[tokio::test]
async fn a_page_token_google_no_longer_takes_starts_the_listing_over() {
    let mut m = drive();
    m.fail_page = Some("p6".into());
    let fx = fixture(m, Some(ALL), |_| {}).await;
    let id = fx.start(false).await;
    assert!(matches!(fx.run(id).await, Outcome::Wait { reason: "backoff", .. }));
    assert_eq!(fx.job(id).await.page_token.as_deref(), Some("p6"));
    // Hours later the saved token has expired.
    fx.mock.lock().unwrap().expired.push("p6".into());
    assert_eq!(fx.run(id).await, Outcome::Done);
    let pages = fx.mock.lock().unwrap().pages.clone();
    assert_eq!(pages.iter().filter(|p| p.is_none()).count(), 2, "listed again from the top: {pages:?}");
    let v = fx.view(id).await;
    assert_eq!((v.counts.done, v.counts.failed), (5, 0), "nothing twice");
    // A listing refused without a token is no wait: the job stops, and
    // other imports can run.
    let mut m = drive();
    m.refuse_list = Some((400, r#"{"error":{"code":400,"message":"Bad Request"}}"#.into()));
    let fx = fixture(m, Some(ALL), |_| {}).await;
    let id = fx.start(false).await;
    assert!(matches!(fx.run(id).await, Outcome::Failed(_)));
    assert_eq!(fx.job(id).await.state, "error");
}

#[tokio::test]
async fn running_again_brings_what_is_new_or_changed_and_never_overwrites_local_edits() {
    let fx = fixture(drive(), Some(ALL), |_| {}).await;
    let id = fx.start(false).await;
    assert_eq!(fx.run(id).await, Outcome::Done);
    let tree = fx.tree().await;
    let (a, b) = (tree[&format!("{TOP}/Work/a.txt")].id, tree[&format!("{TOP}/Work/Specs/b.pdf")].id);
    // b.pdf is edited here.
    let store = crate::files::store::Store::for_user(&fx.env.config.data_dir, USER).unwrap();
    let mut slot = crate::files::store::begin_upload(&store).unwrap();
    let staged = crate::files::store::stage_bytes(&store, b"edited here".to_vec(), 1 << 20, 1 << 30, &mut slot).await.unwrap();
    let sha = staged.sha256.clone();
    staged.place(&store).unwrap();
    drop(slot);
    fx.q(move |c| {
        let content = fdb::NewContent { sha256: sha, size: 11, mime: "application/pdf".into(), created_by: "web".into(), note: None, source: String::new() };
        fdb::add_version(c, b, &content, None, false, None, now()).map(|_| ()).map_err(|e| format!("{e:?}"))
    })
    .await;
    // At Google: a.txt and b.pdf change, a new file comes.
    {
        let mut m = fx.mock.lock().unwrap();
        let t = "2026-05-01T00:00:00Z";
        m.files.extend([
            file("a", "a.txt", "text/plain", &["f1"], b"alpha v2", t),
            file("b", "b.pdf", "application/pdf", &["f2"], b"%PDF-1.4 b v2", t),
            file("n", "new.txt", "text/plain", &["f2"], b"new", t),
        ]);
    }
    let before_plan = fx.downloads("e");
    fx.start(false).await;
    assert_eq!(fx.run(id).await, Outcome::Done);
    let tree = fx.tree().await;
    assert!(tree.contains_key(&format!("{TOP}/Work/Specs/new.txt")));
    // Unchanged ones were not fetched again; nothing was duplicated.
    assert_eq!(fx.downloads("e"), before_plan);
    assert_eq!(tree.keys().filter(|k| k.contains("/a")).count(), 1, "{:?}", tree.keys());
    // a.txt: a new version; b.pdf: kept as edited here, with a note.
    assert_eq!(fx.bytes_of(a).await, b"alpha v2");
    assert_eq!(fx.q(move |c| fdb::versions(c, a).map_err(|e| format!("{e:?}"))).await.len(), 2);
    assert_eq!(fx.bytes_of(b).await, b"edited here");
    let it = fx.q(move |c| db::get_item(c, id, "b")).await.unwrap();
    assert_eq!((it.state.as_str(), it.reason.as_deref()), (item::SKIPPED, Some("local_changes")));
    assert_eq!(fx.downloads("b"), 1, "a file edited here is not even downloaded");
}

#[tokio::test]
async fn errors_that_need_the_user_stop_the_job() {
    // The grant lacks the scope: before any call.
    let fx = fixture(drive(), Some("openid email https://www.googleapis.com/auth/calendar"), |_| {}).await;
    let id = fx.start(false).await;
    assert!(matches!(fx.run(id).await, Outcome::Failed(_)));
    let v = fx.view(id).await;
    assert_eq!((v.state.as_str(), v.error_code.as_deref()), ("error", Some(codes::NEEDS_SCOPE)));
    assert!(fx.mock.lock().unwrap().pages.is_empty());

    // The Drive API is off in the Cloud project: the page that enables it.
    let mut m = drive();
    let disabled = crate::calendar::google::api_error::DISABLED_ANSWER.replace("tasks.googleapis.com", "drive.googleapis.com").replace("Google Tasks API", "Google Drive API");
    m.refuse_list = Some((403, disabled));
    let fx = fixture(m, None, |_| {}).await;
    let id = fx.start(false).await;
    fx.q(move |c| db::set_listing(c, id, None, Some(ROOT), now())).await;
    assert!(matches!(fx.run(id).await, Outcome::Failed(_)));
    let v = fx.view(id).await;
    assert_eq!(v.error_code.as_deref(), Some(codes::API_DISABLED));
    assert_eq!(v.error_detail.as_deref(), Some("https://console.developers.google.com/apis/api/drive.googleapis.com/overview?project=123456789012"));

    // Files at their quota: stops with that error.
    let mut m = drive();
    m.files.extend([file("q", "fill.bin", "application/octet-stream", &[ROOT], &vec![1u8; 1024 * 1024 - 5], "2026-01-01T00:00:00Z")]);
    let fx = fixture(m, Some(ALL), |c| c.files_quota_mb = 1).await;
    let id = fx.start(false).await;
    assert!(matches!(fx.run(id).await, Outcome::Failed(_)));
    assert_eq!(fx.view(id).await.error_code.as_deref(), Some(codes::QUOTA));
}

#[tokio::test]
async fn one_import_at_a_time() {
    let fx = fixture(drive(), Some(ALL), |_| {}).await;
    let id = fx.start(false).await;
    let now = now();
    assert_eq!(fx.q(move |c| db::create_takeout(c, "t.zip", "x", now)).await, None);
    assert!(fx.q(move |c| db::start_drive(c, 2, "bob@example.com", false, ("a", "b"), now)).await.is_none());
    // The same Drive started again while it runs: the same job.
    assert_eq!(fx.start(false).await, id);
}

#[test]
fn google_types_and_refusals() {
    assert_eq!(plan("application/vnd.google-apps.presentation"), Plan::Export { mime: "application/vnd.openxmlformats-officedocument.presentationml.presentation", ext: "pptx" });
    assert_eq!(plan("application/vnd.google-apps.drawing"), Plan::Export { mime: "image/png", ext: "png" });
    assert_eq!(plan("application/vnd.google-apps.map"), Plan::Skip("map"));
    assert_eq!(plan("application/vnd.google-apps.site"), Plan::Skip("site"));
    assert_eq!(plan("application/vnd.google-apps.jam"), Plan::Skip("unsupported"));
    assert_eq!(plan("image/jpeg"), Plan::Download);
    assert_eq!(super::drive::local_name("Report.DOCX", plan("application/vnd.google-apps.document")), "Report.DOCX");
    assert_eq!(super::drive::local_name("Report", plan("application/vnd.google-apps.document")), "Report.docx");

    let daily = r#"{"error":{"code":403,"errors":[{"reason":"dailyLimitExceeded"}]}}"#;
    assert!(matches!(classify(403, daily, None), Refused::Fail(Fail { kind: FailKind::RateLimited { daily: true, .. }, .. })));
    assert!(matches!(classify(429, "", Some(3)), Refused::Fail(Fail { kind: FailKind::RateLimited { retry_after: Some(3), daily: false }, .. })));
    let scope = r#"{"error":{"code":403,"message":"Request had insufficient authentication scopes.","status":"PERMISSION_DENIED"}}"#;
    assert!(matches!(classify(403, scope, None), Refused::Fail(Fail { code: codes::NEEDS_SCOPE, kind: FailKind::Fatal, .. })));
    assert_eq!(classify(403, r#"{"error":{"errors":[{"reason":"cannotDownloadAbusiveFile"}]}}"#, None), Refused::Skip("cannot_download"));
    assert_eq!(classify(404, "", None), Refused::Gone);
    assert!(matches!(classify(401, "", None), Refused::Fail(Fail { code: codes::SIGN_IN, .. })));
    assert!(matches!(classify(502, "", None), Refused::Fail(Fail { kind: FailKind::Transient, .. })));
    assert!(matches!(classify(400, "{}", None), Refused::Item(_)));
}

#[test]
fn what_is_outside_my_drive() {
    let it = |id: &str, parent: Option<&str>| db::Item { item_id: id.into(), parent_item: parent.map(str::to_string), ..db::Item::default() };
    let items = [it("a", Some(ROOT)), it("b", Some("a")), it("c", Some("gone")), it("d", Some("c")), it("e", None), it("x", Some("y")), it("y", Some("x"))];
    let mut out = outside(&items, ROOT);
    out.sort();
    assert_eq!(out, ["c", "d", "e", "x", "y"]);
}

#[test]
fn waits_grow_and_fatal_errors_do_not_wait() {
    let mut rs = RunState::default();
    let rate = Fail { code: codes::RATE_LIMITED, message: String::new(), kind: FailKind::RateLimited { retry_after: None, daily: false } };
    let waits: Vec<i64> = (0..8).map(|_| wait_for(&rate, &mut rs).unwrap().0).collect();
    assert_eq!(waits, [60, 120, 240, 480, 960, 1920, 3600, 3600]);
    let daily = Fail { kind: FailKind::RateLimited { retry_after: None, daily: true }, ..rate.clone() };
    assert_eq!(wait_for(&daily, &mut RunState::default()).unwrap().0, DAILY_FIRST);
    assert_eq!(wait_for(&Fail::fatal(codes::QUOTA, "full"), &mut rs), None);
}
