//! The newest page of each room the user opened, as the timeline route
//! rendered it (#101), so that a room opens at once and catches up after.
//!
//! The SDK keeps the room's events on disk (its event cache store), but a
//! limited sync (after a restart, or a room that was busy while Rave did
//! not look) leaves a gap in front of the new events, and the SDK unloads
//! everything behind the gap: back-pagination has to ask the homeserver
//! before the older events are shown again, which takes up to half a
//! minute on a slow remote homeserver. Here Rave keeps what it showed.
//!
//! - **Where:** in the account's own Matrix store (the SDK's state store,
//!   custom values), next to the events and keys the SDK keeps there; each
//!   value is sealed (AES-GCM) with a key derived from the server key and
//!   bound to the user, the account and the room. It goes with the store:
//!   on disconnect and when the user is deleted.
//! - **What:** the newest [`MESSAGES`] messages of the page as rendered
//!   (what the web app was shown), the undecryptable count and whether there
//!   is more before, and when it was rendered. Nothing that Rave did not
//!   already have decrypted in this store.
//! - **Bounds:** at most [`PAGE_MAX_BYTES`] a room (older messages dropped
//!   first), [`MAX_ROOMS`] rooms and [`ACCOUNT_MAX_BYTES`] an account (the
//!   rooms opened longest ago dropped first); rooms not opened for
//!   [`KEEP_DAYS`] days are dropped.
//! - **Visibility:** a cached page is never served as is: the route filters
//!   it as a fresh one (removed history, #82), and removing a room's history
//!   forgets its page.

use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};

use matrix_sdk::Client;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::Mutex;

use crate::secret_box::SecretBox;

/// Messages kept of a room's page (the web app asks for 50 at first).
pub const MESSAGES: usize = 60;
/// Most bytes (JSON) of one room's page.
pub const PAGE_MAX_BYTES: usize = 512 * 1024;
/// Rooms kept per account at most.
pub const MAX_ROOMS: usize = 100;
/// Most bytes of all pages of one account.
pub const ACCOUNT_MAX_BYTES: usize = 8 * 1024 * 1024;
/// A room not opened for this long is dropped.
pub const KEEP_DAYS: u64 = 30;
const DAY_MS: u64 = 24 * 3600 * 1000;

const INDEX_KEY: &str = "rave.pages.index";

fn room_key(room: &str) -> String {
    format!("rave.pages.room.{room}")
}

/// A room's page as the timeline route answers (without `stale`/`as_of`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Page {
    pub messages: Vec<Value>,
    pub utd: usize,
    pub prev_available: bool,
    /// When it was rendered (ms).
    #[serde(default)]
    pub as_of: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Entry {
    /// When the user last opened the room (ms; 0 if only rendered).
    opened: u64,
    /// When its page was last stored (ms; 0 if none).
    saved: u64,
    bytes: usize,
    hash: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Index {
    rooms: BTreeMap<String, Entry>,
}

/// One account's pages.
pub struct Pages {
    client: Client,
    sealer: SecretBox,
    /// `owner|account`, in each value's associated data.
    bound: String,
    index: Mutex<Option<Index>>,
}

fn hash(bytes: &[u8]) -> u64 {
    let mut h = std::hash::DefaultHasher::new();
    bytes.hash(&mut h);
    h.finish()
}

/// The page cut to the bounds: the newest [`MESSAGES`], then older ones
/// dropped until it fits [`PAGE_MAX_BYTES`]. `None` if not even one fits.
fn trimmed(mut page: Page) -> Option<(Page, Vec<u8>)> {
    if page.messages.len() > MESSAGES {
        page.messages.drain(..page.messages.len() - MESSAGES);
        page.prev_available = true;
    }
    loop {
        let bytes = serde_json::to_vec(&page).ok()?;
        if bytes.len() <= PAGE_MAX_BYTES {
            return Some((page, bytes));
        }
        if page.messages.len() <= 1 {
            return None;
        }
        // Several at a time: a page of big messages is cut in a few rounds.
        let drop = (page.messages.len() / 4).max(1);
        page.messages.drain(..drop);
        page.prev_available = true;
    }
}

/// The rooms to drop: not opened for [`KEEP_DAYS`], then the ones opened
/// longest ago while over [`MAX_ROOMS`] or [`ACCOUNT_MAX_BYTES`]. `keep` is
/// never dropped for size.
fn to_prune(index: &Index, keep: &str, now: u64) -> Vec<String> {
    let old = now.saturating_sub(KEEP_DAYS * DAY_MS);
    let mut out: Vec<String> =
        index.rooms.iter().filter(|(r, e)| *r != keep && e.opened.max(e.saved) < old).map(|(r, _)| r.clone()).collect();
    let mut left: Vec<(&String, &Entry)> = index.rooms.iter().filter(|(r, _)| !out.contains(r)).collect();
    left.sort_by_key(|(_, e)| (e.opened, e.saved));
    let mut count = left.len();
    let mut bytes: usize = left.iter().map(|(_, e)| e.bytes).sum();
    for (room, e) in left {
        if count <= MAX_ROOMS && bytes <= ACCOUNT_MAX_BYTES {
            break;
        }
        if room == keep {
            continue;
        }
        count -= 1;
        bytes -= e.bytes;
        out.push(room.clone());
    }
    out
}

impl Pages {
    /// `owner`: the name the user's chat secrets are bound to; `account`:
    /// `main` or `external`.
    pub fn new(client: Client, sealer: SecretBox, owner: &str, account: &str) -> Self {
        Pages { client, sealer, bound: format!("{owner}|{account}"), index: Mutex::new(None) }
    }

    fn aad(&self, key: &str) -> String {
        format!("matrix-page|{}|{key}", self.bound)
    }

    async fn read(&self, key: &str) -> Option<Vec<u8>> {
        let sealed = self.client.state_store().get_custom_value(key.as_bytes()).await.ok()??;
        self.sealer.open(&self.aad(key), &sealed).map(|(plain, _)| plain)
    }

    async fn write(&self, key: &str, plain: &[u8]) -> Result<(), String> {
        let sealed = self.sealer.seal(&self.aad(key), plain);
        self.client.state_store().set_custom_value_no_read(key.as_bytes(), sealed).await.map_err(|e| e.to_string())
    }

    async fn remove(&self, key: &str) {
        if let Err(error) = self.client.state_store().remove_custom_value(key.as_bytes()).await {
            tracing::warn!(%error, "Chat: could not drop a cached page");
        }
    }

    /// The index, read from the store the first time.
    async fn index(&self) -> tokio::sync::MutexGuard<'_, Option<Index>> {
        let mut g = self.index.lock().await;
        if g.is_none() {
            let index = self.read(INDEX_KEY).await.and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
            *g = Some(index);
        }
        g
    }

    async fn store_index(&self, index: &Index) {
        let Ok(bytes) = serde_json::to_vec(index) else { return };
        if let Err(error) = self.write(INDEX_KEY, &bytes).await {
            tracing::warn!(%error, "Chat: could not store the cached pages' index");
        }
    }

    /// The room's cached page, if any.
    pub async fn get(&self, room: &str) -> Option<Page> {
        if !self.index().await.as_ref().is_some_and(|i| i.rooms.get(room).is_some_and(|e| e.saved > 0)) {
            return None;
        }
        let page = self.read(&room_key(room)).await.and_then(|b| serde_json::from_slice(&b).ok());
        if page.is_none() {
            // Unreadable (another server key, damaged): forget it.
            self.forget(room).await;
        }
        page
    }

    /// The user opened the room now.
    pub async fn opened(&self, room: &str, now: u64) {
        let mut g = self.index().await;
        let index = g.get_or_insert_with(Index::default);
        index.rooms.entry(room.to_string()).or_default().opened = now;
        self.store_index(index).await;
    }

    /// Keep the room's page (cut to the bounds; unchanged pages are not
    /// written again), and drop what is over the bounds.
    pub async fn save(&self, room: &str, page: Page, now: u64) -> Result<(), String> {
        // Compared without the time it was rendered, stored with it.
        let Some((mut page, bytes)) = trimmed(Page { as_of: 0, ..page }) else { return Ok(()) };
        let h = hash(&bytes);
        let mut g = self.index().await;
        let index = g.get_or_insert_with(Index::default);
        let entry = index.rooms.entry(room.to_string()).or_default();
        if entry.saved > 0 && entry.hash == h {
            return Ok(());
        }
        page.as_of = now;
        let stored = serde_json::to_vec(&page).map_err(|e| e.to_string())?;
        self.write(&room_key(room), &stored).await?;
        *entry = Entry { saved: now, bytes: stored.len(), hash: h, ..entry.clone() };
        for gone in to_prune(index, room, now) {
            index.rooms.remove(&gone);
            self.remove(&room_key(&gone)).await;
        }
        self.store_index(index).await;
        Ok(())
    }

    /// Drop the room's page (its history was removed, the user left).
    pub async fn forget(&self, room: &str) {
        let mut g = self.index().await;
        let index = g.get_or_insert_with(Index::default);
        if index.rooms.remove(room).is_some() {
            self.store_index(index).await;
        }
        self.remove(&room_key(room)).await;
    }

    /// The rooms opened most recently (at most `n`, opened since `since`),
    /// newest first: the ones to warm after a restart.
    pub async fn recent(&self, n: usize, since: u64) -> Vec<String> {
        let g = self.index().await;
        let mut rooms: Vec<(&String, &Entry)> = g.as_ref().map(|i| i.rooms.iter().filter(|(_, e)| e.opened >= since && e.opened > 0).collect()).unwrap_or_default();
        rooms.sort_by_key(|(_, e)| std::cmp::Reverse(e.opened));
        rooms.into_iter().take(n).map(|(r, _)| r.clone()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    async fn pages() -> Pages {
        let client = Client::builder().homeserver_url("http://127.0.0.1:9").build().await.unwrap();
        Pages::new(client, SecretBox::derive(&[3u8; 32], "matrix-page", false), "alice", "external")
    }

    fn msg(i: usize, body: &str) -> Value {
        json!({ "event_id": format!("$e{i}"), "kind": "message", "body": body, "ts": i })
    }

    fn page(n: usize) -> Page {
        Page { messages: (0..n).map(|i| msg(i, "hello")).collect(), utd: 0, prev_available: false, as_of: 0 }
    }

    #[tokio::test]
    async fn a_saved_page_comes_back_sealed_and_bounded() {
        let p = pages().await;
        assert_eq!(p.get("!a:example.com").await, None, "miss before anything was saved");
        p.save("!a:example.com", page(80), 1_000).await.unwrap();
        let got = p.get("!a:example.com").await.unwrap();
        assert_eq!(got.messages.len(), MESSAGES);
        assert_eq!(got.messages[0]["event_id"], "$e20", "the newest are kept");
        assert!(got.prev_available, "cut: more before");
        assert_eq!(got.as_of, 1_000);
        // Sealed in the store: no plain text, and bound to the room.
        let raw = p.client.state_store().get_custom_value(room_key("!a:example.com").as_bytes()).await.unwrap().unwrap();
        assert!(!raw.windows(5).any(|w| w == b"hello"));
        p.client.state_store().set_custom_value_no_read(room_key("!b:example.com").as_bytes(), raw).await.unwrap();
        p.opened("!b:example.com", 1_000).await;
        {
            let mut g = p.index().await;
            g.as_mut().unwrap().rooms.get_mut("!b:example.com").unwrap().saved = 1;
        }
        assert_eq!(p.get("!b:example.com").await, None, "a page copied to another room does not open");
        // Another account's key does not open it either.
        let other = Pages::new(p.client.clone(), SecretBox::derive(&[3u8; 32], "matrix-page", false), "bob", "external");
        assert!(other.read(&room_key("!a:example.com")).await.is_none());
    }

    #[tokio::test]
    async fn unchanged_pages_are_not_written_again() {
        let p = pages().await;
        p.save("!a:example.com", page(3), 1_000).await.unwrap();
        p.save("!a:example.com", page(3), 2_000).await.unwrap();
        assert_eq!(p.get("!a:example.com").await.unwrap().as_of, 1_000, "same content: kept as it was");
        p.save("!a:example.com", page(4), 3_000).await.unwrap();
        assert_eq!(p.get("!a:example.com").await.unwrap().as_of, 3_000);
    }

    #[test]
    fn big_pages_drop_older_messages() {
        let big = "x".repeat(100 * 1024);
        let p = Page { messages: (0..10).map(|i| msg(i, &big)).collect(), ..Default::default() };
        let (p, bytes) = trimmed(p).unwrap();
        assert!(bytes.len() <= PAGE_MAX_BYTES);
        assert!(p.prev_available);
        assert_eq!(p.messages.last().unwrap()["event_id"], "$e9");
        let huge = Page { messages: vec![msg(0, &"x".repeat(PAGE_MAX_BYTES))], ..Default::default() };
        assert!(trimmed(huge).is_none());
    }

    #[test]
    fn rooms_not_opened_for_long_and_over_the_bounds_are_pruned() {
        let now = 100 * DAY_MS;
        let mut index = Index::default();
        index.rooms.insert("old".into(), Entry { opened: now - (KEEP_DAYS + 1) * DAY_MS, saved: 1, bytes: 10, hash: 0 });
        index.rooms.insert("recent".into(), Entry { opened: now - DAY_MS, saved: 1, bytes: 10, hash: 0 });
        assert_eq!(to_prune(&index, "recent", now), vec!["old".to_string()]);
        // Over the count: the ones opened longest ago go, never `keep`.
        let mut index = Index::default();
        for i in 0..(MAX_ROOMS as u64 + 3) {
            index.rooms.insert(format!("r{i:03}"), Entry { opened: now - 1000 + i, saved: 1, bytes: 10, hash: 0 });
        }
        let gone = to_prune(&index, "r000", now);
        assert_eq!(gone, vec!["r001", "r002", "r003"]);
        // Over the size.
        let mut index = Index::default();
        index.rooms.insert("a".into(), Entry { opened: now - 3, saved: 1, bytes: ACCOUNT_MAX_BYTES / 2 + 1, hash: 0 });
        index.rooms.insert("b".into(), Entry { opened: now - 2, saved: 1, bytes: ACCOUNT_MAX_BYTES / 2, hash: 0 });
        index.rooms.insert("c".into(), Entry { opened: now - 1, saved: 1, bytes: 100, hash: 0 });
        assert_eq!(to_prune(&index, "c", now), vec!["a".to_string()]);
    }

    #[tokio::test]
    async fn saving_prunes_and_forget_drops() {
        let p = pages().await;
        let now = 100 * DAY_MS;
        p.opened("!old:example.com", now - (KEEP_DAYS + 2) * DAY_MS).await;
        p.save("!old:example.com", page(2), now - (KEEP_DAYS + 2) * DAY_MS).await.unwrap();
        p.save("!new:example.com", page(2), now).await.unwrap();
        assert_eq!(p.get("!old:example.com").await, None);
        assert!(p.client.state_store().get_custom_value(room_key("!old:example.com").as_bytes()).await.unwrap().is_none());
        p.forget("!new:example.com").await;
        assert_eq!(p.get("!new:example.com").await, None);
    }

    #[tokio::test]
    async fn the_rooms_opened_last_are_warmed_and_the_index_survives_a_restart() {
        let p = pages().await;
        for (i, r) in ["!a:example.com", "!b:example.com", "!c:example.com"].iter().enumerate() {
            p.opened(r, 1_000 + i as u64).await;
        }
        p.opened("!x:example.com", 10).await;
        // A new Pages on the same store, as after a restart.
        let again = Pages::new(p.client.clone(), SecretBox::derive(&[3u8; 32], "matrix-page", false), "alice", "external");
        assert_eq!(again.recent(2, 500).await, vec!["!c:example.com", "!b:example.com"]);
        assert_eq!(again.recent(10, 500).await.len(), 3);
    }
}
