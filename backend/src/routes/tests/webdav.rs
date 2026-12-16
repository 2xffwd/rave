//! Files over WebDAV (`crate::webdav`) through the router: the switch and
//! the demo, app passwords and their limits, and the protocol paths (PROPFIND,
//! GET with ranges, PUT as versions and conflicts, MKCOL, COPY, MOVE over a
//! file, DELETE to the trash, locks and the If header, the quota).

use super::*;
use base64::Engine;
use serde_json::json;

const USER: &str = "alice@example.com";

struct Env {
    _data: TempDir,
    _static: TempDir,
    data: String,
    hash: String,
    app: Router,
    auth: (String, String, String),
    services: AppServices,
    basic: String,
}

async fn mint(services: &AppServices, hash: &str, scope: &str) -> String {
    let m = crate::auth::app_tokens::mint();
    let (id, secret, user_hash, scope) = (m.id.clone(), m.secret_sha256.clone(), hash.to_string(), scope.to_string());
    let created = crate::db::server::with_server_db(&services.server_db, move |conn| {
        let row = crate::db::app_tokens::NewToken {
            id: &id,
            user_hash: &user_hash,
            login: USER,
            name: "Laptop",
            scope: &scope,
            secret_sha256: &secret,
            created_at: chrono::Utc::now().timestamp(),
        };
        crate::db::app_tokens::create(conn, &row, 10)
    })
    .await
    .unwrap();
    assert!(created);
    m.token
}

fn basic(user: &str, pass: &str) -> String {
    format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{user}:{pass}")))
}

async fn env(change: impl FnOnce(&mut AppConfig)) -> Env {
    let data = TempDir::new().unwrap();
    let static_dir = setup_static_dir();
    let data_path = data.path().to_str().unwrap().to_string();
    let mut config = (*test_config_with_imap(static_dir.path().to_str().unwrap(), &data_path)).clone();
    config.files_enabled = true;
    change(&mut config);
    let store = test_store();
    let auth = setup_test_account(&store, USER);
    let hash = crate::auth::user_data::hash_email(USER);
    provision_user_db(&data_path, &hash);
    let services = AppServices {
        config: Arc::new(config),
        store,
        search_engine: test_search_engine(&data_path),
        db_pool_manager: test_db_pool_manager(&data_path),
        ..test_services("/tmp")
    };
    let app = create_router(services.clone());
    let token = mint(&services, &hash, crate::auth::app_tokens::SCOPE_FILES_WEBDAV).await;
    Env { _data: data, _static: static_dir, data: data_path, hash, app, auth, services, basic: basic(USER, &token) }
}

impl Env {
    async fn dav_as(&self, auth: Option<&str>, method: &str, uri: &str, headers: &[(&str, &str)], body: &[u8]) -> (StatusCode, axum::http::HeaderMap, String) {
        let mut req = Request::builder().method(method).uri(uri);
        if let Some(a) = auth {
            req = req.header("authorization", a);
        }
        for (name, value) in headers {
            req = req.header(*name, *value);
        }
        let res = self.app.clone().oneshot(req.body(Body::from(body.to_vec())).unwrap()).await.unwrap();
        let (status, headers) = (res.status(), res.headers().clone());
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (status, headers, String::from_utf8_lossy(&bytes).into_owned())
    }

    async fn dav(&self, method: &str, uri: &str, headers: &[(&str, &str)], body: &[u8]) -> (StatusCode, axum::http::HeaderMap, String) {
        self.dav_as(Some(&self.basic.clone()), method, uri, headers, body).await
    }

    fn db(&self) -> rusqlite::Connection {
        test_open_db(&self.data, &self.hash)
    }

    fn versions(&self, name: &str) -> Vec<(i64, bool, String)> {
        let c = self.db();
        let id: i64 = c.query_row("SELECT id FROM files WHERE name = ?1 AND trashed_at IS NULL", [name], |r| r.get(0)).unwrap();
        let mut st = c.prepare("SELECT size, conflict, created_by FROM file_versions WHERE file_id = ?1 ORDER BY id").unwrap();
        st.query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().collect::<Result<_, _>>().unwrap()
    }

    async fn session_json(&self, method: &str, uri: &str, body: serde_json::Value) -> (StatusCode, serde_json::Value) {
        let mut req = Request::builder().method(method).uri(uri).header("x-requested-with", "XMLHttpRequest").header("content-type", "application/json");
        for (name, value) in auth_headers(&self.auth.0, &self.auth.1, &self.auth.2) {
            req = req.header(name, value);
        }
        let res = self.app.clone().oneshot(req.body(Body::from(body.to_string())).unwrap()).await.unwrap();
        let status = res.status();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null))
    }
}

const ALLPROP: &[u8] = br#"<?xml version="1.0"?><D:propfind xmlns:D="DAV:"><D:allprop/></D:propfind>"#;

#[tokio::test]
async fn off_without_files_and_in_the_demo() {
    let e = env(|c| c.files_enabled = false).await;
    assert_eq!(e.dav("PROPFIND", "/dav/files/", &[("depth", "0")], b"").await.0, StatusCode::NOT_FOUND);
    let e = env(|c| c.demo.mode = true).await;
    // The demo's guard refuses it first (403); the handler would say 404.
    let status = e.dav("PROPFIND", "/dav/files/", &[("depth", "0")], b"").await.0;
    assert!(matches!(status, StatusCode::NOT_FOUND | StatusCode::FORBIDDEN), "{status}");
    assert_eq!(e.dav("GET", "/dav/files/", &[], b"").await.0, StatusCode::NOT_FOUND);
    // Refused by the demo's guard (and by the route, with Files on or off).
    let (status, body) = e.session_json("POST", "/api/tokens", json!({ "name": "Laptop", "scope": "files:webdav" })).await;
    assert!(matches!(status, StatusCode::BAD_REQUEST | StatusCode::FORBIDDEN), "{body}");
    let e = env(|c| c.files_enabled = false).await;
    let (status, body) = e.session_json("POST", "/api/tokens", json!({ "name": "Laptop", "scope": "files:webdav" })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
}

#[tokio::test]
async fn app_passwords_only_for_the_right_user_and_limited() {
    // Not "development": its permissive CORS layer answers every OPTIONS itself.
    let e = env(|c| c.environment = "production".into()).await;
    // OPTIONS answers without credentials (clients probe first).
    let (status, h, _) = e.dav_as(None, "OPTIONS", "/dav/files/", &[], b"").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(h["dav"], "1, 2");
    let (status, h, _) = e.dav_as(None, "PROPFIND", "/dav/files/", &[], b"").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(h["www-authenticate"].to_str().unwrap().starts_with("Basic realm="));
    assert_eq!(h["content-security-policy"], "default-src 'none'; sandbox");

    assert_eq!(e.dav("PROPFIND", "/dav/files/", &[("depth", "0")], b"").await.0, StatusCode::MULTI_STATUS);
    let token = e.basic.clone();
    let pass = String::from_utf8(base64::engine::general_purpose::STANDARD.decode(token.strip_prefix("Basic ").unwrap()).unwrap()).unwrap();
    let pass = pass.split_once(':').unwrap().1.to_string();
    // Case of the login does not matter; another login does.
    assert_eq!(e.dav_as(Some(&basic("ALICE@example.com", &pass)), "PROPFIND", "/dav/files/", &[("depth", "0")], b"").await.0, StatusCode::MULTI_STATUS);
    assert_eq!(e.dav_as(Some(&basic("bob@example.com", &pass)), "PROPFIND", "/dav/files/", &[], b"").await.0, StatusCode::UNAUTHORIZED);
    // A badge or agent token is no app password; nor is a bearer header.
    let badge = mint(&e.services, &e.hash, "unread:read").await;
    assert_eq!(e.dav_as(Some(&basic(USER, &badge)), "PROPFIND", "/dav/files/", &[], b"").await.0, StatusCode::UNAUTHORIZED);
    let agent = mint(&e.services, &e.hash, "files.read files.write").await;
    assert_eq!(e.dav_as(Some(&basic(USER, &agent)), "PROPFIND", "/dav/files/", &[], b"").await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(e.dav_as(Some(&format!("Bearer {pass}")), "PROPFIND", "/dav/files/", &[], b"").await.0, StatusCode::UNAUTHORIZED);
    // The token is not usable as anything else either.
    let res = e.app.clone().oneshot(Request::builder().uri("/api/badge").header("authorization", format!("Bearer {pass}")).body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    // Guessing: 429 once over the limit (the genuine one still works).
    for _ in 0..25 {
        e.dav_as(Some(&basic(USER, "rave_00_wrong")), "PROPFIND", "/dav/files/", &[], b"").await;
    }
    let (status, h, _) = e.dav_as(Some(&basic(USER, "rave_00_wrong")), "PROPFIND", "/dav/files/", &[], b"").await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert!(h.contains_key("retry-after"));
    assert_eq!(e.dav("PROPFIND", "/dav/files/", &[("depth", "0")], b"").await.0, StatusCode::MULTI_STATUS);
}

#[tokio::test]
async fn app_passwords_are_made_in_settings_and_go_with_a_password_change() {
    let e = env(|_| {}).await;
    // Only right after the user confirmed it is them (an app password can
    // change and delete files); a stale confirmation is not enough.
    let (status, body) = e.session_json("POST", "/api/tokens", json!({ "name": "Laptop", "scope": "files:webdav" })).await;
    assert_eq!((status, body["error"]["code"].as_str()), (StatusCode::UNAUTHORIZED, Some("REAUTH_REQUIRED")), "{body}");
    e.services.admin.stamp_ago(&e.auth.1, crate::routes::admin::REAUTH_TTL + std::time::Duration::from_secs(5));
    let (status, _) = e.session_json("POST", "/api/tokens", json!({ "name": "Laptop", "scope": "files:webdav" })).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    e.services.admin.stamp_ago(&e.auth.1, std::time::Duration::from_secs(1));
    let (status, body) = e.session_json("POST", "/api/tokens", json!({ "name": "Laptop", "scope": "files:webdav" })).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["login"], USER);
    let token = body["token"].as_str().unwrap().to_string();
    assert_eq!(e.dav_as(Some(&basic(USER, &token)), "PROPFIND", "/dav/files/", &[("depth", "0")], b"").await.0, StatusCode::MULTI_STATUS);
    let hash = e.hash.clone();
    let revoked = crate::db::server::with_server_db(&e.services.server_db, move |c| crate::db::app_tokens::revoke_user_mcp(c, &hash)).await.unwrap();
    assert_eq!(revoked.len(), 2, "both app passwords");
    assert_eq!(e.dav_as(Some(&basic(USER, &token)), "PROPFIND", "/dav/files/", &[("depth", "0")], b"").await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn folders_files_listing_and_ranges() {
    let e = env(|_| {}).await;
    assert_eq!(e.dav("MKCOL", "/dav/files/Docs", &[], b"").await.0, StatusCode::CREATED);
    assert_eq!(e.dav("MKCOL", "/dav/files/docs", &[], b"").await.0, StatusCode::METHOD_NOT_ALLOWED, "exists, whatever the case");
    assert_eq!(e.dav("MKCOL", "/dav/files/No/Sub", &[], b"").await.0, StatusCode::CONFLICT);
    assert_eq!(e.dav("MKCOL", "/dav/files/X", &[], b"<x/>").await.0, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(e.dav("MKCOL", "/dav/files/a%3Ab", &[], b"").await.0, StatusCode::BAD_REQUEST, "Files' name rules");

    let (status, h, _) = e.dav("PUT", "/dav/files/Docs/n%C3%B6tes%20one.txt", &[("content-type", "text/plain")], b"hello world").await;
    assert_eq!(status, StatusCode::CREATED);
    let etag = h["etag"].to_str().unwrap().to_string();
    assert_eq!(e.dav("PUT", "/dav/files/Missing/a.txt", &[], b"x").await.0, StatusCode::CONFLICT);
    assert_eq!(e.dav("PUT", "/dav/files/Docs", &[], b"x").await.0, StatusCode::METHOD_NOT_ALLOWED);

    let (status, h, body) = e.dav("GET", "/dav/files/docs/NÖTES%20ONE.txt", &[], b"").await;
    assert_eq!((status, body.as_str()), (StatusCode::OK, "hello world"));
    assert_eq!(h["etag"].to_str().unwrap(), etag);
    assert!(h.contains_key("last-modified"));
    let (status, _, body) = e.dav("GET", "/dav/files/Docs/n%C3%B6tes%20one.txt", &[("range", "bytes=6-")], b"").await;
    assert_eq!((status, body.as_str()), (StatusCode::PARTIAL_CONTENT, "world"));
    assert_eq!(e.dav("GET", "/dav/files/Docs/n%C3%B6tes%20one.txt", &[("if-none-match", &etag)], b"").await.0, StatusCode::NOT_MODIFIED);
    let (status, h, body) = e.dav("HEAD", "/dav/files/Docs/n%C3%B6tes%20one.txt", &[], b"").await;
    assert_eq!((status, body.as_str(), h["content-length"].to_str().unwrap()), (StatusCode::OK, "", "11"));

    // Depth 1 lists the folder; infinity is refused.
    let (status, h, xml) = e.dav("PROPFIND", "/dav/files/", &[("depth", "1")], ALLPROP).await;
    assert_eq!(status, StatusCode::MULTI_STATUS);
    assert!(h["content-type"].to_str().unwrap().starts_with("application/xml"));
    roxmltree::Document::parse(&xml).unwrap();
    assert!(xml.contains("<D:href>/dav/files/</D:href>") && xml.contains("<D:href>/dav/files/Docs/</D:href>"), "{xml}");
    let (_, _, xml) = e.dav("PROPFIND", "/dav/files/Docs/", &[("depth", "1")], b"").await;
    assert!(xml.contains("/dav/files/Docs/n%C3%B6tes%20one.txt</D:href>"), "{xml}");
    assert!(xml.contains("<D:getcontentlength>11</D:getcontentlength>"));
    assert!(xml.contains(&format!("<D:getetag>{etag}</D:getetag>")), "{xml}");
    assert!(xml.contains("<D:getcontenttype>text/plain</D:getcontenttype>"));
    let (status, _, xml) = e.dav("PROPFIND", "/dav/files/", &[("depth", "infinity")], b"").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(xml.contains("propfind-finite-depth"));
    let body = br#"<D:propfind xmlns:D="DAV:"><D:prop><D:quota-used-bytes/><D:getetag/><Z:x xmlns:Z="urn:x"/></D:prop></D:propfind>"#;
    let (_, _, xml) = e.dav("PROPFIND", "/dav/files/", &[("depth", "0")], body).await;
    assert!(xml.contains("<D:quota-used-bytes>11</D:quota-used-bytes>"), "{xml}");
    assert!(xml.contains("404 Not Found"), "no etag on folders, no dead property: {xml}");
    assert_eq!(e.dav("PROPFIND", "/dav/files/nothing", &[("depth", "0")], b"").await.0, StatusCode::NOT_FOUND);
    // /dav/ points to files/.
    let (status, _, xml) = e.dav("PROPFIND", "/dav/", &[("depth", "1")], b"").await;
    assert_eq!(status, StatusCode::MULTI_STATUS);
    assert!(xml.contains("<D:href>/dav/files/</D:href>"));
}

#[tokio::test]
async fn saves_are_versions_and_stale_saves_conflict_versions() {
    let e = env(|_| {}).await;
    let (_, h, _) = e.dav("PUT", "/dav/files/a.txt", &[], b"one").await;
    let first = h["etag"].to_str().unwrap().to_string();
    let (status, h, _) = e.dav("PUT", "/dav/files/a.txt", &[("if-match", &first)], b"two").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let second = h["etag"].to_str().unwrap().to_string();
    assert_ne!(first, second);
    // Based on the first version: kept as a conflict version, 412.
    assert_eq!(e.dav("PUT", "/dav/files/a.txt", &[("if-match", &first)], b"three!").await.0, StatusCode::PRECONDITION_FAILED);
    assert_eq!(e.dav("PUT", "/dav/files/a.txt", &[("if-none-match", "*")], b"x").await.0, StatusCode::PRECONDITION_FAILED);
    assert_eq!(e.dav("PUT", "/dav/files/new.txt", &[("if-match", &first)], b"x").await.0, StatusCode::PRECONDITION_FAILED);
    assert_eq!(e.dav("GET", "/dav/files/a.txt", &[], b"").await.2, "two");
    let v = e.versions("a.txt");
    assert_eq!(v.iter().map(|x| (x.0, x.1)).collect::<Vec<_>>(), [(3, false), (3, false), (6, true)]);
    assert!(v.iter().all(|x| x.2 == "webdav"));
    let base: Option<i64> = e.db().query_row("SELECT base_version_id FROM file_versions WHERE conflict = 1", [], |r| r.get(0)).unwrap();
    assert!(base.is_some(), "the conflict knows its base");
    // Without If-Match: over whatever is current.
    assert_eq!(e.dav("PUT", "/dav/files/a.txt", &[], b"four").await.0, StatusCode::NO_CONTENT);
    // Explorer's empty PUT and then the bytes: one version.
    assert_eq!(e.dav("PUT", "/dav/files/b.docx", &[], b"").await.0, StatusCode::CREATED);
    assert_eq!(e.dav("PUT", "/dav/files/b.docx", &[], b"the document").await.0, StatusCode::NO_CONTENT);
    assert_eq!(e.versions("b.docx").len(), 1);
    // Partial PUTs are refused.
    assert_eq!(e.dav("PUT", "/dav/files/a.txt", &[("content-range", "bytes 0-1/4")], b"xx").await.0, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn quota_and_size_limits() {
    let e = env(|c| {
        c.files_quota_mb = 1;
        c.files_max_upload_mb = 1;
    })
    .await;
    let big = vec![7u8; 1024 * 1024 + 1];
    assert_eq!(e.dav("PUT", "/dav/files/big.bin", &[], &big).await.0, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(e.dav("PUT", "/dav/files/a.bin", &[], &vec![1u8; 700 * 1024]).await.0, StatusCode::CREATED);
    assert_eq!(e.dav("PUT", "/dav/files/b.bin", &[], &vec![2u8; 700 * 1024]).await.0, StatusCode::INSUFFICIENT_STORAGE);
    // A copy shares the bytes: no quota needed.
    assert_eq!(e.dav("COPY", "/dav/files/a.bin", &[("destination", "/dav/files/c.bin")], b"").await.0, StatusCode::CREATED);
}

#[tokio::test]
async fn copy_move_and_delete() {
    let e = env(|_| {}).await;
    e.dav("MKCOL", "/dav/files/A", &[], b"").await;
    e.dav("PUT", "/dav/files/A/doc.txt", &[], b"original").await;
    e.dav("PUT", "/dav/files/A/.~doc.tmp", &[], b"saved").await;
    // Copy a folder (any host: proxies rewrite it).
    assert_eq!(e.dav("COPY", "/dav/files/A/", &[("destination", "https://mail.example.com/dav/files/B/")], b"").await.0, StatusCode::CREATED);
    assert_eq!(e.dav("GET", "/dav/files/B/doc.txt", &[], b"").await.2, "original");
    assert_eq!(e.dav("COPY", "/dav/files/A/", &[("destination", "/dav/files/B/"), ("overwrite", "F")], b"").await.0, StatusCode::PRECONDITION_FAILED);
    assert_eq!(e.dav("COPY", "/dav/files/A/", &[("destination", "/dav/files/A/inside/")], b"").await.0, StatusCode::FORBIDDEN);
    assert_eq!(e.dav("COPY", "/dav/files/A/doc.txt", &[("destination", "/elsewhere/x")], b"").await.0, StatusCode::BAD_GATEWAY);

    // The save pattern: a temporary file moved over the original is a new version of it.
    assert_eq!(e.dav("MOVE", "/dav/files/A/.~doc.tmp", &[("destination", "/dav/files/A/doc.txt")], b"").await.0, StatusCode::NO_CONTENT);
    assert_eq!(e.dav("GET", "/dav/files/A/doc.txt", &[], b"").await.2, "saved");
    let in_a: i64 = e.db().query_row("SELECT COUNT(*) FROM file_versions v JOIN files f ON f.id = v.file_id JOIN files p ON p.id = f.parent_id WHERE p.name = 'A'", [], |r| r.get(0)).unwrap();
    assert_eq!(in_a, 2);
    assert_eq!(e.dav("GET", "/dav/files/A/.~doc.tmp", &[], b"").await.0, StatusCode::NOT_FOUND);
    let trashed: i64 = e.db().query_row("SELECT COUNT(*) FROM files WHERE trashed_at IS NOT NULL", [], |r| r.get(0)).unwrap();
    assert_eq!(trashed, 0, "a one-version temporary file leaves no trash");

    // Rename (the case only, too) and move into another folder.
    assert_eq!(e.dav("MOVE", "/dav/files/A/doc.txt", &[("destination", "/dav/files/A/Doc.txt")], b"").await.0, StatusCode::CREATED);
    assert_eq!(e.dav("MOVE", "/dav/files/A/Doc.txt", &[("destination", "/dav/files/B/moved.txt")], b"").await.0, StatusCode::CREATED);
    assert_eq!(e.dav("GET", "/dav/files/B/moved.txt", &[], b"").await.2, "saved");
    // A folder over a folder: the old one goes to the trash.
    assert_eq!(e.dav("MOVE", "/dav/files/A/", &[("destination", "/dav/files/B/")], b"").await.0, StatusCode::NO_CONTENT);
    assert_eq!(e.dav("GET", "/dav/files/B/moved.txt", &[], b"").await.0, StatusCode::NOT_FOUND);

    // DELETE: to the trash, never for good.
    assert_eq!(e.dav("DELETE", "/dav/files/B/", &[], b"").await.0, StatusCode::NO_CONTENT);
    assert_eq!(e.dav("PROPFIND", "/dav/files/B/", &[("depth", "0")], b"").await.0, StatusCode::NOT_FOUND);
    let (trashed, total): (i64, i64) = e.db().query_row("SELECT SUM(trashed_by = id), COUNT(*) FROM files", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!(trashed, 2, "the replaced B and the deleted one");
    assert!(total >= 4);
    assert_eq!(e.dav("DELETE", "/dav/files/", &[], b"").await.0, StatusCode::FORBIDDEN);
    // PROPPATCH: taken (and dropped) outside DAV:, refused inside it.
    let patch = br#"<D:propertyupdate xmlns:D="DAV:" xmlns:Z="urn:schemas-microsoft-com:"><D:set><D:prop><Z:Win32LastModifiedTime>x</Z:Win32LastModifiedTime></D:prop></D:set></D:propertyupdate>"#;
    e.dav("PUT", "/dav/files/p.txt", &[], b"p").await;
    let (status, _, xml) = e.dav("PROPPATCH", "/dav/files/p.txt", &[], patch).await;
    assert_eq!(status, StatusCode::MULTI_STATUS);
    assert!(xml.contains("200 OK"), "{xml}");
    let patch = br#"<D:propertyupdate xmlns:D="DAV:"><D:set><D:prop><D:getetag>x</D:getetag></D:prop></D:set></D:propertyupdate>"#;
    assert!(e.dav("PROPPATCH", "/dav/files/p.txt", &[], patch).await.2.contains("403 Forbidden"));
}

#[tokio::test]
async fn locks_guard_writes_and_unmapped_locks_make_files() {
    let e = env(|_| {}).await;
    let lockinfo = br#"<?xml version="1.0"?><D:lockinfo xmlns:D="DAV:"><D:lockscope><D:exclusive/></D:lockscope><D:locktype><D:write/></D:locktype><D:owner><D:href>alice</D:href></D:owner></D:lockinfo>"#;
    // A lock on an unmapped URL makes an empty file.
    let (status, h, xml) = e.dav("LOCK", "/dav/files/new.docx", &[("timeout", "Second-600")], lockinfo).await;
    assert_eq!(status, StatusCode::CREATED, "{xml}");
    let token = h["lock-token"].to_str().unwrap().trim_matches(['<', '>']).to_string();
    assert!(token.starts_with("opaquelocktoken:"));
    assert!(xml.contains("<D:timeout>Second-"), "{xml}");
    assert!(xml.contains("alice"));
    assert_eq!(e.dav("LOCK", "/dav/files/new.docx", &[], lockinfo).await.0, StatusCode::LOCKED);
    // Without the token: 423; with it, the save replaces the empty placeholder.
    let (status, _, xml) = e.dav("PUT", "/dav/files/new.docx", &[], b"text").await;
    assert_eq!(status, StatusCode::LOCKED);
    assert!(xml.contains("lock-token-submitted"));
    assert_eq!(e.dav("DELETE", "/dav/files/new.docx", &[], b"").await.0, StatusCode::LOCKED);
    let with = format!("(<{token}>)");
    assert_eq!(e.dav("PUT", "/dav/files/new.docx", &[("if", &with)], b"text").await.0, StatusCode::NO_CONTENT);
    assert_eq!(e.versions("new.docx").len(), 1);
    // The lock shows; a refresh keeps it; a wrong token in If is 412.
    let (_, _, xml) = e.dav("PROPFIND", "/dav/files/new.docx", &[("depth", "0")], ALLPROP).await;
    assert!(xml.contains(&token));
    assert_eq!(e.dav("LOCK", "/dav/files/new.docx", &[("if", &with)], b"").await.0, StatusCode::OK);
    assert_eq!(e.dav("PUT", "/dav/files/new.docx", &[("if", "(<opaquelocktoken:nope>)")], b"x").await.0, StatusCode::PRECONDITION_FAILED);
    // An etag condition in If.
    let (_, h, _) = e.dav("HEAD", "/dav/files/new.docx", &[], b"").await;
    let etag = h["etag"].to_str().unwrap().to_string();
    let both = format!("(<{token}> [{etag}])");
    assert_eq!(e.dav("PUT", "/dav/files/new.docx", &[("if", &both)], b"more").await.0, StatusCode::NO_CONTENT);
    assert_eq!(e.dav("PUT", "/dav/files/new.docx", &[("if", &both)], b"stale").await.0, StatusCode::PRECONDITION_FAILED);
    // A depth-infinity lock on a folder covers what goes in it.
    e.dav("MKCOL", "/dav/files/D", &[], b"").await;
    let (_, h, _) = e.dav("LOCK", "/dav/files/D/", &[], lockinfo).await;
    let folder = h["lock-token"].to_str().unwrap().trim_matches(['<', '>']).to_string();
    assert_eq!(e.dav("PUT", "/dav/files/D/x.txt", &[], b"x").await.0, StatusCode::LOCKED);
    assert_eq!(e.dav("PUT", "/dav/files/D/x.txt", &[("if", &format!("(<{folder}>)"))], b"x").await.0, StatusCode::CREATED);
    // UNLOCK.
    assert_eq!(e.dav("UNLOCK", "/dav/files/new.docx", &[("lock-token", "<opaquelocktoken:nope>")], b"").await.0, StatusCode::CONFLICT);
    assert_eq!(e.dav("UNLOCK", "/dav/files/new.docx", &[("lock-token", &format!("<{token}>"))], b"").await.0, StatusCode::NO_CONTENT);
    assert_eq!(e.dav("PUT", "/dav/files/new.docx", &[], b"free").await.0, StatusCode::NO_CONTENT);
}

/// An app password not used for FILES_WEBDAV_IDLE_DAYS (90) stops working
/// and shows as expired in Settings.
#[tokio::test]
async fn app_passwords_expire_when_unused() {
    let e = env(|_| {}).await;
    assert_eq!(e.dav("PROPFIND", "/dav/files/", &[("depth", "0")], b"").await.0, StatusCode::MULTI_STATUS);
    let (_, list) = e.session_json("GET", "/api/tokens", json!(null)).await;
    let row = list["tokens"].as_array().unwrap().iter().find(|t| t["scope"] == "files:webdav").unwrap().clone();
    assert_eq!(row["expired"], false);
    assert!(row["last_used_at"].is_i64(), "{row}");
    let id = row["id"].as_str().unwrap().to_string();
    let set = |days: i64| {
        let id = id.clone();
        let at = chrono::Utc::now().timestamp() - days * 86_400;
        crate::db::server::with_server_db(&e.services.server_db, move |c| {
            c.execute("UPDATE app_tokens SET created_at = ?2 - 86400, last_used_at = ?2 WHERE id = ?1", rusqlite::params![id, at]).map_err(|e| e.to_string())
        })
    };
    set(89).await.unwrap();
    assert_eq!(e.dav("PROPFIND", "/dav/files/", &[("depth", "0")], b"").await.0, StatusCode::MULTI_STATUS, "used within 90 days");
    set(91).await.unwrap();
    assert_eq!(e.dav("PROPFIND", "/dav/files/", &[("depth", "0")], b"").await.0, StatusCode::UNAUTHORIZED);
    let (_, list) = e.session_json("GET", "/api/tokens", json!(null)).await;
    assert!(list["tokens"].as_array().unwrap().iter().any(|t| t["id"] == id.as_str() && t["expired"] == true), "{list}");
}

/// A LOCK on an unmapped name makes a file in its folder: it needs the
/// token of a lock on the folder, as a PUT there does.
#[tokio::test]
async fn unmapped_locks_need_the_folder_lock() {
    let e = env(|_| {}).await;
    let info = |scope: &str| format!(r#"<?xml version="1.0"?><D:lockinfo xmlns:D="DAV:"><D:lockscope><D:{scope}/></D:lockscope><D:locktype><D:write/></D:locktype></D:lockinfo>"#);
    let token = |h: &axum::http::HeaderMap| h["lock-token"].to_str().unwrap().trim_matches(['<', '>']).to_string();
    // A depth-0 lock on a folder: a new name in it is a change of the folder.
    e.dav("MKCOL", "/dav/files/E", &[], b"").await;
    let (status, h, _) = e.dav("LOCK", "/dav/files/E/", &[("depth", "0")], info("exclusive").as_bytes()).await;
    assert_eq!(status, StatusCode::OK);
    let folder = token(&h);
    let (status, _, xml) = e.dav("LOCK", "/dav/files/E/y.txt", &[("depth", "0")], info("exclusive").as_bytes()).await;
    assert_eq!(status, StatusCode::LOCKED, "{xml}");
    assert!(xml.contains("lock-token-submitted"), "{xml}");
    assert!(e.db().query_row("SELECT COUNT(*) FROM files WHERE name = 'y.txt'", [], |r| r.get::<_, i64>(0)).unwrap() == 0, "no file made");
    let tagged = format!("</dav/files/E/> (<{folder}>)");
    assert_eq!(e.dav("LOCK", "/dav/files/E/y.txt", &[("depth", "0"), ("if", &tagged)], info("exclusive").as_bytes()).await.0, StatusCode::CREATED);
    // A shared depth-infinity lock on a folder: another shared lock below it
    // does not conflict, but making the file still needs the folder's token.
    e.dav("MKCOL", "/dav/files/F", &[], b"").await;
    let (status, h, _) = e.dav("LOCK", "/dav/files/F/", &[], info("shared").as_bytes()).await;
    assert_eq!(status, StatusCode::OK);
    let shared = token(&h);
    assert_eq!(e.dav("LOCK", "/dav/files/F/z.txt", &[("depth", "0")], info("shared").as_bytes()).await.0, StatusCode::LOCKED);
    let (status, _, _) = e.dav("LOCK", "/dav/files/F/z.txt", &[("depth", "0"), ("if", &format!("(<{shared}>)"))], info("shared").as_bytes()).await;
    assert_eq!(status, StatusCode::CREATED);
}

/// PROPFIND answers are bounded: at most 100 property names, a cap on the
/// names written again per entry, and large folders sent in parts.
#[tokio::test]
async fn propfind_answers_are_bounded() {
    let e = env(|_| {}).await;
    let props = |names: &str| format!(r#"<?xml version="1.0"?><D:propfind xmlns:D="DAV:"><D:prop>{names}</D:prop></D:propfind>"#);
    let (status, h, text) = e.dav("PROPFIND", "/dav/files/", &[("depth", "0")], props(&"<a/>".repeat(101)).as_bytes()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(h["content-type"].to_str().unwrap().starts_with("text/plain"));
    assert!(text.contains("at most 100"), "{text}");
    assert_eq!(e.dav("PROPFIND", "/dav/files/", &[("depth", "0")], props(&"<a/>".repeat(100)).as_bytes()).await.0, StatusCode::MULTI_STATUS);
    // A folder larger than one batch: every entry, as valid XML, in parts.
    {
        let c = e.db();
        let now = chrono::Utc::now().timestamp();
        for i in 0..400 {
            crate::files::db::create_folder(&c, None, &format!("f{i:03}"), now).unwrap();
        }
    }
    let (status, h, xml) = e.dav("PROPFIND", "/dav/files/", &[("depth", "1")], ALLPROP).await;
    assert_eq!(status, StatusCode::MULTI_STATUS);
    assert!(!h.contains_key("content-length"), "streamed");
    let doc = roxmltree::Document::parse(&xml).unwrap();
    let hrefs: Vec<_> = doc.descendants().filter(|n| n.has_tag_name(("DAV:", "href"))).filter_map(|n| n.text()).collect();
    assert_eq!(hrefs.len(), 401);
    assert_eq!(hrefs[0], "/dav/files/");
    assert!(hrefs.contains(&"/dav/files/f399/"));
    // Long unknown names written again for 401 entries: over the bound, 507.
    let long = format!("<{} xmlns=\"urn:x\"/>", "n".repeat(2000)).repeat(100);
    let (status, _, text) = e.dav("PROPFIND", "/dav/files/", &[("depth", "1")], props(&long).as_bytes()).await;
    assert_eq!(status, StatusCode::INSUFFICIENT_STORAGE, "{text}");
    // The same for the folder alone is fine.
    assert_eq!(e.dav("PROPFIND", "/dav/files/", &[("depth", "0")], props(&long).as_bytes()).await.0, StatusCode::MULTI_STATUS);
}

/// Clients' scratch files keep no versions and skip the trash; a `*.tmp`
/// only when WebDAV made it just now, and nothing the web app made.
#[tokio::test]
async fn scratch_files_skip_versions_and_the_trash() {
    let e = env(|_| {}).await;
    let rows = |name: &str| e.db().query_row("SELECT COUNT(*) FROM files WHERE name = ?1", [name], |r| r.get::<_, i64>(0)).unwrap();
    let trashed = |name: &str| e.db().query_row("SELECT COUNT(*) FROM files WHERE name = ?1 AND trashed_at IS NOT NULL", [name], |r| r.get::<_, i64>(0)).unwrap();
    // Finder's .DS_Store: each save replaces it, a DELETE removes it for good.
    assert_eq!(e.dav("PUT", "/dav/files/.DS_Store", &[], b"one").await.0, StatusCode::CREATED);
    assert_eq!(e.dav("PUT", "/dav/files/.DS_Store", &[], b"two").await.0, StatusCode::NO_CONTENT);
    assert_eq!(e.dav("PUT", "/dav/files/.DS_Store", &[], b"three").await.0, StatusCode::NO_CONTENT);
    assert_eq!(e.versions(".DS_Store").len(), 1);
    assert_eq!(e.dav("GET", "/dav/files/.DS_Store", &[], b"").await.2, "three");
    // The same bytes again keep their blob.
    assert_eq!(e.dav("PUT", "/dav/files/.DS_Store", &[], b"three").await.0, StatusCode::NO_CONTENT);
    assert_eq!(e.dav("GET", "/dav/files/.DS_Store", &[], b"").await.2, "three");
    assert_eq!(e.dav("DELETE", "/dav/files/.DS_Store", &[], b"").await.0, StatusCode::NO_CONTENT);
    assert_eq!(rows(".DS_Store"), 0);
    // Office's owner file, LibreOffice's lock file, AppleDouble: the same.
    for name in ["~$report.docx", ".~lock.report.odt#", "._report.docx"] {
        let uri = format!("/dav/files/{}", crate::webdav::path::encode(name));
        assert_eq!(e.dav("PUT", &uri, &[], b"x").await.0, StatusCode::CREATED, "{name}");
        assert_eq!(e.dav("DELETE", &uri, &[], b"").await.0, StatusCode::NO_CONTENT, "{name}");
        assert_eq!(rows(name), 0, "{name}");
    }
    // A fresh temporary file goes for good.
    e.dav("PUT", "/dav/files/~WRD0001.tmp", &[], b"new text").await;
    assert_eq!(e.dav("DELETE", "/dav/files/~WRD0001.tmp", &[], b"").await.0, StatusCode::NO_CONTENT);
    assert_eq!(rows("~WRD0001.tmp"), 0);
    // Word renames the original to a .tmp before deleting it: with its
    // history, that goes to the trash.
    e.dav("PUT", "/dav/files/report.docx", &[], b"v1").await;
    e.dav("PUT", "/dav/files/report.docx", &[], b"v2").await;
    assert_eq!(e.dav("MOVE", "/dav/files/report.docx", &[("destination", "/dav/files/~WRL0002.tmp")], b"").await.0, StatusCode::CREATED);
    assert_eq!(e.dav("DELETE", "/dav/files/~WRL0002.tmp", &[], b"").await.0, StatusCode::NO_CONTENT);
    assert_eq!(trashed("~WRL0002.tmp"), 1);
    // An old temporary file too.
    e.dav("PUT", "/dav/files/old.tmp", &[], b"x").await;
    e.db().execute("UPDATE files SET created_at = created_at - 3600 WHERE name = 'old.tmp'", []).unwrap();
    e.dav("DELETE", "/dav/files/old.tmp", &[], b"").await;
    assert_eq!(trashed("old.tmp"), 1);
    // A desktop.ini the web app made is the user's file: versions and trash.
    e.dav("PUT", "/dav/files/desktop.ini", &[], b"a").await;
    e.db().execute("UPDATE file_versions SET created_by = 'web'", []).unwrap();
    e.dav("PUT", "/dav/files/desktop.ini", &[], b"b").await;
    assert_eq!(e.versions("desktop.ini").len(), 2);
    e.dav("DELETE", "/dav/files/desktop.ini", &[], b"").await;
    assert_eq!(trashed("desktop.ini"), 1);
    // A folder with a scratch-looking name is a folder: the trash.
    e.dav("MKCOL", "/dav/files/backup.tmp", &[], b"").await;
    e.dav("DELETE", "/dav/files/backup.tmp", &[], b"").await;
    assert_eq!(trashed("backup.tmp"), 1);
}

/// FILES_DIR: what comes over WebDAV is stored on the share.
#[tokio::test]
async fn files_dir_is_where_saves_go() {
    let share = TempDir::new().unwrap();
    let e = env(|c| c.files_dir = Some(share.path().to_string_lossy().into_owned())).await;
    assert_eq!(e.dav("PUT", "/dav/files/a.txt", &[], b"on the share").await.0, StatusCode::CREATED);
    assert!(share.path().join(&e.hash).join("blobs").is_dir());
    assert!(!std::path::Path::new(&e.data).join(&e.hash).join("files").exists());
}
