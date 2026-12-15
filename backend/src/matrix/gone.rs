//! Rooms the user was removed from without sync saying so. Continuwuity's
//! sliding sync lists joined rooms only: a room the user was kicked from or
//! banned in (a bridge deleting its portal, also all of them at once on a
//! bridge logout with `cleanup_on_logout`) just stops coming, and the
//! client keeps it as joined. All the list's response says is a lower room
//! count. The server's joined rooms are compared with the client's when that
//! count drops (at most every [`MIN_GAP`]) and now and then besides; a room
//! the server no longer has the user in is marked left (`Room::leave` takes
//! the server's "not in this room" as left), so it leaves the chat list, the
//! badge and the search index, and its kept page (#101) is dropped.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use matrix_sdk::ruma::api::client::membership::{joined_members, joined_rooms};
use matrix_sdk::ruma::api::error::ErrorKind;
use matrix_sdk::ruma::OwnedRoomId;
use matrix_sdk::config::RequestConfig;
use matrix_sdk::Client;
use matrix_sdk_ui::room_list_service::{RoomListLoadingState, RoomListService};
use tokio::sync::Notify;
use tokio::time::Instant;

use super::pages::Pages;
use super::{boards, short};
use crate::realtime::events::{EventBus, MailEvent};

/// First check after start, then this often without a hint.
const FIRST: Duration = Duration::from_secs(30);
const EVERY: Duration = Duration::from_secs(2 * 60);
/// Checks are at least this far apart, however often the count drops.
const MIN_GAP: Duration = Duration::from_secs(5);
/// The server listing no joined room while the client has more than this
/// looks like the server answering wrong: nothing is let go then.
const MAX_GONE: usize = 5;
/// Rooms asked about one by one per check; more wait for the next check.
const MAX_CONFIRM: usize = 50;
/// A room that could not be marked left is tried again after this.
const RETRY_LEAVE: Duration = Duration::from_secs(6 * 3600);

/// The check's requests: a few retries, not the client's endless ones (a
/// room the server fails on must not hold up the others).
fn asking() -> RequestConfig {
    RequestConfig::short_retry().timeout(Duration::from_secs(30))
}

/// What the check needs.
pub struct Gone {
    pub client: Client,
    pub bus: Arc<EventBus>,
    pub pages: Arc<Pages>,
    pub user: String,
    /// Woken when a room may have gone (the room count dropped).
    pub wake: Arc<Notify>,
}

pub fn spawn(g: Gone) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut failed = HashMap::new();
        let mut wait = FIRST;
        loop {
            // A drop right after start (the sync's first answers) is not
            // held back by FIRST.
            tokio::select! {
                _ = g.wake.notified() => {}
                _ = tokio::time::sleep(wait) => {}
            }
            let started = Instant::now();
            if check(&g, &mut failed).await == Checked::More {
                g.wake.notify_one();
            }
            wait = EVERY;
            tokio::time::sleep_until(started + MIN_GAP).await;
        }
    })
}

/// Wake the check whenever the server's count of the user's rooms drops
/// (the one trace of a kick in Continuwuity's sliding sync).
pub fn watch_count(rooms: Arc<RoomListService>, wake: Arc<Notify>) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let Ok(list) = rooms.all_rooms().await else { return };
        let mut states = list.loading_state();
        let mut last = None;
        loop {
            let now = match states.get() {
                RoomListLoadingState::Loaded { maximum_number_of_rooms } => maximum_number_of_rooms,
                RoomListLoadingState::NotLoaded => None,
            };
            if dropped(last, now) {
                wake.notify_one();
            }
            last = now.or(last);
            if states.next().await.is_none() {
                return;
            }
        }
    })
}

/// Whether the room count went down.
fn dropped(last: Option<u32>, now: Option<u32>) -> bool {
    matches!((last, now), (Some(a), Some(b)) if b < a)
}

#[derive(Debug, PartialEq)]
enum Checked {
    Done,
    /// Rooms are left to ask about.
    More,
}

/// The client's joined rooms the server does not list, those that failed
/// to be marked left lately aside; `None` when the server's answer looks
/// wrong (no room at all while the client has several).
fn missing<'a>(ours: &'a [OwnedRoomId], server: &HashSet<OwnedRoomId>, failed: &HashMap<OwnedRoomId, Instant>) -> Option<Vec<&'a OwnedRoomId>> {
    if server.is_empty() && ours.len() > MAX_GONE {
        return None;
    }
    Some(ours.iter().filter(|r| !server.contains(*r) && !failed.contains_key(*r)).collect())
}

async fn check(g: &Gone, failed: &mut HashMap<OwnedRoomId, Instant>) -> Checked {
    let (client, user) = (&g.client, g.user.as_str());
    let Ok(server) = client.send(joined_rooms::v3::Request::new()).with_request_config(asking()).await else { return Checked::Done };
    let server: HashSet<_> = server.joined_rooms.into_iter().collect();
    let Some(me) = client.user_id().map(ToOwned::to_owned) else { return Checked::Done };
    failed.retain(|_, at| at.elapsed() < RETRY_LEAVE);
    let ours: Vec<OwnedRoomId> = client.joined_rooms().iter().map(|r| r.room_id().to_owned()).collect();
    let Some(missing) = missing(&ours, &server, failed) else {
        tracing::warn!(user = %short(user), of = ours.len(), "Matrix: the homeserver lists no joined room; none let go");
        return Checked::Done;
    };
    let more = missing.len() > MAX_CONFIRM;
    for id in missing.into_iter().take(MAX_CONFIRM) {
        let Some(room) = client.get_room(id) else { continue };
        // Asked once more, for this room alone, before letting it go: only
        // a clear "not in this room" (or a member list without the user)
        // counts, never a network error.
        let gone = match client.send(joined_members::v3::Request::new(id.clone())).with_request_config(asking()).await {
            Ok(r) => !r.joined.contains_key(&me),
            Err(e) => matches!(e.client_api_error_kind(), Some(ErrorKind::Forbidden | ErrorKind::NotFound)),
        };
        if !gone {
            continue;
        }
        if let Err(e) = room.leave().await {
            failed.insert(id.clone(), Instant::now());
            tracing::warn!(user = %short(user), error = %e, "Matrix: could not mark a room left");
            continue;
        }
        tracing::info!(user = %short(user), "Matrix: a room the user was removed from left the list");
        g.pages.forget(id.as_str()).await;
        if boards::is_board(&room) {
            boards::rooms_changed(user);
        }
        g.bus.publish(user, MailEvent::ChatRoomGone { room: id.to_string() }).await;
    }
    if more { Checked::More } else { Checked::Done }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secret_box::SecretBox;
    use axum::extract::Path;
    use axum::http::StatusCode;
    use axum::response::IntoResponse;
    use axum::routing::{get, post};
    use axum::{Json, Router};
    use matrix_sdk::ruma::{owned_room_id, user_id, RoomId};
    use matrix_sdk::RoomState;
    use serde_json::{json, Value};
    use std::sync::Mutex;

    const KEPT: &str = "!kept:example.com";
    const KICKED: &str = "!kicked:example.com";
    const BUSY: &str = "!busy:example.com";

    /// What the mock homeserver answers: the user's joined rooms, and the
    /// rooms that fail with a server error when asked about.
    #[derive(Default)]
    struct Hs {
        joined: Mutex<Vec<&'static str>>,
        broken: Mutex<Vec<&'static str>>,
        leaves: Mutex<Vec<String>>,
    }

    fn joined_room(id: &str) -> Value {
        let member = json!({"type":"m.room.member","state_key":"@alice:example.com","sender":"@alice:example.com",
            "event_id":format!("$m{}", &id[1..5]),"origin_server_ts":1,"content":{"membership":"join"}});
        json!({"state":{"events":[member]},"timeline":{"events":[],"limited":false}})
    }

    fn forbidden() -> axum::response::Response {
        (StatusCode::FORBIDDEN, Json(json!({"errcode":"M_FORBIDDEN","error":"not in room"}))).into_response()
    }

    /// A client of a mock homeserver, synced into the three rooms.
    async fn setup(hs: Arc<Hs>) -> Gone {
        let app = Router::new()
            .route("/_matrix/client/versions", get(|| async { Json(json!({"versions":["v1.11"]})) }))
            .route("/_matrix/client/v3/sync", get(|| async {
                let join: serde_json::Map<String, Value> = [KEPT, KICKED, BUSY].iter().map(|r| (r.to_string(), joined_room(r))).collect();
                Json(json!({"next_batch":"s1","rooms":{"join":join}}))
            }))
            .route("/_matrix/client/v3/joined_rooms", get({
                let hs = hs.clone();
                move || async move { Json(json!({"joined_rooms": *hs.joined.lock().unwrap()})) }
            }))
            .route("/_matrix/client/v3/rooms/{room}/joined_members", get({
                let hs = hs.clone();
                move |Path(room): Path<String>| async move {
                    if hs.broken.lock().unwrap().contains(&room.as_str()) {
                        return (StatusCode::BAD_GATEWAY, Json(json!({"errcode":"M_UNKNOWN","error":"down"}))).into_response();
                    }
                    if hs.joined.lock().unwrap().contains(&room.as_str()) {
                        return Json(json!({"joined":{"@alice:example.com":{}}})).into_response();
                    }
                    forbidden()
                }
            }))
            // As Continuwuity answers leaving a room one was kicked from.
            .route("/_matrix/client/v3/rooms/{room}/leave", post({
                let hs = hs.clone();
                move |Path(room): Path<String>| async move {
                    hs.leaves.lock().unwrap().push(room);
                    forbidden()
                }
            }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let client = Client::builder().homeserver_url(&url).build().await.unwrap();
        client.restore_session(matrix_sdk::authentication::matrix::MatrixSession {
            meta: matrix_sdk::SessionMeta { user_id: user_id!("@alice:example.com").to_owned(), device_id: "TEST".into() },
            tokens: matrix_sdk::SessionTokens { access_token: "test".into(), refresh_token: None },
        }).await.unwrap();
        client.sync_once(matrix_sdk::config::SyncSettings::default()).await.unwrap();
        let pages = Arc::new(Pages::new(client.clone(), SecretBox::derive(&[3u8; 32], "matrix-page", false), "alice", "main"));
        Gone { client, bus: Arc::new(EventBus::new()), pages, user: "alice".into(), wake: Arc::new(Notify::new()) }
    }

    fn state(g: &Gone, id: &str) -> RoomState {
        g.client.get_room(<&RoomId>::try_from(id).unwrap()).unwrap().state()
    }

    fn page() -> super::super::pages::Page {
        super::super::pages::Page { messages: vec![json!({"event_id":"$e1","kind":"message","body":"hello","ts":1})], ..Default::default() }
    }

    #[tokio::test]
    async fn a_kicked_room_is_left_its_page_dropped_and_the_list_told() {
        let hs = Arc::new(Hs::default());
        *hs.joined.lock().unwrap() = vec![KEPT, BUSY];
        let g = setup(hs.clone()).await;
        assert_eq!(g.client.joined_rooms().len(), 3, "sync never said the user was kicked");
        g.pages.save(KICKED, page(), 1_000, g.pages.generation(KICKED)).await.unwrap();
        g.pages.save(KEPT, page(), 1_000, g.pages.generation(KEPT)).await.unwrap();
        let mut events = g.bus.subscribe("alice").await;

        assert_eq!(check(&g, &mut HashMap::new()).await, Checked::Done);

        assert_eq!(state(&g, KICKED), RoomState::Left, "the server's 403 on leave counts as left");
        assert_eq!(state(&g, KEPT), RoomState::Joined);
        assert_eq!(state(&g, BUSY), RoomState::Joined);
        assert_eq!(*hs.leaves.lock().unwrap(), vec![KICKED.to_string()]);
        assert!(g.pages.get(KICKED).await.is_none(), "its kept page (#101) is dropped");
        assert!(g.pages.get(KEPT).await.is_some());
        match events.try_recv().unwrap() {
            MailEvent::ChatRoomGone { room } => assert_eq!(room, KICKED),
            other => panic!("unexpected event {other:?}"),
        }
        assert!(events.try_recv().is_err());
        // Nothing more to do the next time.
        check(&g, &mut HashMap::new()).await;
        assert_eq!(hs.leaves.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn rooms_are_let_go_only_on_a_clear_answer() {
        // A bridge logout that deletes all the user's portals at once is
        // not held back; a server error for one room keeps that room.
        let hs = Arc::new(Hs::default());
        *hs.broken.lock().unwrap() = vec![BUSY];
        let g = setup(hs.clone()).await;
        check(&g, &mut HashMap::new()).await;
        assert_eq!(state(&g, KICKED), RoomState::Left);
        assert_eq!(state(&g, KEPT), RoomState::Left);
        assert_eq!(state(&g, BUSY), RoomState::Joined, "a network error is no answer");
    }

    #[test]
    fn an_empty_answer_with_many_rooms_lets_nothing_go() {
        let ours: Vec<OwnedRoomId> = (0..=MAX_GONE).map(|i| format!("!r{i}:example.com").try_into().unwrap()).collect();
        let none = HashSet::new();
        assert!(missing(&ours, &none, &HashMap::new()).is_none());
        assert_eq!(missing(&ours[..MAX_GONE], &none, &HashMap::new()).unwrap().len(), MAX_GONE);
        // Most rooms gone while the server still lists one: all asked about.
        let server: HashSet<_> = [ours[0].clone()].into();
        assert_eq!(missing(&ours, &server, &HashMap::new()).unwrap().len(), MAX_GONE);
        // A room that failed to be marked left waits.
        let failed = HashMap::from([(owned_room_id!("!r1:example.com"), Instant::now())]);
        assert_eq!(missing(&ours, &server, &failed).unwrap().len(), MAX_GONE - 1);
    }

    #[test]
    fn only_a_lower_room_count_wakes_the_check() {
        assert!(dropped(Some(12), Some(3)));
        assert!(!dropped(Some(3), Some(3)));
        assert!(!dropped(Some(3), Some(4)), "a new room");
        assert!(!dropped(None, Some(3)), "the first count");
        assert!(!dropped(Some(3), None));
    }
}
