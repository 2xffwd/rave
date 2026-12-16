//! Files sharing (`routes::files_share`, #118) through the router: public
//! links (token, expiry, password and its lockout, download limit and
//! ranges, revoke, the headers that keep content from running on Rave's
//! origin, folder confinement, the switch) and read-only shares between two
//! users.

use super::*;
use serde_json::json;

const ALICE: &str = "alice@example.com";
const BOB: &str = "bob@example.com";

struct User {
    auth: (String, String, String),
    hash: String,
}

struct Env {
    _data: TempDir,
    _static: TempDir,
    app: Router,
    services: AppServices,
    alice: User,
    bob: User,
}

async fn env(change: impl FnOnce(&mut AppConfig)) -> Env {
    let data = TempDir::new().unwrap();
    let static_dir = setup_static_dir();
    let data_path = data.path().to_str().unwrap().to_string();
    let mut config = (*test_config_with_imap(static_dir.path().to_str().unwrap(), &data_path)).clone();
    config.files_enabled = true;
    change(&mut config);
    let store = test_store();
    let user = |login: &str| {
        let hash = crate::auth::user_data::hash_email(login);
        provision_user_db(&data_path, &hash);
        User { auth: setup_test_account(&store, login), hash }
    };
    let (alice, bob) = (user(ALICE), user(BOB));
    let services = AppServices {
        config: Arc::new(config),
        store,
        search_engine: test_search_engine(&data_path),
        db_pool_manager: test_db_pool_manager(&data_path),
        ..test_services("/tmp")
    };
    // Both have signed in to this Rave (the server database knows them).
    let server_db = services.server_db.clone();
    let (a, b) = (alice.hash.clone(), bob.hash.clone());
    crate::db::server::with_server_db(&server_db, move |c| {
        crate::db::server::record_login(c, ALICE, &a, 1)?;
        crate::db::server::record_login(c, BOB, &b, 1)
    })
    .await
    .unwrap();
    let app = create_router(services.clone());
    Env { _data: data, _static: static_dir, app, services, alice, bob }
}

type Reply = (StatusCode, axum::http::HeaderMap, Vec<u8>);

impl Env {
    async fn send(&self, who: Option<&User>, method: &str, uri: &str, headers: &[(&str, &str)], body: Body) -> Reply {
        let mut req = Request::builder().method(method).uri(uri).header("x-requested-with", "XMLHttpRequest");
        if let Some(u) = who {
            for (name, value) in auth_headers(&u.auth.0, &u.auth.1, &u.auth.2) {
                req = req.header(name, value);
            }
        }
        for (name, value) in headers {
            req = req.header(*name, *value);
        }
        let res = self.app.clone().oneshot(req.body(body).unwrap()).await.unwrap();
        let (status, headers) = (res.status(), res.headers().clone());
        (status, headers, res.into_body().collect().await.unwrap().to_bytes().to_vec())
    }

    async fn json(&self, who: Option<&User>, method: &str, uri: &str, body: Option<serde_json::Value>) -> (StatusCode, serde_json::Value) {
        let body = body.map_or_else(Body::empty, |b| Body::from(b.to_string()));
        let (status, _, bytes) = self.send(who, method, uri, &[("content-type", "application/json")], body).await;
        (status, serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null))
    }

    /// Alice uploads a file (into `parent`); its id.
    async fn upload(&self, parent: Option<i64>, name: &str, data: &[u8]) -> i64 {
        let boundary = "XboundaryX";
        let mut body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
        )
        .into_bytes();
        body.extend_from_slice(data);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        let ct = format!("multipart/form-data; boundary={boundary}");
        let q = parent.map(|p| format!("?parent={p}")).unwrap_or_default();
        let (status, _, bytes) = self.send(Some(&self.alice), "POST", &format!("/api/files{q}"), &[("content-type", &ct)], Body::from(body)).await;
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert!(status.is_success(), "{v}");
        v["files"][0]["id"].as_i64().unwrap()
    }

    async fn folder(&self, parent: Option<i64>, name: &str) -> i64 {
        let body = match parent {
            Some(p) => json!({ "parent_id": p, "name": name }),
            None => json!({ "name": name }),
        };
        let (status, v) = self.json(Some(&self.alice), "POST", "/api/files/folders", Some(body)).await;
        assert!(status.is_success(), "{v}");
        v["id"].as_i64().unwrap()
    }

    /// Alice makes a link; its token.
    async fn link(&self, id: i64, body: serde_json::Value) -> (String, String) {
        let (status, v) = self.json(Some(&self.alice), "POST", &format!("/api/files/{id}/links"), Some(body)).await;
        assert_eq!(status, StatusCode::CREATED, "{v}");
        (v["token"].as_str().unwrap().to_string(), v["id"].as_str().unwrap().to_string())
    }

    /// A visitor (no session).
    async fn public(&self, path: &str, headers: &[(&str, &str)]) -> Reply {
        self.send(None, "GET", &format!("/api/public/files/{path}"), headers, Body::empty()).await
    }
}

fn code(v: &serde_json::Value) -> &str {
    v["error"]["code"].as_str().unwrap_or("")
}

fn body_json(b: &[u8]) -> serde_json::Value {
    serde_json::from_slice(b).unwrap_or(serde_json::Value::Null)
}

fn assert_public_headers(h: &axum::http::HeaderMap) {
    assert_eq!(h[header::CACHE_CONTROL], "no-store");
    assert_eq!(h[header::REFERRER_POLICY], "no-referrer");
    assert!(h["x-robots-tag"].to_str().unwrap().contains("noindex"));
}

#[tokio::test]
async fn a_public_link_shows_and_downloads_a_file_without_a_session() {
    let e = env(|_| {}).await;
    let id = e.upload(None, "notes.txt", b"hello world").await;
    let (token, _) = e.link(id, json!({ "expires_days": 7 })).await;
    assert_eq!(token.len(), 43);

    let (status, h, b) = e.public(&token, &[]).await;
    let v = body_json(&b);
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["item"]["name"], "notes.txt");
    assert_eq!(v["owner"], ALICE);
    assert!(v["expires_at"].as_i64().unwrap() > 0);
    assert_public_headers(&h);

    let (status, h, b) = e.public(&format!("{token}/content"), &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(b, b"hello world");
    assert!(h[header::CONTENT_DISPOSITION].to_str().unwrap().starts_with("attachment;"));
    assert_eq!(h[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
    assert_public_headers(&h);

    // Owner's view counts it.
    let (_, v) = e.json(Some(&e.alice), "GET", &format!("/api/files/{id}/sharing"), None).await;
    assert_eq!(v["links"][0]["downloads"], 1);
    assert_eq!(v["settings"]["public_links"], true);

    // The page itself: the web app's share.html, whatever the token.
    std::fs::write(e._static.path().join("share.html"), "<!doctype html><title>share</title>").unwrap();
    let (status, h, b) = e.send(None, "GET", &format!("/s/{token}"), &[], Body::empty()).await;
    assert_eq!(status, StatusCode::OK);
    assert!(String::from_utf8_lossy(&b).contains("share"));
    assert_public_headers(&h);
}

#[tokio::test]
async fn unknown_revoked_and_expired_links_answer_alike() {
    let e = env(|_| {}).await;
    let id = e.upload(None, "a.txt", b"x").await;
    let (token, link_id) = e.link(id, json!({})).await;
    let unknown = crate::files::sharing::new_token();
    for t in [unknown.as_str(), "short", &"A".repeat(44)] {
        let (status, _, b) = e.public(t, &[]).await;
        assert_eq!((status, code(&body_json(&b))), (StatusCode::NOT_FOUND, "LINK_NOT_FOUND"), "{t}");
    }
    // Bob cannot revoke Alice's link.
    let (status, _) = e.json(Some(&e.bob), "DELETE", &format!("/api/files/links/{link_id}"), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(e.public(&token, &[]).await.0, StatusCode::OK);
    let (status, _) = e.json(Some(&e.alice), "DELETE", &format!("/api/files/links/{link_id}"), None).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, b) = e.public(&token, &[]).await;
    assert_eq!((status, code(&body_json(&b))), (StatusCode::NOT_FOUND, "LINK_NOT_FOUND"));
    assert_eq!(e.public(&format!("{token}/content"), &[]).await.0, StatusCode::NOT_FOUND);

    // Expired: moved into the past in the database.
    let (token, _) = e.link(id, json!({ "expires_days": 1 })).await;
    let t = token.clone();
    crate::db::server::with_server_db(&e.services.server_db, move |c| {
        c.execute("UPDATE file_links SET expires_at = 1 WHERE token = ?1", [t]).map(|_| ()).map_err(|e| e.to_string())
    })
    .await
    .unwrap();
    let (status, _, b) = e.public(&token, &[]).await;
    assert_eq!((status, code(&body_json(&b))), (StatusCode::NOT_FOUND, "LINK_NOT_FOUND"));

    // In the trash: gone; restored: back.
    let (token, _) = e.link(id, json!({})).await;
    e.json(Some(&e.alice), "DELETE", &format!("/api/files/{id}"), None).await;
    assert_eq!(e.public(&token, &[]).await.0, StatusCode::NOT_FOUND);
    e.json(Some(&e.alice), "POST", &format!("/api/files/{id}/restore"), Some(json!({}))).await;
    assert_eq!(e.public(&token, &[]).await.0, StatusCode::OK);
}

#[tokio::test]
async fn bad_expiry_password_and_limits_are_refused() {
    let e = env(|c| c.files_public_link_max_days = 30).await;
    let id = e.upload(None, "a.txt", b"x").await;
    for (body, want) in [
        (json!({}), "FILES_LINK_BAD_EXPIRY"),
        (json!({ "expires_days": 31 }), "FILES_LINK_BAD_EXPIRY"),
        (json!({ "expires_days": 0 }), "FILES_LINK_BAD_EXPIRY"),
        (json!({ "expires_days": 7, "password": "seven c" }), "FILES_LINK_BAD_PASSWORD"),
        (json!({ "expires_days": 7, "max_downloads": 0 }), "FILES_LINK_BAD_LIMIT"),
    ] {
        let (status, v) = e.json(Some(&e.alice), "POST", &format!("/api/files/{id}/links"), Some(body.clone())).await;
        assert_eq!((status, code(&v)), (StatusCode::BAD_REQUEST, want), "{body}");
    }
    // Someone else's item (an id Bob does not have).
    let (status, _) = e.json(Some(&e.bob), "POST", &format!("/api/files/{id}/links"), Some(json!({ "expires_days": 7 }))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_password_must_be_given_first_and_wrong_ones_lock_the_link() {
    let e = env(|_| {}).await;
    let id = e.upload(None, "secret.txt", b"classified").await;
    let (token, _) = e.link(id, json!({ "expires_days": 7, "password": "correct horse" })).await;

    // Nothing is told before the password: not even the name.
    let (status, _, b) = e.public(&token, &[]).await;
    let v = body_json(&b);
    assert_eq!(status, StatusCode::OK);
    assert_eq!(v["password_required"], true);
    assert!(v.get("item").is_none(), "{v}");
    let (status, _, b) = e.public(&format!("{token}/content"), &[]).await;
    assert_eq!((status, code(&body_json(&b))), (StatusCode::UNAUTHORIZED, "LINK_PASSWORD_REQUIRED"));

    let unlock_uri = format!("/api/public/files/{token}/unlock");
    let unlock = |pw: &str| {
        let body = Body::from(json!({ "password": pw }).to_string());
        e.send(None, "POST", &unlock_uri, &[("content-type", "application/json")], body)
    };
    let (status, _, b) = unlock("wrong").await;
    assert_eq!((status, code(&body_json(&b))), (StatusCode::FORBIDDEN, "LINK_WRONG_PASSWORD"));
    let (status, h, _) = unlock("correct horse").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let set = h[header::SET_COOKIE].to_str().unwrap().to_string();
    assert!(set.contains("HttpOnly") && set.contains("SameSite=Strict"), "{set}");
    assert!(set.contains(&format!("Path=/api/public/files/{token}")), "{set}");
    let cookie = set.split(';').next().unwrap().to_string();

    let (status, _, b) = e.public(&format!("{token}/content"), &[("cookie", &cookie)]).await;
    assert_eq!((status, b.as_slice()), (StatusCode::OK, b"classified".as_slice()));
    let (_, _, b) = e.public(&token, &[("cookie", &cookie)]).await;
    assert_eq!(body_json(&b)["item"]["name"], "secret.txt");

    // A forged cookie does nothing.
    let (name, _) = cookie.split_once('=').unwrap();
    let forged = format!("{name}=9999999999.AAAA");
    assert_eq!(e.public(&format!("{token}/content"), &[("cookie", &forged)]).await.0, StatusCode::UNAUTHORIZED);

    // Wrong passwords in a row lock it (the tenth here), the right one too
    // then. (Nine are counted in the database: the per-address limit would
    // stop a loop first.)
    let t = token.clone();
    crate::db::server::with_server_db(&e.services.server_db, move |c| {
        c.execute("UPDATE file_links SET failed_unlocks = 9 WHERE token = ?1", [t]).map(|_| ()).map_err(|e| e.to_string())
    })
    .await
    .unwrap();
    let (status, _, b) = unlock("wrong").await;
    assert_eq!((status, code(&body_json(&b))), (StatusCode::TOO_MANY_REQUESTS, "LINK_LOCKED"));
    let (status, _, b) = unlock("correct horse").await;
    assert_eq!((status, code(&body_json(&b))), (StatusCode::TOO_MANY_REQUESTS, "LINK_LOCKED"));
}

#[tokio::test]
async fn wrong_passwords_sent_together_do_not_pass_the_lock() {
    let e = env(|_| {}).await;
    let id = e.upload(None, "secret.txt", b"classified").await;
    let (token, link_id) = e.link(id, json!({ "expires_days": 7, "password": "correct horse" })).await;
    // Two attempts left before the lock.
    let t = token.clone();
    crate::db::server::with_server_db(&e.services.server_db, move |c| {
        c.execute("UPDATE file_links SET failed_unlocks = ?2 WHERE token = ?1", rusqlite::params![t, crate::files::sharing::LOCK_AFTER - 2])
            .map(|_| ())
            .map_err(|e| e.to_string())
    })
    .await
    .unwrap();
    let uri = format!("/api/public/files/{token}/unlock");
    let tries = (0..5).map(|i| {
        let body = Body::from(json!({ "password": format!("wrong guess {i}") }).to_string());
        e.send(None, "POST", &uri, &[("content-type", "application/json")], body)
    });
    let replies = futures::future::join_all(tries).await;
    let count = |s: StatusCode| replies.iter().filter(|r| r.0 == s).count();
    assert_eq!(count(StatusCode::FORBIDDEN), 1, "one wrong password told as such");
    assert_eq!(count(StatusCode::TOO_MANY_REQUESTS), 4, "the one that locked it and three not checked");
    // Only the two attempts left were checked (each is in the owner's log).
    let checked = crate::db::server::with_server_db(&e.services.server_db, move |c| {
        c.query_row("SELECT COUNT(*) FROM file_share_log WHERE link_id = ?1 AND event LIKE 'link_%lock%'", [link_id], |r| r.get::<_, i64>(0)).map_err(|e| e.to_string())
    })
    .await
    .unwrap();
    assert_eq!(checked, 2);
}

#[tokio::test]
async fn the_download_limit_holds_and_ranges_do_not_get_around_it() {
    let e = env(|_| {}).await;
    let id = e.upload(None, "pic.png", b"\x89PNG\r\n\x1a\n0123456789").await;
    let (token, _) = e.link(id, json!({ "expires_days": 7, "max_downloads": 2 })).await;
    // A range is not honoured with a limit (the whole file, counted).
    let (status, _, b) = e.public(&format!("{token}/content"), &[("range", "bytes=5-")]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(b.len(), 18);
    // No previews with a limit.
    assert_eq!(e.public(&format!("{token}/preview"), &[]).await.0, StatusCode::NOT_FOUND);
    assert_eq!(e.public(&format!("{token}/content"), &[]).await.0, StatusCode::OK);
    assert_eq!(e.public(&format!("{token}/content"), &[]).await.0, StatusCode::NOT_FOUND);
    assert_eq!(e.public(&token, &[]).await.0, StatusCode::NOT_FOUND);

    // Without a limit ranges work, and only one from the start counts.
    let (token, _) = e.link(id, json!({ "expires_days": 7 })).await;
    let (status, _, b) = e.public(&format!("{token}/content"), &[("range", "bytes=8-9")]).await;
    assert_eq!((status, b.as_slice()), (StatusCode::PARTIAL_CONTENT, b"01".as_slice()));
    let (_, v) = e.json(Some(&e.alice), "GET", &format!("/api/files/{id}/sharing"), None).await;
    let link = v["links"].as_array().unwrap().iter().find(|l| l["token"] == token.as_str()).unwrap().clone();
    assert_eq!(link["downloads"], 0);
}

#[tokio::test]
async fn only_a_download_that_gets_the_content_is_counted() {
    let e = env(|_| {}).await;
    let id = e.upload(None, "a.txt", b"hello").await;
    let (token, _) = e.link(id, json!({ "expires_days": 7, "max_downloads": 1 })).await;
    let content = format!("/api/public/files/{token}/content");
    // A HEAD (a download manager or a mail gateway looking first) is not one.
    for _ in 0..3 {
        assert_eq!(e.send(None, "HEAD", &content, &[], Body::empty()).await.0, StatusCode::OK);
    }
    let (status, _, b) = e.public(&format!("{token}/content"), &[]).await;
    assert_eq!((status, b.as_slice()), (StatusCode::OK, b"hello".as_slice()));
    assert_eq!(e.public(&format!("{token}/content"), &[]).await.0, StatusCode::NOT_FOUND, "the one download was used");

    // Content that cannot be read costs nothing.
    let (token, _) = e.link(id, json!({ "expires_days": 7, "max_downloads": 1 })).await;
    let blobs = e._data.path().join(&e.alice.hash).join(crate::files::store::DIR).join("blobs");
    let aside = blobs.with_extension("aside");
    std::fs::rename(&blobs, &aside).unwrap();
    assert!(e.public(&format!("{token}/content"), &[]).await.0.is_server_error());
    std::fs::rename(&aside, &blobs).unwrap();
    assert_eq!(e.public(&format!("{token}/content"), &[]).await.0, StatusCode::OK);
}

#[tokio::test]
async fn shared_content_never_runs_on_raves_origin() {
    let e = env(|_| {}).await;
    let svg = e.upload(None, "x.svg", b"<svg xmlns='http://www.w3.org/2000/svg' onload='alert(1)'/>").await;
    let html = e.upload(None, "x.html", b"<script>alert(1)</script>").await;
    let fake = e.upload(None, "fake.png", b"<html><script>alert(1)</script></html>").await;
    let png = e.upload(None, "real.png", b"\x89PNG\r\n\x1a\nrest").await;
    for id in [svg, html, fake] {
        let (token, _) = e.link(id, json!({ "expires_days": 7 })).await;
        let (status, h, _) = e.public(&format!("{token}/content"), &[]).await;
        assert_eq!(status, StatusCode::OK);
        assert!(h[header::CONTENT_DISPOSITION].to_str().unwrap().starts_with("attachment;"));
        assert_eq!(h[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        assert!(h[header::CONTENT_SECURITY_POLICY].to_str().unwrap().contains("sandbox"));
        assert_eq!(e.public(&format!("{token}/preview"), &[]).await.0, StatusCode::NOT_FOUND, "preview of {id}");
    }
    let (token, _) = e.link(png, json!({ "expires_days": 7 })).await;
    let (status, h, _) = e.public(&format!("{token}/preview"), &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(h[header::CONTENT_TYPE], "image/png");
    assert!(h[header::CONTENT_DISPOSITION].to_str().unwrap().starts_with("inline;"));
    assert!(h[header::CONTENT_SECURITY_POLICY].to_str().unwrap().contains("sandbox"));
    assert_public_headers(&h);
}

#[tokio::test]
async fn a_folder_link_reaches_only_what_is_inside() {
    let e = env(|_| {}).await;
    let shared = e.folder(None, "Shared").await;
    let sub = e.folder(Some(shared), "Sub").await;
    let inside = e.upload(Some(sub), "in.txt", b"inside").await;
    let outside = e.upload(None, "out.txt", b"outside").await;
    let (token, _) = e.link(shared, json!({ "expires_days": 7 })).await;

    let (_, _, b) = e.public(&token, &[]).await;
    let v = body_json(&b);
    assert_eq!(v["item"]["kind"], "folder");
    assert_eq!(v["items"][0]["name"], "Sub");
    let (_, _, b) = e.public(&format!("{token}?folder={sub}"), &[]).await;
    let v = body_json(&b);
    assert_eq!(v["items"][0]["name"], "in.txt");
    assert_eq!(v["path"].as_array().unwrap().len(), 2);

    let (status, _, b) = e.public(&format!("{token}/content?file={inside}"), &[]).await;
    assert_eq!((status, b.as_slice()), (StatusCode::OK, b"inside".as_slice()));
    for q in [format!("content?file={outside}"), "content?file=999999".to_string()] {
        let (status, _, b) = e.public(&format!("{token}/{q}"), &[]).await;
        assert_eq!((status, code(&body_json(&b))), (StatusCode::NOT_FOUND, "LINK_NOT_FOUND"), "{q}");
    }
    assert_eq!(e.public(&format!("{token}?folder={outside}"), &[]).await.0, StatusCode::NOT_FOUND);
    // The folder itself is no download.
    assert_eq!(e.public(&format!("{token}/content"), &[]).await.0, StatusCode::NOT_FOUND);
    // Moved out of the shared folder: out of reach.
    e.json(Some(&e.alice), "PATCH", &format!("/api/files/{inside}"), Some(json!({ "parent_id": null }))).await;
    assert_eq!(e.public(&format!("{token}/content?file={inside}"), &[]).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn links_are_off_with_the_switch_and_for_a_disabled_owner() {
    let e = env(|c| c.files_public_links = false).await;
    let id = e.upload(None, "a.txt", b"x").await;
    let (status, v) = e.json(Some(&e.alice), "POST", &format!("/api/files/{id}/links"), Some(json!({ "expires_days": 7 }))).await;
    assert_eq!((status, code(&v)), (StatusCode::FORBIDDEN, "FILES_LINKS_DISABLED"));

    let e = env(|_| {}).await;
    let id = e.upload(None, "a.txt", b"x").await;
    let (token, _) = e.link(id, json!({ "expires_days": 7 })).await;
    let db = e.services.server_db.clone();
    let hash = e.alice.hash.clone();
    crate::db::server::with_server_db(&db, move |c| crate::db::server::set_disabled(c, ALICE, &hash, Some(5))).await.unwrap();
    assert_eq!(e.public(&token, &[]).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn sharing_with_a_user_is_read_only_and_theirs_alone() {
    let e = env(|_| {}).await;
    let folder = e.folder(None, "Project").await;
    let file = e.upload(Some(folder), "plan.txt", b"the plan").await;
    let other = e.upload(None, "private.txt", b"mine").await;

    for (login, want) in [("nobody@example.com", "FILES_SHARE_USER_NOT_FOUND"), (ALICE, "FILES_SHARE_SELF")] {
        let (status, v) = e.json(Some(&e.alice), "POST", &format!("/api/files/{folder}/shares"), Some(json!({ "login": login }))).await;
        assert_eq!(code(&v), want, "{status} {v}");
    }
    let (status, v) = e.json(Some(&e.alice), "POST", &format!("/api/files/{folder}/shares"), Some(json!({ "login": "Bob@Example.com" }))).await;
    assert_eq!(status, StatusCode::CREATED, "{v}");
    let share = v["id"].as_str().unwrap().to_string();
    assert_eq!(v["login"], BOB);

    let (_, v) = e.json(Some(&e.bob), "GET", "/api/files/shared-with-me", None).await;
    assert_eq!(v["items"][0]["owner"], ALICE);
    assert_eq!(v["items"][0]["item"]["name"], "Project");
    let (_, v) = e.json(Some(&e.bob), "GET", &format!("/api/files/shared-with-me/{share}"), None).await;
    assert_eq!(v["items"][0]["name"], "plan.txt");

    let (status, _, b) = e.send(Some(&e.bob), "GET", &format!("/api/files/shared-with-me/{share}/content?file={file}"), &[], Body::empty()).await;
    assert_eq!((status, b.as_slice()), (StatusCode::OK, b"the plan".as_slice()));
    // Nothing outside the shared folder, and not Bob's own Files.
    let (status, _, _) = e.send(Some(&e.bob), "GET", &format!("/api/files/shared-with-me/{share}/content?file={other}"), &[], Body::empty()).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _, _) = e.send(Some(&e.bob), "GET", &format!("/api/files/{file}/content"), &[], Body::empty()).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // Alice is not the recipient: no access through the share's id.
    let (status, _) = e.json(Some(&e.alice), "GET", &format!("/api/files/shared-with-me/{share}"), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // Bob cannot make links to it (it is not in his Files).
    let (status, _) = e.json(Some(&e.bob), "POST", &format!("/api/files/{folder}/links"), Some(json!({ "expires_days": 7 }))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Shared by me lists it; the owner revokes.
    let (_, v) = e.json(Some(&e.alice), "GET", "/api/files/sharing", None).await;
    assert_eq!(v["shares"][0]["item"]["name"], "Project");
    let (status, _) = e.json(Some(&e.alice), "DELETE", &format!("/api/files/shares/{share}"), None).await;
    assert_eq!(status, StatusCode::OK);
    let (_, v) = e.json(Some(&e.bob), "GET", "/api/files/shared-with-me", None).await;
    assert!(v["items"].as_array().unwrap().is_empty());
    let (status, _, _) = e.send(Some(&e.bob), "GET", &format!("/api/files/shared-with-me/{share}/content?file={file}"), &[], Body::empty()).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn logins_that_cannot_be_shared_with_answer_alike_and_are_limited() {
    // Bob here: the limit is per user and process-wide, and no other test
    // has him look up logins.
    let e = env(|_| {}).await;
    let boundary = "XboundaryX";
    let body = format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"b.txt\"\r\n\r\nx\r\n--{boundary}--\r\n");
    let ct = format!("multipart/form-data; boundary={boundary}");
    let (_, _, b) = e.send(Some(&e.bob), "POST", "/api/files", &[("content-type", &ct)], Body::from(body)).await;
    let id = body_json(&b)["files"][0]["id"].as_i64().unwrap();
    let uri = format!("/api/files/{id}/shares");
    let share = |login: &str| e.json(Some(&e.bob), "POST", &uri, Some(json!({ "login": login })));

    // Disabled: the same answer as nobody.
    let db = e.services.server_db.clone();
    let hash = e.alice.hash.clone();
    crate::db::server::with_server_db(&db, move |c| crate::db::server::set_disabled(c, ALICE, &hash, Some(5))).await.unwrap();
    let (status, v) = share(ALICE).await;
    let (status2, v2) = share("nobody@example.com").await;
    assert_eq!((status, code(&v)), (StatusCode::NOT_FOUND, "FILES_SHARE_USER_NOT_FOUND"));
    assert_eq!((status2, &v2), (status, &v), "no difference to tell");
    let hash = e.alice.hash.clone();
    crate::db::server::with_server_db(&db, move |c| crate::db::server::set_disabled(c, ALICE, &hash, None)).await.unwrap();

    // Sharing with someone who is there is not counted ...
    for _ in 0..3 {
        assert_eq!(share(ALICE).await.0, StatusCode::CREATED);
    }
    // ... misses are, and past the limit every lookup waits.
    for i in 2..crate::routes::files_share::lookup_misses::MISSES {
        assert_eq!(share(&format!("nobody{i}@example.com")).await.0, StatusCode::NOT_FOUND);
    }
    let (status, v) = share(ALICE).await;
    assert_eq!((status, code(&v)), (StatusCode::TOO_MANY_REQUESTS, "FILES_SHARE_LOOKUP_LIMIT"));
    // Alice is not affected.
    let file = e.upload(None, "a.txt", b"x").await;
    let (status, _) = e.json(Some(&e.alice), "POST", &format!("/api/files/{file}/shares"), Some(json!({ "login": BOB }))).await;
    assert_eq!(status, StatusCode::CREATED);
}

#[tokio::test]
async fn sharing_is_off_with_its_switch() {
    let e = env(|c| c.files_sharing = false).await;
    let id = e.upload(None, "a.txt", b"x").await;
    let (status, v) = e.json(Some(&e.alice), "POST", &format!("/api/files/{id}/shares"), Some(json!({ "login": BOB }))).await;
    assert_eq!((status, code(&v)), (StatusCode::FORBIDDEN, "FILES_SHARING_DISABLED"));
}
