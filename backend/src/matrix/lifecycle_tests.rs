//! A user shut down, deleted or moved: what happens to their chat. Against a
//! mock homeserver and the mock bridge of `bridges::tests`; no real server.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex as StdMutex;

use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};

use super::bridges::tests as bridge_mock;
use super::external::{External, Net};
use super::*;

/// What the mock homeserver saw.
#[derive(Default)]
struct Hs {
    /// Refuse every sign-in.
    refuse_login: AtomicBool,
    logins: StdMutex<Vec<Value>>,
    deactivations: StdMutex<Vec<Value>>,
}

async fn spawn_hs(hs: Arc<Hs>) -> String {
    let app = Router::new()
        .route("/_matrix/client/versions", get(|| async { Json(json!({ "versions": ["v1.11"] })) }))
        .route("/_matrix/client/v3/login", post(|axum::extract::State(hs): axum::extract::State<Arc<Hs>>, Json(b): Json<Value>| async move {
            if hs.refuse_login.load(Ordering::SeqCst) {
                return (StatusCode::FORBIDDEN, Json(json!({ "errcode": "M_FORBIDDEN", "error": "no" }))).into_response();
            }
            hs.logins.lock().unwrap().push(b);
            Json(json!({ "user_id": bridge_mock::ALICE, "access_token": "tok-1", "device_id": "DEV1" })).into_response()
        }))
        .route("/_matrix/client/v3/account/deactivate", post(|axum::extract::State(hs): axum::extract::State<Arc<Hs>>, Json(b): Json<Value>| async move {
            hs.deactivations.lock().unwrap().push(b.clone());
            if b["auth"].is_null() {
                return (
                    StatusCode::UNAUTHORIZED,
                    Json(json!({ "flows": [{ "stages": ["m.login.password"] }], "params": {}, "session": "uia-1" })),
                )
                    .into_response();
            }
            Json(json!({ "id_server_unbind_result": "no-support" })).into_response()
        }))
        .with_state(hs);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

fn manager(dir: &Path, internal: Option<InternalConfig>) -> Arc<MatrixManager> {
    let file_key = vec![9u8; 32];
    Arc::new(MatrixManager {
        data_dir: dir.to_path_buf(),
        session_box: SecretBox::derive(&file_key, "matrix-session", false),
        file_key,
        max_clients: 4,
        clients: Mutex::new(HashMap::new()),
        external: Mutex::new(HashMap::new()),
        event_bus: Arc::new(EventBus::new()),
        internal,
        db: Arc::new(crate::db::pool::DbPoolManager::new(dir.to_string_lossy().into_owned(), 2, Duration::from_secs(600), 10)),
        rebuilds: std::sync::Mutex::new(HashMap::new()),
        ext: External::new(Net::allowing("").unwrap(), true, None),
        demo: false,
    })
}

/// Internal mode with no bridges, against a homeserver nobody asks.
fn internal() -> Option<InternalConfig> {
    let (bridges, _rx) = BridgeLogins::new(Vec::new()).unwrap();
    Some(InternalConfig::for_tests("http://127.0.0.1:9", "chat.example.com", bridges))
}

/// Store an internal account for `user`, as `connect_internal` does.
fn store_account(m: &MatrixManager, user: &str, password: &str) {
    std::fs::create_dir_all(m.data_dir.join(user)).unwrap();
    let plain = serde_json::to_vec(&InternalAccount { user_id: bridge_mock::ALICE.into(), password: password.into() }).unwrap();
    m.write_sealed(&m.account_path(user), &MatrixManager::account_aad(&m.key_name(user)), &plain).unwrap();
}

#[test]
fn users_shut_down_are_not_started_at_boot() {
    let dir = tempfile::tempdir().unwrap();
    let m = manager(dir.path(), internal());
    for (user, sub) in [("aa01", "matrix"), ("bb02", "matrix-ext"), ("cc03", "matrix")] {
        let d = dir.path().join(user).join(sub);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join(SESSION_FILE), b"sealed").unwrap();
    }
    m.db.gate().close("aa01");
    let mut users = m.users_to_start();
    users.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(users, [("bb02".to_string(), Account::External), ("cc03".to_string(), Account::Main)]);
}

#[tokio::test]
async fn chat_turned_off_on_the_server_keeps_the_internal_accounts_stopped() {
    let dir = tempfile::tempdir().unwrap();
    // No MATRIX_MODE=internal any more: the main accounts stay as they are.
    let m = manager(dir.path(), None);
    for (user, sub) in [("aa01", "matrix"), ("bb02", "matrix-ext")] {
        let d = dir.path().join(user).join(sub);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join(SESSION_FILE), b"sealed").unwrap();
    }
    // Chat turned off by the user before (account kept, no session).
    store_account(&m, "cc03", "pw-1");
    assert_eq!(m.users_to_start(), [("bb02".to_string(), Account::External)], "only the user's own Matrix account");
    assert_eq!(m.start_account("aa01", Account::Main).await.unwrap_err(), CHAT_OFF);
    m.resume("aa01");
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(m.running().await, 0);
    assert!(m.internal_off_for("aa01"));
    assert!(m.internal_off_for("cc03"));
    assert!(!m.internal_off_for("bb02"), "never had the server's chat");
    assert!(dir.path().join("aa01/matrix").join(SESSION_FILE).is_file(), "nothing removed");
    assert!(m.load_account("cc03").is_some(), "nothing removed");

    // Chat on again: the same accounts start.
    let m = manager(dir.path(), internal());
    let mut users = m.users_to_start();
    users.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(users, [("aa01".to_string(), Account::Main), ("bb02".to_string(), Account::External)]);
    assert!(!m.internal_off_for("aa01"));
}

#[tokio::test]
async fn a_closed_user_is_not_started_and_stop_user_clears_them() {
    let dir = tempfile::tempdir().unwrap();
    let m = manager(dir.path(), internal());
    m.db.gate().close("aa01");
    let e = m.start_account("aa01", Account::Main).await.unwrap_err();
    assert!(e.contains("shut down"), "{e}");
    m.rebuilds.lock().unwrap().insert("aa01|main".into(), (3, Instant::now()));
    m.rebuilds.lock().unwrap().insert("bb02|main".into(), (1, Instant::now()));
    m.stop_user("aa01").await;
    assert_eq!(m.running().await, 0);
    let left: Vec<String> = m.rebuilds.lock().unwrap().keys().cloned().collect();
    assert_eq!(left, ["bb02|main"]);
    // Open again (signed in): the gate no longer refuses; with no stored
    // session the start fails for that reason instead.
    assert!(m.db.gate().reopen("aa01"));
    assert_eq!(m.start_account("aa01", Account::Main).await.unwrap_err(), "not connected");
}

#[tokio::test]
async fn delete_logs_out_bridge_logins_and_deactivates_the_account() {
    let bridge = Arc::new(bridge_mock::Mock::default());
    let url = bridge_mock::mock(bridge.clone()).await;
    let (bridges, _rx) = BridgeLogins::new(bridges::parse_bridges(&bridge_mock::bridges_json(&url)).unwrap()).unwrap();
    let hs = Arc::new(Hs::default());
    let base = spawn_hs(hs.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let m = manager(dir.path(), Some(InternalConfig::for_tests(&base, "chat.example.com", bridges)));
    store_account(&m, "aa01", "pw-1");

    let r = m.remove_user("aa01").await;
    assert_eq!(r, Removal { bridge_logins: 1, deactivated: true, main_logged_out: false, external_logged_out: false });
    assert_eq!(*bridge.logouts.lock().unwrap(), ["46700000000"]);
    assert_eq!(hs.logins.lock().unwrap()[0]["password"], "pw-1");
    let d = hs.deactivations.lock().unwrap().clone();
    assert_eq!(d.len(), 2, "first for the UIA session, then with the password");
    assert_eq!(d[1]["auth"]["type"], "m.login.password");
    assert_eq!(d[1]["auth"]["password"], "pw-1");
    assert_eq!(d[1]["auth"]["session"], "uia-1");
    assert_eq!(d[1]["auth"]["identifier"]["user"], bridge_mock::ALICE);
    assert_eq!(d[1]["erase"], true);
}

#[tokio::test]
async fn delete_goes_on_when_the_homeserver_refuses() {
    let bridge = Arc::new(bridge_mock::Mock::default());
    let url = bridge_mock::mock(bridge.clone()).await;
    let (bridges, _rx) = BridgeLogins::new(bridges::parse_bridges(&bridge_mock::bridges_json(&url)).unwrap()).unwrap();
    let hs = Arc::new(Hs::default());
    hs.refuse_login.store(true, Ordering::SeqCst);
    let base = spawn_hs(hs.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let m = manager(dir.path(), Some(InternalConfig::for_tests(&base, "chat.example.com", bridges)));
    store_account(&m, "aa01", "pw-1");

    let r = m.remove_user("aa01").await;
    assert_eq!(r.bridge_logins, 1, "the bridges are logged out anyway");
    assert!(!r.deactivated);
    assert!(hs.deactivations.lock().unwrap().is_empty());
    // A user with no chat at all: nothing to do.
    assert_eq!(m.remove_user("bb02").await, Removal::default());
}

#[test]
fn a_moved_directory_opens_under_its_old_name() {
    let dir = tempfile::tempdir().unwrap();
    let m = manager(dir.path(), None);
    store_account(&m, "aa01", "pw-1");
    std::fs::rename(dir.path().join("aa01"), dir.path().join("bb02")).unwrap();
    assert!(m.load_account("bb02").is_none(), "sealed under the old name");
    std::fs::write(dir.path().join("bb02").join(crate::users::shutdown::CHAT_OWNER_FILE), "aa01").unwrap();
    assert_eq!(m.load_account("bb02").unwrap().password, "pw-1");
    // The store key too: the same as before the move.
    let moved = m.store_key("bb02", Account::Main);
    std::fs::rename(dir.path().join("bb02"), dir.path().join("aa01")).unwrap();
    std::fs::remove_file(dir.path().join("aa01").join(crate::users::shutdown::CHAT_OWNER_FILE)).unwrap();
    assert_eq!(moved, m.store_key("aa01", Account::Main));
}
