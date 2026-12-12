//! *Everything* on a shared board (docs/tasks.md "Notifications"; design:
//! docs/design/board-changes.md step 4): other members' and agents' changes,
//! told in bundles, at most one per board every [`GAP_MS`]. This module is
//! the part without Matrix; `crate::matrix::board_digest` feeds it from the
//! board worker and sends the bundles.
//!
//! - **What counts** ([`card_change`]): a card added, changed, moved to
//!   another column, archived or brought back, deleted, and a comment. A
//!   card's order within its column, its thread root, a renumbering and the
//!   agent mark alone do not.
//! - **Whose**: everyone else's, and changes made with the user's own
//!   account by an agent ([`by_agent`]); never the user's own.
//! - **Bundles** ([`Digests`]): the first change after a quiet time waits
//!   [`GATHER_MS`] for the rest of its burst; the next bundle goes no sooner
//!   than [`GAP_MS`] after the last. A change the user was already told on
//!   its own (assigned to them, a comment on their card, a mention) is not
//!   in it; one the per-member limit held back is.
//! - **The text** ([`summary`], [`Bundle::text`]): per person, what they did
//!   ("Alex moved 3 cards, commented on #42"), cards named by number (else
//!   title) when there is one.

// Used by the board worker (feature `matrix`).
#![cfg_attr(not(feature = "matrix"), allow(dead_code))]

use std::collections::HashMap;

use serde::Serialize;
use serde_json::Value;

use super::comments::VIA_KEY;
use super::shared::{self, CardRead, Place};

/// At most one bundle per board this often (ms).
pub const GAP_MS: i64 = 10 * 60 * 1000;
/// The first change after a quiet time waits this long for the rest (ms).
pub const GATHER_MS: i64 = 60 * 1000;
/// Changes kept per waiting bundle; more are left out.
const MAX_ITEMS: usize = 500;
/// Boards kept before old entries are dropped.
const MAX_KEYS: usize = 4_096;

/// What someone did to a card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Change {
    Added,
    Moved,
    Changed,
    Commented,
    Archived,
    Restored,
    Deleted,
}

impl Change {
    fn verb(self) -> &'static str {
        match self {
            Change::Added => "added",
            Change::Moved => "moved",
            Change::Changed => "changed",
            Change::Commented => "commented on",
            Change::Archived => "archived",
            Change::Restored => "restored",
            Change::Deleted => "deleted",
        }
    }
}

/// Whether an event's content is marked as an agent's (a comment's
/// [`VIA_KEY`], a card's `via`).
pub fn by_agent(content: &Value) -> bool {
    content[VIA_KEY] == "agent" || content["via"] == "agent"
}

/// Keys of a card's content that are not a change of their own.
const QUIET_KEYS: [&str; 4] = ["thread", "number", "via", VIA_KEY];

/// What a card or place event did to the card (`before_*`: what Rave held
/// before it), if it is worth telling.
pub fn card_change(kind: &str, before_content: &Value, before_place: &Value, after: &Value) -> Option<Change> {
    if kind == shared::CARD_EVENT {
        let live = |v: &Value| matches!(shared::read_card(v), CardRead::Card(_));
        return match (live(before_content), live(after)) {
            (false, true) => Some(Change::Added),
            (true, false) => Some(Change::Deleted),
            (false, false) => None,
            (true, true) => {
                let (b, a) = (before_content.as_object()?, after.as_object()?);
                let keys = b.keys().chain(a.keys()).filter(|k| !QUIET_KEYS.contains(&k.as_str()));
                let mut changed = false;
                for k in keys {
                    if b.get(k) != a.get(k) {
                        changed = true;
                        break;
                    }
                }
                changed.then_some(Change::Changed)
            }
        };
    }
    if kind == shared::PLACE_EVENT {
        let (b, a) = (Place::read(before_place), Place::read(after));
        // A new card's first place comes with its content (told as added).
        if b.column.is_empty() {
            return None;
        }
        return match (b.archived, a.archived) {
            (false, true) => Some(Change::Archived),
            (true, false) => Some(Change::Restored),
            _ if !a.column.is_empty() && a.column != b.column => Some(Change::Moved),
            _ => None,
        };
    }
    None
}

/// How a card is named in a bundle: `#42`, else its title.
pub fn card_label(content: &Value) -> String {
    match super::marks::card_number(content.get("number")) {
        Some(n) => format!("#{n}"),
        None => content["title"].as_str().map(|t| format!("\u{201c}{}\u{201d}", crate::calendar::ics::clip_chars(t.trim(), 40))).unwrap_or_default(),
    }
}

/// One change waiting for its bundle.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    /// Who (Matrix ID) and their name on the board.
    pub by: String,
    pub name: String,
    /// Made by an agent (with that account).
    pub agent: bool,
    pub change: Change,
    pub card: String,
    /// [`card_label`].
    pub label: String,
    /// The card's task, when it has one.
    pub task: Option<String>,
}

/// What one person did, in a bundle.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Actor {
    pub name: String,
    pub agent: bool,
    pub changes: Vec<Did>,
}

/// One kind of change of one person: on how many cards, and the card's
/// label when it was one.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Did {
    pub change: Change,
    pub count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub card: Option<String>,
}

/// A bundle ready to tell.
#[derive(Debug, Clone, PartialEq)]
pub struct Bundle {
    pub actors: Vec<Actor>,
    /// The one card it is all about (its task), else none (the board).
    pub task: Option<String>,
}

impl Bundle {
    /// "Alex moved 3 cards, commented on #42; Bob added #7" (English: the
    /// push; the open Rave words it from [`Bundle::actors`]).
    pub fn text(&self) -> String {
        self.actors
            .iter()
            .map(|a| {
                let did = a
                    .changes
                    .iter()
                    .map(|d| match (&d.card, d.count) {
                        (Some(c), _) => format!("{} {c}", d.change.verb()),
                        (None, 1) => format!("{} a card", d.change.verb()),
                        (None, n) => format!("{} {n} cards", d.change.verb()),
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                let who = if a.agent { format!("{} (agent)", a.name) } else { a.name.clone() };
                format!("{who} {did}")
            })
            .collect::<Vec<_>>()
            .join("; ")
    }
}

/// The waiting changes summed up: per person in the order they came, per
/// kind of change in a fixed order, each card once per kind.
pub fn summary(items: &[Item]) -> Bundle {
    let mut order: Vec<(String, bool)> = Vec::new();
    // Per person: their name, and per kind of change its cards (id, label).
    type Cards = std::collections::BTreeMap<Change, Vec<(String, String)>>;
    let mut per: HashMap<(String, bool), (String, Cards)> = HashMap::new();
    for i in items {
        let key = (i.by.clone(), i.agent);
        if !per.contains_key(&key) {
            order.push(key.clone());
        }
        let e = per.entry(key).or_insert_with(|| (i.name.clone(), Default::default()));
        let cards = e.1.entry(i.change).or_default();
        if !cards.iter().any(|(c, _)| *c == i.card) {
            cards.push((i.card.clone(), i.label.clone()));
        }
    }
    let actors = order
        .into_iter()
        .filter_map(|k| {
            let (name, changes) = per.remove(&k)?;
            let changes = changes
                .into_iter()
                .map(|(change, cards)| Did { change, count: cards.len(), card: (cards.len() == 1).then(|| cards[0].1.clone()).filter(|l| !l.is_empty()) })
                .collect();
            Some(Actor { name, agent: k.1, changes })
        })
        .collect();
    let mut cards = items.iter().map(|i| (&i.card, &i.task));
    let task = match cards.next() {
        Some((first, task)) if cards.all(|(c, _)| c == first) => task.clone(),
        _ => None,
    };
    Bundle { actors, task }
}

/// The bundles waiting, per key (user and board), and when each key's last
/// one went.
#[derive(Debug, Default)]
pub struct Digests {
    waiting: HashMap<String, Vec<Item>>,
    sent: HashMap<String, i64>,
}

impl Digests {
    /// Note a change; `Some(ms)`: the first one waiting, send the bundle
    /// ([`Digests::take`]) after that many ms.
    pub fn add(&mut self, key: &str, item: Item, now: i64) -> Option<i64> {
        if let Some(items) = self.waiting.get_mut(key) {
            if items.len() < MAX_ITEMS {
                items.push(item);
            }
            return None;
        }
        if self.sent.len() >= MAX_KEYS {
            self.sent.retain(|_, at| now - *at < GAP_MS);
        }
        self.waiting.insert(key.to_string(), vec![item]);
        let after_last = self.sent.get(key).map_or(0, |at| at + GAP_MS - now);
        Some(GATHER_MS.max(after_last))
    }

    /// The waiting changes, summed up; the key's last bundle went now.
    pub fn take(&mut self, key: &str, now: i64) -> Option<Bundle> {
        let items = self.waiting.remove(key)?;
        self.sent.insert(key.to_string(), now);
        Some(summary(&items))
    }
}

#[cfg(test)]
#[path = "digest_tests.rs"]
mod tests;
