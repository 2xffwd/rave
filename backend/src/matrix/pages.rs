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
//! - **Deletions and edits:** a deletion (redaction) or an edit that comes
//!   in by sync changes the kept page at once ([`Pages::follow`]): a deleted
//!   message (and its quotes) keeps only its place, as a `redacted` one, and
//!   an edited one takes the new text. A deletion that may have been of an
//!   edit shown on the page forgets the page. A render that started before
//!   such a change, or before a [`Pages::forget`], does not keep its page
//!   ([`Pages::generation`]).

use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};

use matrix_sdk::{Client, Room};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::Mutex;

use super::rooms::Shown;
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
/// Opening a room again within this long does not write the index (only
/// the order of the rooms to warm after a restart depends on it).
const OPENED_WRITE_MS: u64 = 10 * 60 * 1000;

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
    /// The `opened` last written to the store by [`Pages::opened`] (0: the
    /// one read from it).
    #[serde(skip)]
    opened_stored: u64,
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
    /// Per room, bumped when its page is changed or forgotten other than by
    /// a render (see [`Pages::save`]).
    generations: std::sync::Mutex<HashMap<String, u64>>,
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

/// What a timeline event changes in a kept page.
#[derive(Debug)]
pub enum Change {
    /// A deletion (redaction) of this event.
    Redacted(String),
    /// An edit of `target` by `sender`, showing as `shown`.
    Edited { target: String, sender: String, shown: Box<Shown> },
}

/// The change a timeline event (as JSON) makes, if any. `vet` takes bridge
/// markers off an edit's new content as for any message
/// ([`super::rooms::RoomMeta::vet_content`]).
pub fn change(event: &Value, vet: impl Fn(&str, &mut Value)) -> Option<Change> {
    match event["type"].as_str()? {
        "m.room.redaction" => {
            let target = event["redacts"].as_str().or_else(|| event["content"]["redacts"].as_str())?;
            Some(Change::Redacted(target.to_string()))
        }
        "m.room.message" if event["content"]["m.relates_to"]["rel_type"] == "m.replace" => {
            let target = event["content"]["m.relates_to"]["event_id"].as_str()?;
            let sender = event["sender"].as_str()?;
            let mut content = event["content"]["m.new_content"].clone();
            vet(sender, &mut content);
            let shown = super::rooms::message_shown(&content)?;
            Some(Change::Edited { target: target.to_string(), sender: sender.to_string(), shown: Box::new(shown) })
        }
        _ => None,
    }
}

/// What a change did to a page.
#[derive(Debug, PartialEq)]
enum Patched {
    Changed,
    Unchanged,
    /// The deleted event is not on the page, but it may be an edit of a
    /// message on it (whose text would go back to an older one).
    Unsure,
}

fn is(m: &Value, event: &str) -> bool {
    m["event_id"].as_str() == Some(event)
}

/// A message (or its quote) kept as deleted: only its place, as the
/// timeline shows a redacted event (`kind: redacted`, no content). A
/// deletion the user kept ("Keep messages others delete") is shown again
/// when the page is ([`crate::routes::chat::show_kept`]).
fn redact(page: &mut Page, event: &str) -> Patched {
    let mut changed = false;
    for m in page.messages.iter_mut() {
        if is(m, event) && m["kind"] != "redacted" {
            if let Some(o) = m.as_object_mut() {
                for key in ["body", "formatted", "msgtype", "filename", "call_type", "system", "profile_id", "poll", "media", "in_reply_to", "previews_event"] {
                    o.insert(key.into(), Value::Null);
                }
                for key in ["call_missed", "forwarded", "disappearing", "contact", "edited", "editable", "redactable"] {
                    o.insert(key.into(), Value::Bool(false));
                }
                o.insert("link_previews".into(), Value::Array(Vec::new()));
                o.insert("reactions".into(), Value::Array(Vec::new()));
                o.insert("kind".into(), "redacted".into());
                o.remove("deleted");
            }
            changed = true;
        }
        let quote = &mut m["in_reply_to"];
        if is(quote, event) && quote["kind"] != "redacted" {
            for key in ["body", "msgtype", "filename"] {
                quote[key] = Value::Null;
            }
            quote["kind"] = "redacted".into();
            changed = true;
        }
    }
    if changed {
        Patched::Changed
    } else if page.messages.iter().any(|m| m["edited"] == true) {
        Patched::Unsure
    } else {
        Patched::Unchanged
    }
}

/// A message (and its quotes) showing its edit's text. Only the sender's
/// own edit counts, and not of a deleted message.
fn edit(page: &mut Page, target: &str, sender: &str, shown: &Shown) -> Patched {
    let mut changed = false;
    for m in page.messages.iter_mut() {
        if is(m, target) && m["sender"] == sender && m["kind"] != "redacted" && m.get("deleted").is_none() {
            if let Some(o) = m.as_object_mut() {
                o.insert("kind".into(), shown.kind.into());
                o.insert("body".into(), shown.body.clone().into());
                o.insert("formatted".into(), shown.formatted.clone().into());
                o.insert("msgtype".into(), shown.msgtype.clone().into());
                o.insert("filename".into(), shown.filename.clone().into());
                // The previews were of the text before; a render brings the new ones.
                o.insert("link_previews".into(), Value::Array(Vec::new()));
                o.insert("previews_event".into(), Value::Null);
                o.insert("edited".into(), (!shown.hide_edited).into());
            }
            changed = true;
        }
        let quote = &mut m["in_reply_to"];
        if is(quote, target) && quote["sender"] == sender && quote["kind"] != "redacted" {
            quote["kind"] = shown.kind.into();
            quote["body"] = shown.body.clone().into();
            quote["msgtype"] = shown.msgtype.clone().into();
            quote["filename"] = shown.filename.clone().into();
            changed = true;
        }
    }
    if changed { Patched::Changed } else { Patched::Unchanged }
}

/// The event is a reaction (a deletion of one changes no text). The type
/// stays when an event is redacted, so this holds after the SDK applied
/// the deletion too; an event not in the store is taken as not one.
async fn is_reaction(room: &Room, event: &str) -> bool {
    let Ok(id) = matrix_sdk::ruma::EventId::parse(event) else { return false };
    let client = room.client();
    let Some(cache) = client.event_cache() else { return false };
    let Ok((cache, _handles)) = cache.room(room.room_id()).await else { return false };
    match cache.find_event(&id).await {
        Ok(Some(ev)) => ev.raw().get_field::<String>("type").ok().flatten().as_deref() == Some("m.reaction"),
        _ => false,
    }
}

impl Pages {
    /// `owner`: the name the user's chat secrets are bound to; `account`:
    /// `main` or `external`.
    pub fn new(client: Client, sealer: SecretBox, owner: &str, account: &str) -> Self {
        Pages { client, sealer, bound: format!("{owner}|{account}"), index: Mutex::new(None), generations: Default::default() }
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

    /// The user opened the room now. Written to the store when the room is
    /// new to the index or the time stored is over [`OPENED_WRITE_MS`] old
    /// (the next save writes the time too).
    pub async fn opened(&self, room: &str, now: u64) {
        let mut g = self.index().await;
        let index = g.get_or_insert_with(Index::default);
        let entry = index.rooms.entry(room.to_string()).or_default();
        let stored = if entry.opened_stored > 0 { entry.opened_stored } else { entry.opened };
        let write = stored == 0 || now.saturating_sub(stored) >= OPENED_WRITE_MS;
        entry.opened = now;
        if write {
            entry.opened_stored = now;
            self.store_index(index).await;
        }
    }

    /// The room's generation: a render takes it before it starts and gives
    /// it to [`Self::save`].
    pub fn generation(&self, room: &str) -> u64 {
        self.generations.lock().unwrap_or_else(|e| e.into_inner()).get(room).copied().unwrap_or(0)
    }

    fn bump(&self, room: &str) {
        *self.generations.lock().unwrap_or_else(|e| e.into_inner()).entry(room.to_string()).or_default() += 1;
    }

    /// Keep the room's page (cut to the bounds; unchanged pages are not
    /// written again), and drop what is over the bounds. Not when the page
    /// was changed or forgotten since `generation` was taken (a deletion
    /// came in, or the room's history was removed, during the render).
    pub async fn save(&self, room: &str, page: Page, now: u64, generation: u64) -> Result<(), String> {
        // Compared without the time it was rendered, stored with it.
        let Some((mut page, bytes)) = trimmed(Page { as_of: 0, ..page }) else { return Ok(()) };
        let h = hash(&bytes);
        let mut g = self.index().await;
        if self.generation(room) != generation {
            return Ok(());
        }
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
        self.forget_in(index, room).await;
    }

    async fn forget_in(&self, index: &mut Index, room: &str) {
        self.bump(room);
        if index.rooms.remove(room).is_some() {
            self.store_index(index).await;
        }
        self.remove(&room_key(room)).await;
    }

    /// Change the room's kept page, if it has one, with `f`; written again
    /// (as of when it was rendered) when `f` changed it. A page that cannot
    /// be read or written again is forgotten.
    async fn patch(&self, room: &str, f: impl FnOnce(&mut Page) -> Patched) -> Patched {
        let mut g = self.index().await;
        let index = g.get_or_insert_with(Index::default);
        if !index.rooms.get(room).is_some_and(|e| e.saved > 0) {
            return Patched::Unchanged;
        }
        let Some(mut page) = self.read(&room_key(room)).await.and_then(|b| serde_json::from_slice::<Page>(&b).ok()) else {
            self.forget_in(index, room).await;
            return Patched::Changed;
        };
        let out = f(&mut page);
        if out != Patched::Changed {
            return out;
        }
        self.bump(room);
        let as_of = page.as_of;
        let stored = trimmed(Page { as_of: 0, ..page }).and_then(|(mut page, bytes)| {
            page.as_of = as_of;
            Some((hash(&bytes), serde_json::to_vec(&page).ok()?))
        });
        let Some((h, stored)) = stored else {
            self.forget_in(index, room).await;
            return out;
        };
        if let Err(error) = self.write(&room_key(room), &stored).await {
            tracing::warn!(%error, "Chat: could not change a cached page");
            self.forget_in(index, room).await;
            return out;
        }
        if let Some(entry) = index.rooms.get_mut(room) {
            entry.bytes = stored.len();
            entry.hash = h;
        }
        self.store_index(index).await;
        out
    }

    /// A deletion or an edit came in by sync (see the module): the room's
    /// kept page follows it.
    pub async fn follow(&self, room: &Room, change: Change) {
        let id = room.room_id().as_str();
        match change {
            Change::Redacted(event) => {
                if self.patch(id, |p| redact(p, &event)).await == Patched::Unsure && !is_reaction(room, &event).await {
                    self.forget(id).await;
                }
            }
            Change::Edited { target, sender, shown } => {
                self.patch(id, |p| edit(p, &target, &sender, &shown)).await;
            }
        }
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
        p.save("!a:example.com", page(80), 1_000, 0).await.unwrap();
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
        p.save("!a:example.com", page(3), 1_000, 0).await.unwrap();
        p.save("!a:example.com", page(3), 2_000, 0).await.unwrap();
        assert_eq!(p.get("!a:example.com").await.unwrap().as_of, 1_000, "same content: kept as it was");
        p.save("!a:example.com", page(4), 3_000, 0).await.unwrap();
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
        index.rooms.insert("old".into(), Entry { opened: now - (KEEP_DAYS + 1) * DAY_MS, saved: 1, bytes: 10, hash: 0, ..Default::default() });
        index.rooms.insert("recent".into(), Entry { opened: now - DAY_MS, saved: 1, bytes: 10, hash: 0, ..Default::default() });
        assert_eq!(to_prune(&index, "recent", now), vec!["old".to_string()]);
        // Over the count: the ones opened longest ago go, never `keep`.
        let mut index = Index::default();
        for i in 0..(MAX_ROOMS as u64 + 3) {
            index.rooms.insert(format!("r{i:03}"), Entry { opened: now - 1000 + i, saved: 1, bytes: 10, hash: 0, ..Default::default() });
        }
        let gone = to_prune(&index, "r000", now);
        assert_eq!(gone, vec!["r001", "r002", "r003"]);
        // Over the size.
        let mut index = Index::default();
        index.rooms.insert("a".into(), Entry { opened: now - 3, saved: 1, bytes: ACCOUNT_MAX_BYTES / 2 + 1, hash: 0, ..Default::default() });
        index.rooms.insert("b".into(), Entry { opened: now - 2, saved: 1, bytes: ACCOUNT_MAX_BYTES / 2, hash: 0, ..Default::default() });
        index.rooms.insert("c".into(), Entry { opened: now - 1, saved: 1, bytes: 100, hash: 0, ..Default::default() });
        assert_eq!(to_prune(&index, "c", now), vec!["a".to_string()]);
    }

    #[tokio::test]
    async fn saving_prunes_and_forget_drops() {
        let p = pages().await;
        let now = 100 * DAY_MS;
        p.opened("!old:example.com", now - (KEEP_DAYS + 2) * DAY_MS).await;
        p.save("!old:example.com", page(2), now - (KEEP_DAYS + 2) * DAY_MS, 0).await.unwrap();
        p.save("!new:example.com", page(2), now, 0).await.unwrap();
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

    fn msg_from(i: usize, sender: &str, body: &str) -> Value {
        json!({ "event_id": format!("$e{i}"), "sender": sender, "kind": "message", "body": body, "formatted": null,
                "msgtype": "m.text", "edited": false, "editable": true, "redactable": true, "link_previews": [{ "url": "https://example.com/" }],
                "reactions": [{ "key": "👍", "count": 1 }], "in_reply_to": null, "ts": i })
    }

    fn chat() -> Page {
        let mut reply = msg_from(2, "@bob:example.com", "see above");
        reply["in_reply_to"] = json!({ "event_id": "$e1", "sender": "@alice:example.com", "kind": "message", "body": "my secret", "msgtype": "m.text", "filename": null });
        Page { messages: vec![msg_from(0, "@bob:example.com", "hi"), msg_from(1, "@alice:example.com", "my secret"), reply], utd: 0, prev_available: true, as_of: 7 }
    }

    fn redaction(target: &str) -> Value {
        json!({ "type": "m.room.redaction", "sender": "@alice:example.com", "event_id": "$r", "content": { "redacts": target } })
    }

    fn edit_event(target: &str, sender: &str, body: &str) -> Value {
        json!({ "type": "m.room.message", "sender": sender, "event_id": "$x", "content": {
            "msgtype": "m.text", "body": format!("* {body}"),
            "m.new_content": { "msgtype": "m.text", "body": body },
            "m.relates_to": { "rel_type": "m.replace", "event_id": target } } })
    }

    fn no_vet(_: &str, _: &mut Value) {}

    #[test]
    fn sync_events_say_what_they_change() {
        assert!(matches!(change(&redaction("$e1"), no_vet), Some(Change::Redacted(e)) if e == "$e1"));
        let old_style = json!({ "type": "m.room.redaction", "redacts": "$e2", "content": {} });
        assert!(matches!(change(&old_style, no_vet), Some(Change::Redacted(e)) if e == "$e2"));
        match change(&edit_event("$e1", "@alice:example.com", "fixed"), no_vet) {
            Some(Change::Edited { target, sender, shown }) => {
                assert_eq!((target.as_str(), sender.as_str(), shown.body.as_deref()), ("$e1", "@alice:example.com", Some("fixed")));
            }
            other => panic!("{other:?}"),
        }
        assert!(change(&json!({ "type": "m.room.message", "content": { "msgtype": "m.text", "body": "new" } }), no_vet).is_none());
        assert!(change(&json!({ "type": "m.reaction", "content": {} }), no_vet).is_none());
    }

    #[test]
    fn a_deleted_message_keeps_only_its_place() {
        let mut p = chat();
        assert_eq!(redact(&mut p, "$e1"), Patched::Changed);
        let m = &p.messages[1];
        assert_eq!(m["kind"], "redacted");
        assert!(m["body"].is_null() && m["formatted"].is_null() && m["msgtype"].is_null());
        assert_eq!(m["link_previews"], json!([]));
        assert_eq!(m["reactions"], json!([]));
        assert_eq!((m["editable"].clone(), m["redactable"].clone()), (json!(false), json!(false)));
        assert_eq!(m["sender"], "@alice:example.com", "who and when stay");
        let quote = &p.messages[2]["in_reply_to"];
        assert_eq!((quote["kind"].clone(), quote["body"].clone()), (json!("redacted"), Value::Null), "nor in a quote");
        assert!(!serde_json::to_string(&p).unwrap().contains("my secret"));
        assert_eq!(redact(&mut p, "$e1"), Patched::Unchanged, "twice: nothing more");
        assert_eq!(redact(&mut p, "$elsewhere"), Patched::Unchanged, "not on the page, nothing edited");
        p.messages[0]["edited"] = json!(true);
        assert_eq!(redact(&mut p, "$elsewhere"), Patched::Unsure, "maybe the edit shown");
    }

    #[test]
    fn an_edit_shows_at_once_but_only_by_the_sender() {
        let shown = |body: &str| crate::matrix::rooms::message_shown(&json!({ "msgtype": "m.text", "body": body })).unwrap();
        let mut p = chat();
        assert_eq!(edit(&mut p, "$e1", "@bob:example.com", &shown("forged")), Patched::Unchanged, "someone else's edit");
        assert_eq!(edit(&mut p, "$e1", "@alice:example.com", &shown("nothing to see")), Patched::Changed);
        assert_eq!(p.messages[1]["body"], "nothing to see");
        assert_eq!(p.messages[1]["edited"], true);
        assert_eq!(p.messages[1]["link_previews"], json!([]));
        assert_eq!(p.messages[2]["in_reply_to"]["body"], "nothing to see");
        assert!(!serde_json::to_string(&p).unwrap().contains("my secret"));
        redact(&mut p, "$e0");
        assert_eq!(edit(&mut p, "$e0", "@bob:example.com", &shown("back")), Patched::Unchanged, "a deleted message stays deleted");
    }

    async fn follow_in(p: &Pages, room: &str, event: Value) -> Patched {
        match change(&event, no_vet).unwrap() {
            Change::Redacted(e) => p.patch(room, |page| redact(page, &e)).await,
            Change::Edited { target, sender, shown } => p.patch(room, |page| edit(page, &target, &sender, &shown)).await,
        }
    }

    #[tokio::test]
    async fn the_kept_page_follows_deletions_and_edits() {
        let p = pages().await;
        let room = "!a:example.com";
        assert_eq!(follow_in(&p, room, redaction("$e1")).await, Patched::Unchanged, "no page: nothing to do");
        p.save(room, chat(), 1_000, 0).await.unwrap();
        assert_eq!(follow_in(&p, room, redaction("$e1")).await, Patched::Changed);
        let got = p.get(room).await.unwrap();
        assert_eq!(got.messages[1]["kind"], "redacted");
        assert_eq!(got.as_of, 1_000, "still as of its render (the base of the next push)");
        let raw = p.client.state_store().get_custom_value(room_key(room).as_bytes()).await.unwrap().unwrap();
        assert!(p.sealer.open(&p.aad(&room_key(room)), &raw).is_some_and(|(plain, _)| !plain.windows(9).any(|w| w == b"my secret")));
        assert_eq!(follow_in(&p, room, edit_event("$e0", "@bob:example.com", "hello")).await, Patched::Changed);
        assert_eq!(p.get(room).await.unwrap().messages[0]["body"], "hello");
        // The next render replaces the page as before.
        p.save(room, chat(), 2_000, p.generation(room)).await.unwrap();
        assert_eq!(p.get(room).await.unwrap().as_of, 2_000);
    }

    #[tokio::test]
    async fn a_render_from_before_a_change_or_forget_is_not_kept() {
        let p = pages().await;
        let room = "!a:example.com";
        p.save(room, chat(), 1_000, p.generation(room)).await.unwrap();
        // A render starts, a deletion comes in, the render ends.
        let generation = p.generation(room);
        follow_in(&p, room, redaction("$e1")).await;
        p.save(room, chat(), 2_000, generation).await.unwrap();
        let got = p.get(room).await.unwrap();
        assert_eq!((got.as_of, got.messages[1]["kind"].clone()), (1_000, json!("redacted")));
        // The history is removed during a render.
        let generation = p.generation(room);
        p.forget(room).await;
        p.save(room, chat(), 3_000, generation).await.unwrap();
        assert_eq!(p.get(room).await, None);
        // The next render keeps its page again.
        p.save(room, chat(), 4_000, p.generation(room)).await.unwrap();
        assert_eq!(p.get(room).await.unwrap().as_of, 4_000);
    }

    #[tokio::test]
    async fn opening_a_room_again_soon_does_not_write_the_index() {
        let p = pages().await;
        let stored = || async { p.read(INDEX_KEY).await.and_then(|b| serde_json::from_slice::<Index>(&b).ok()).map(|i| i.rooms["!a:example.com"].opened) };
        p.opened("!a:example.com", 1_000).await;
        assert_eq!(stored().await, Some(1_000), "new to the index: written");
        p.opened("!a:example.com", 2_000).await;
        assert_eq!(stored().await, Some(1_000), "soon after: only in memory");
        assert_eq!(p.recent(1, 0).await, vec!["!a:example.com"]);
        p.opened("!a:example.com", 1_000 + OPENED_WRITE_MS).await;
        assert_eq!(stored().await, Some(1_000 + OPENED_WRITE_MS), "the stored time is old: written");
    }
}
