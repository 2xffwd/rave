//! Opening a room at once (#101): `GET /api/chat/rooms/{id}/timeline`
//! renders the room in a background task ([`super::chat::render_page`]); if
//! that takes longer than [`STALE_AFTER`] and Rave has the room's newest page
//! from before ([`crate::matrix::pages`]), the request answers with that,
//! filtered as a fresh page would be, marked `stale: true` and `as_of` (ms,
//! when it was rendered). The render goes on; when it is done its page is
//! kept, and every window that was answered from the cache gets a
//! `ChatTimelineFresh {room, back, base, messages, utd, prev_available}`
//! over the WebSocket: `base` the `as_of` of the cached page it answered,
//! `messages` the fresh page with each message unchanged since then given
//! as its event ID only (the web app puts its copy there).
//!
//! Requests for the same room and length share one render. After a start
//! (first sync done), the rooms the user opened last are rendered once
//! ([`warm_up`]), so the common case is a fresh page within the budget.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use futures::future::{BoxFuture, FutureExt, Shared};
use matrix_sdk::Room;
use serde_json::{json, Value};

use crate::error::AppError;
use crate::matrix::pages::{self, Page};
use crate::matrix::{self, UserClient};
use crate::realtime::events::MailEvent;

/// How long a request waits for the fresh page when there is a cached one.
pub const STALE_AFTER: Duration = Duration::from_millis(400);
/// Messages the web app asks for when it opens a room (`TIMELINE_PAGE`).
pub const OPEN_PAGE: usize = 50;
/// Rooms rendered after a start, at most, opened within [`WARM_WITHIN_MS`].
pub const WARM_ROOMS: usize = 5;
const WARM_WITHIN_MS: u64 = 7 * 24 * 3600 * 1000;
/// Wait after the first sync before warming: the rooms' first updates (a
/// limited timeline that leaves a gap) are still coming in, and a room
/// rendered before its update would need the homeserver again after it.
const WARM_DELAY: Duration = Duration::from_secs(15);

type Render = Shared<BoxFuture<'static, Result<Arc<Page>, String>>>;

/// One render in flight, and the cached page requests were answered with
/// meanwhile (its `as_of` and messages as served).
#[derive(Default)]
struct State {
    done: bool,
    served: Option<(u64, Vec<Value>)>,
}

impl State {
    /// A request answers from the cache: noted, unless the render is done
    /// (then it takes the fresh page).
    fn serve(&mut self, as_of: u64, messages: &[Value]) -> bool {
        if self.done {
            return false;
        }
        if self.served.is_none() {
            self.served = Some((as_of, messages.to_vec()));
        }
        true
    }

    /// The render is done: the cached page someone was answered with.
    fn finish(&mut self) -> Option<(u64, Vec<Value>)> {
        self.done = true;
        self.served.take()
    }
}

#[derive(Clone)]
struct Flight {
    render: Render,
    state: Arc<Mutex<State>>,
}

static FLIGHTS: LazyLock<Mutex<HashMap<String, Flight>>> = LazyLock::new(Default::default);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The render of `room` for `want` messages: the one in flight, else a new
/// one in a background task (logged when slow, `timing::background`), which
/// keeps its page (unless the page was changed or forgotten meanwhile,
/// [`pages::Pages::generation`]) and tells the windows answered from the
/// cache.
fn flight(user: &str, c: Arc<UserClient>, room: Room, want: usize) -> Flight {
    let key = format!("{user}|{}|{}|{want}", c.account.as_str(), room.room_id());
    let user = user.to_string();
    start(key, move |state, mut landing| async move {
        let id = room.room_id().to_string();
        let generation = c.pages.generation(&id);
        let out = matrix::timing::background("timeline", async {
            matrix::timing::note(&c.client, c.account, Some(&id));
            super::chat::render_page(&user, &c, &room, want).await
        })
        .await;
        let out = out.map(Arc::new).map_err(|e| e.to_string());
        if let Ok(page) = &out
            && still_running(&user, &c).await
            && let Err(error) = c.pages.save(&id, (**page).clone(), matrix::now_ms(), generation).await
        {
            tracing::warn!(%error, "Chat: could not keep the room's page");
        }
        landing.land();
        let served = lock(&state).finish();
        if let (Ok(page), Some((base, before))) = (&out, served)
            && let Some(m) = matrix::global()
        {
            let event = fresh_event(&id, want, base, &before, page);
            m.bus().publish(&user, event).await;
        }
        out
    })
}

/// Takes a flight off [`FLIGHTS`] when it lands, or when its task ends
/// without landing (it panicked): the next request for the key starts a
/// new render instead of sharing the failed one for good.
struct Landing {
    key: String,
    state: Arc<Mutex<State>>,
    landed: bool,
}

impl Landing {
    fn land(&mut self) {
        if !self.landed {
            self.landed = true;
            let mut flights = lock(&FLIGHTS);
            if flights.get(&self.key).is_some_and(|f| Arc::ptr_eq(&f.state, &self.state)) {
                flights.remove(&self.key);
            }
        }
    }
}

impl Drop for Landing {
    fn drop(&mut self) {
        self.land();
    }
}

/// The flight for `key`: the one in flight, else `work` in a background
/// task, shared by every request for the key until it lands. A panic in
/// `work` is logged and answers those requests with an error.
fn start<W, Fut>(key: String, work: W) -> Flight
where
    W: FnOnce(Arc<Mutex<State>>, Landing) -> Fut,
    Fut: std::future::Future<Output = Result<Arc<Page>, String>> + Send + 'static,
{
    let mut flights = lock(&FLIGHTS);
    if let Some(f) = flights.get(&key) {
        return f.clone();
    }
    let state = Arc::new(Mutex::new(State::default()));
    let landing = Landing { key: key.clone(), state: state.clone(), landed: false };
    let work = work(state.clone(), landing);
    let task = tokio::spawn(work);
    let render: Render = async move {
        task.await.map_err(|e| {
            if e.is_panic() {
                tracing::error!(error = %e, "Chat: a timeline render panicked");
            }
            e.to_string()
        })?
    }
    .boxed()
    .shared();
    let f = Flight { render, state };
    flights.insert(key, f.clone());
    f
}

/// The client is still the user's running one (not stopped meanwhile, the
/// user not shut down): only then is its page kept.
async fn still_running(user: &str, c: &Arc<UserClient>) -> bool {
    match matrix::global() {
        Some(m) => m.get_account(user, c.account).await.is_some_and(|now| Arc::ptr_eq(&now, c)),
        None => false,
    }
}

/// Whether a cached page can stand in for `want` messages.
fn covers(page: &Page, want: usize) -> bool {
    want <= pages::MESSAGES && (page.messages.len() >= want || !page.prev_available)
}

/// The fresh page for a window that has `before`: messages unchanged since
/// as their event ID.
fn diff(before: &[Value], fresh: &[Value]) -> Vec<Value> {
    let old: HashMap<&str, &Value> = before.iter().filter_map(|m| Some((m["event_id"].as_str()?, m))).collect();
    fresh
        .iter()
        .map(|m| match m["event_id"].as_str() {
            Some(id) if old.get(id).is_some_and(|o| *o == m) => Value::String(id.to_string()),
            _ => m.clone(),
        })
        .collect()
}

fn fresh_event(room: &str, want: usize, base: u64, before: &[Value], page: &Page) -> MailEvent {
    MailEvent::ChatTimelineFresh {
        room: room.to_string(),
        back: want,
        base,
        messages: diff(before, &page.messages),
        utd: page.utd,
        prev_available: page.prev_available,
    }
}

fn answer(page: &Page, stale: bool) -> Value {
    json!({
        "messages": page.messages,
        "utd": page.utd,
        "prev_available": page.prev_available,
        "stale": stale,
        "as_of": if stale { Some(page.as_of) } else { None },
    })
}

/// The timeline route's answer: the fresh page, or within [`STALE_AFTER`]
/// the cached one (see the module).
pub async fn open(user: &str, c: Arc<UserClient>, room: Room, want: usize) -> Result<Value, AppError> {
    let id = room.room_id().to_string();
    let cached = match want <= pages::MESSAGES {
        true => matrix::timing::phase("cache", c.pages.get(&id)).await.filter(|p| covers(p, want)),
        false => None,
    };
    {
        let pages = c.pages.clone();
        let id = id.clone();
        tokio::spawn(async move { pages.opened(&id, matrix::now_ms()).await });
    }
    let f = flight(user, c.clone(), room, want);
    answer_within(cached, f, STALE_AFTER, |mut page| async move {
        super::chat::visible_only(user, &c, &id, &mut page).await?;
        super::chat::show_kept(user, c.account, &mut page.messages).await;
        Ok(page)
    })
    .await
}

/// The fresh page if it comes within `wait` (or there is no cached one),
/// else the cached page after `filter`, noted in the flight for its push.
async fn answer_within<F, Fut>(cached: Option<Page>, f: Flight, wait: Duration, filter: F) -> Result<Value, AppError>
where
    F: FnOnce(Page) -> Fut,
    Fut: std::future::Future<Output = Result<Page, AppError>>,
{
    let fresh = |r: Result<Arc<Page>, String>| r.map(|p| answer(&p, false)).map_err(AppError::InternalError);
    let Some(cached) = cached else { return fresh(f.render.await) };
    tokio::select! {
        r = f.render.clone() => return fresh(r),
        _ = tokio::time::sleep(wait) => {}
    }
    // Not served unfiltered: on an error (the database) the fresh page is
    // waited for after all.
    let cached = match filter(cached).await {
        Ok(cached) => cached,
        Err(error) => {
            tracing::warn!(error = %error, "Chat: could not check a cached page; waiting for the fresh one");
            return fresh(f.render.await);
        }
    };
    if !lock(&f.state).serve(cached.as_of, &cached.messages) {
        return fresh(f.render.await);
    }
    matrix::timing::record("stale", Duration::ZERO);
    Ok(answer(&cached, true))
}

/// After a start: render the rooms opened last (one at a time), so they
/// open fresh within the budget and their pages are current.
pub async fn warm_up(user: &str, c: Arc<UserClient>) {
    tokio::time::sleep(WARM_DELAY).await;
    let since = matrix::now_ms().saturating_sub(WARM_WITHIN_MS);
    let rooms = c.pages.recent(WARM_ROOMS, since).await;
    let started = std::time::Instant::now();
    let mut warmed = 0;
    for id in &rooms {
        let Ok(room) = super::chat::joined_room(&c.client, id) else {
            // Left meanwhile.
            c.pages.forget(id).await;
            continue;
        };
        match flight(user, c.clone(), room, OPEN_PAGE).render.await {
            Ok(_) => warmed += 1,
            Err(error) => tracing::info!(%error, "Chat: could not warm a room"),
        }
    }
    if !rooms.is_empty() {
        tracing::info!(account = c.account.as_str(), rooms = warmed, ms = started.elapsed().as_millis() as u64, "Chat: recently opened rooms warmed");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(id: &str, body: &str) -> Value {
        json!({ "event_id": id, "body": body })
    }

    #[test]
    fn a_cached_page_stands_in_when_it_has_enough() {
        let page = |n: usize, prev| Page { messages: (0..n).map(|i| msg(&format!("$e{i}"), "x")).collect(), prev_available: prev, ..Default::default() };
        assert!(covers(&page(50, true), 50));
        assert!(!covers(&page(20, true), 50), "too few, more before: not");
        assert!(covers(&page(20, false), 50), "the whole room");
        assert!(!covers(&page(60, true), 100), "older messages are never cached");
    }

    #[test]
    fn the_push_carries_only_what_changed() {
        let before = vec![msg("$a", "one"), msg("$b", "two"), msg("$c", "three")];
        let fresh = vec![msg("$b", "two"), msg("$c", "three (edited)"), msg("$d", "four"), json!({ "event_id": null, "body": "sending" })];
        let d = diff(&before, &fresh);
        assert_eq!(d, vec![json!("$b"), msg("$c", "three (edited)"), msg("$d", "four"), json!({ "event_id": null, "body": "sending" })]);
        let e = fresh_event("!r:example.com", 50, 7, &before, &Page { messages: fresh, utd: 1, prev_available: true, as_of: 9 });
        let v = serde_json::to_value(&e).unwrap();
        assert_eq!(v["type"], "ChatTimelineFresh");
        assert_eq!(v["data"]["base"], 7);
        assert_eq!(v["data"]["back"], 50);
        assert_eq!(v["data"]["messages"][0], "$b");
    }

    #[test]
    fn a_render_that_finished_first_is_not_followed_by_a_push() {
        let mut s = State::default();
        assert!(s.serve(5, &[msg("$a", "x")]));
        assert!(s.serve(6, &[]), "a second window: the first page stays the base");
        assert_eq!(s.finish().map(|(base, m)| (base, m.len())), Some((5, 1)));
        assert!(!s.serve(7, &[]), "done: the request takes the fresh page");
        let mut s = State::default();
        assert!(s.finish().is_none(), "nobody answered from the cache: no push");
    }

    fn page(id: &str, as_of: u64) -> Page {
        Page { messages: vec![msg(id, "x")], utd: 0, prev_available: true, as_of }
    }

    fn flight_of(delay: Duration, page: Page) -> Flight {
        let render: Render = async move {
            tokio::time::sleep(delay).await;
            Ok(Arc::new(page))
        }
        .boxed()
        .shared();
        Flight { render, state: Arc::new(Mutex::new(State::default())) }
    }

    async fn keep(p: Page) -> Result<Page, AppError> {
        Ok(p)
    }

    #[tokio::test]
    async fn a_slow_room_answers_from_its_cached_page_and_a_quick_one_fresh() {
        // Slow: the cached page, marked, and noted for the push.
        let f = flight_of(Duration::from_secs(5), page("$fresh", 0));
        let state = f.state.clone();
        let started = std::time::Instant::now();
        let v = answer_within(Some(page("$cached", 7)), f, Duration::from_millis(50), keep).await.unwrap();
        assert!(started.elapsed() < Duration::from_secs(1));
        assert_eq!((v["stale"].clone(), v["as_of"].clone(), v["messages"][0]["event_id"].clone()), (json!(true), json!(7), json!("$cached")));
        assert_eq!(lock(&state).served.as_ref().map(|(base, _)| *base), Some(7));
        // Quick: the fresh page; the cached one is not used.
        let f = flight_of(Duration::from_millis(1), page("$fresh", 0));
        let state = f.state.clone();
        let v = answer_within(Some(page("$cached", 7)), f, Duration::from_millis(500), keep).await.unwrap();
        assert_eq!((v["stale"].clone(), v["messages"][0]["event_id"].clone()), (json!(false), json!("$fresh")));
        assert!(lock(&state).served.is_none());
        // No cached page (a miss): waits for the fresh one.
        let f = flight_of(Duration::from_millis(100), page("$fresh", 0));
        let v = answer_within(None, f, Duration::from_millis(10), keep).await.unwrap();
        assert_eq!(v["stale"], false);
    }

    #[tokio::test]
    async fn the_cached_page_is_filtered_before_it_is_served() {
        let f = flight_of(Duration::from_secs(5), page("$fresh", 0));
        let cached = Page { messages: vec![msg("$removed", "x"), msg("$kept", "y")], utd: 0, prev_available: true, as_of: 3 };
        let v = answer_within(Some(cached), f, Duration::from_millis(10), |mut p| async move {
            let hidden: crate::matrix::index::Removed = [("!r:example.com".to_string(), "$removed".to_string())].into();
            super::super::chat::filter_visible(&mut p, "!r:example.com", None, &hidden);
            Ok(p)
        })
        .await
        .unwrap();
        assert_eq!(v["messages"].as_array().unwrap().len(), 1);
        assert_eq!(v["messages"][0]["event_id"], "$kept");
    }

    #[tokio::test]
    async fn a_cached_page_that_cannot_be_checked_is_not_served() {
        let f = flight_of(Duration::from_millis(100), page("$fresh", 0));
        let state = f.state.clone();
        let v = answer_within(Some(page("$cached", 3)), f, Duration::from_millis(10), |_| async {
            Err(AppError::InternalError("database locked".into()))
        })
        .await
        .unwrap();
        assert_eq!((v["stale"].clone(), v["messages"][0]["event_id"].clone()), (json!(false), json!("$fresh")));
        assert!(lock(&state).served.is_none(), "no push for a page nobody was shown");
    }

    #[tokio::test]
    async fn a_render_that_panics_does_not_stick_to_the_room() {
        let key = "alice|main|!panic:example.com|50".to_string();
        let f = start(key.clone(), |_, landing| async move {
            let _landing = landing;
            if std::hint::black_box(true) {
                panic!("render failed");
            }
            Ok(Arc::new(page("$never", 0)))
        });
        assert!(f.render.await.is_err(), "the requests waiting for it get an error");
        assert!(!lock(&FLIGHTS).contains_key(&key), "and the flight is gone");
        // The next request renders again.
        let f = start(key.clone(), |_, mut landing| async move {
            landing.land();
            Ok(Arc::new(page("$fresh", 0)))
        });
        assert_eq!(f.render.await.unwrap().messages[0]["event_id"], "$fresh");
        assert!(!lock(&FLIGHTS).contains_key(&key));
    }

    #[tokio::test]
    async fn requests_for_a_room_share_one_render() {
        let key = "alice|main|!shared:example.com|50".to_string();
        let runs = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let work = |runs: Arc<std::sync::atomic::AtomicUsize>| {
            move |_: Arc<Mutex<State>>, mut landing: Landing| async move {
                runs.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(50)).await;
                landing.land();
                Ok(Arc::new(page("$fresh", 0)))
            }
        };
        let a = start(key.clone(), work(runs.clone()));
        let b = start(key.clone(), work(runs.clone()));
        let (a, b) = tokio::join!(a.render, b.render);
        assert!(a.is_ok() && b.is_ok());
        assert_eq!(runs.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(!lock(&FLIGHTS).contains_key(&key));
    }

    #[test]
    fn a_cached_page_from_before_a_history_removal_shows_only_what_is_after_it() {
        // #82: the room's history was removed; only `$after` is verified as new.
        let history = crate::matrix::history::Visibility { events: ["$after".to_string(), "$root".to_string()].into(), latest: None };
        let mut p = Page {
            messages: vec![
                msg("$before", "old"),
                json!({ "event_id": "$after", "body": "new", "in_reply_to": { "event_id": "$before" }, "thread_root": "$root" }),
                json!({ "event_id": "$utd", "kind": "utd:unknown" }),
            ],
            utd: 1,
            prev_available: true,
            as_of: 1,
        };
        super::super::chat::filter_visible(&mut p, "!r:example.com", Some(&history), &Default::default());
        assert_eq!(p.messages.len(), 1);
        assert_eq!(p.messages[0]["event_id"], "$after");
        assert!(p.messages[0]["in_reply_to"].is_null(), "no quote of a removed message");
        assert_eq!(p.messages[0]["thread_root"], "$root");
        assert!(!p.prev_available, "nothing before the removal to load");
        assert_eq!(p.utd, 0);
    }

    #[test]
    fn answers_say_whether_they_are_from_the_cache() {
        let p = Page { messages: vec![msg("$a", "x")], utd: 0, prev_available: true, as_of: 42 };
        assert_eq!(answer(&p, true)["stale"], true);
        assert_eq!(answer(&p, true)["as_of"], 42);
        assert_eq!(answer(&p, false)["stale"], false);
        assert!(answer(&p, false)["as_of"].is_null());
    }
}
