//! A shared board's activity log (docs/tasks.md "Activity"; issue #67): every
//! card's history gathered from the board room's timeline, newest first.
//! This module is the part without Matrix; `crate::matrix::board_activity`
//! pages through the room.
//!
//! Each timeline event is read on its own, as the card panel's history reads
//! a card's chain ([`comments::history`] on the event and the content it
//! replaced, `unsigned.prev_content`): a card's content event gives
//! created / deleted / title / notes / due / priority / labels / assigned, its
//! place event moved / archived / restored, and a reply in a card's thread a
//! comment. Every entry names its card (`card`, `task_id` while the card is
//! on the board, `title`) and its [`kind`] for the filters.

// The room side lives in `crate::matrix::board_activity` (feature `matrix`).
#![cfg_attr(not(feature = "matrix"), allow(dead_code))]

use std::collections::HashMap;

use rusqlite::{params, Connection};
use serde_json::{json, Value};

use super::board::Board;
use super::comments::{self, Step};
use super::shared::{self, CardRead, CARD_EVENT, PLACE_EVENT};
use super::store::sql;

/// The kinds the log is filtered by. Each history action belongs to one
/// ([`kind`]).
pub const KINDS: [&str; 7] = ["created", "moved", "comment", "assigned", "deleted", "edited", "archived"];

/// The longest comment text an entry carries (characters).
pub const PREVIEW_CHARS: usize = 300;

/// The filter kind of a history action.
pub fn kind(action: &str) -> &'static str {
    match action {
        "created" => "created",
        "moved" => "moved",
        "comment" => "comment",
        "assigned" => "assigned",
        "deleted" => "deleted",
        "archived" | "restored" => "archived",
        _ => "edited",
    }
}

/// What the log is filtered by: kinds (none: all) and one person.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Filter {
    pub kinds: Vec<&'static str>,
    pub sender: Option<String>,
}

impl Filter {
    /// From the query: `kinds` comma-separated (unknown ones are an error),
    /// `sender` a Matrix ID.
    pub fn parse(kinds: Option<&str>, sender: Option<&str>) -> Result<Filter, String> {
        let mut out = Vec::new();
        for k in kinds.unwrap_or_default().split(',').map(str::trim).filter(|k| !k.is_empty()) {
            let Some(known) = KINDS.iter().find(|x| **x == k) else { return Err(format!("Unknown kind: {k}")) };
            if !out.contains(known) {
                out.push(*known);
            }
        }
        let sender = sender.map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        if let Some(s) = &sender
            && !shared::is_user_id(s)
        {
            return Err("sender is not a Matrix ID".into());
        }
        Ok(Filter { kinds: out, sender })
    }

    pub fn keeps(&self, e: &Value) -> bool {
        (self.kinds.is_empty() || e["kind"].as_str().is_some_and(|k| self.kinds.contains(&k))) && self.sender.as_deref().is_none_or(|s| e["sender"] == s)
    }
}

/// The board's cards as the log names them: the task each is drawn as
/// (none while deleted) and its title, and which card each thread root is.
#[derive(Debug, Clone, Default)]
pub struct Cards {
    cards: HashMap<String, (Option<String>, String)>,
    roots: HashMap<String, String>,
}

impl Cards {
    pub fn read(conn: &Connection, list_id: i64) -> Result<Cards, String> {
        let mut out = Cards::default();
        let mut st = conn.prepare("SELECT card_id, task_id, content_json FROM board_cards WHERE list_id = ?1").map_err(sql)?;
        for r in st.query_map([list_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, String>(2)?))).map_err(sql)? {
            let (card, task, content) = r.map_err(sql)?;
            let content: Value = serde_json::from_str(&content).unwrap_or(Value::Null);
            if let Some(t) = content["thread"].as_str() {
                out.roots.insert(t.to_string(), card.clone());
            }
            out.cards.insert(card, (task, title_of(&content).unwrap_or_default()));
        }
        let mut st = conn.prepare("SELECT root_event, card_id FROM board_threads WHERE list_id = ?1").map_err(sql)?;
        for r in st.query_map([list_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))).map_err(sql)? {
            let (root, card) = r.map_err(sql)?;
            out.roots.entry(root).or_insert(card);
        }
        Ok(out)
    }

    /// The card a thread root starts.
    pub fn card_of_root(&self, root: &str) -> Option<&str> {
        self.roots.get(root).map(String::as_str)
    }

    fn task(&self, card: &str) -> Option<&str> {
        self.cards.get(card).and_then(|(t, _)| t.as_deref())
    }

    fn title(&self, card: &str) -> Option<&str> {
        self.cards.get(card).map(|(_, t)| t.as_str()).filter(|t| !t.is_empty())
    }
}

/// A card content's title (also of one that is not readable as a card).
fn title_of(content: &Value) -> Option<String> {
    match shared::read_card(content) {
        CardRead::Card(f) => Some(f.title),
        _ => None,
    }
    .filter(|t| !t.is_empty())
}

fn step(v: &Value, content: Value) -> Step {
    Step {
        event_id: v["event_id"].as_str().unwrap_or_default().to_string(),
        sender: v["sender"].as_str().unwrap_or_default().to_string(),
        ts: v["origin_server_ts"].as_i64().unwrap_or(0),
        content,
    }
}

/// The content a state event replaced, as the homeserver tells it
/// (`unsigned.prev_content`).
pub fn prev_content(v: &Value) -> Option<&Value> {
    v["unsigned"].get("prev_content").filter(|p| p.is_object())
}

/// The event a state event replaced (`unsigned.replaces_state`).
pub fn replaces(v: &Value) -> Option<&str> {
    v["unsigned"]["replaces_state"].as_str()
}

/// Whether an event is one the log reads: a card's content or place, or a
/// message (a comment, perhaps not decrypted yet).
pub fn wanted(v: &Value) -> bool {
    match v["type"].as_str() {
        Some(CARD_EVENT) | Some(PLACE_EVENT) => v["state_key"].as_str().is_some_and(shared::is_card_id),
        Some("m.room.message") | Some("m.room.encrypted") => comments::thread_of(&v["content"]).is_some(),
        _ => false,
    }
}

/// The log's entries for one timeline event, newest first. `prev`: the
/// content a state event replaced (`None`: unknown, or none when the event
/// replaced nothing); `me` the user's Matrix ID on the board.
pub fn entries(v: &Value, prev: Option<&Value>, cards: &Cards, board: &Board, me: &str) -> Vec<Value> {
    let sender = v["sender"].as_str().unwrap_or_default();
    let (card, mut out, title) = match v["type"].as_str() {
        Some(CARD_EVENT) => {
            let Some(card) = v["state_key"].as_str().filter(|c| shared::is_card_id(c)) else { return Vec::new() };
            let cur = step(v, v["content"].clone());
            let h = match prev {
                Some(p) => comments::history(&[step(v, p.clone()), cur], false, &[], board),
                // The card's first content: it was made.
                None if replaces(v).is_none() => comments::history(&[cur], true, &[], board),
                None => Vec::new(),
            };
            // The title then (a deleted card's from what it was).
            let title = title_of(&v["content"]).or_else(|| prev.and_then(title_of));
            (card, h, title)
        }
        Some(PLACE_EVENT) => {
            let Some(card) = v["state_key"].as_str().filter(|c| shared::is_card_id(c)) else { return Vec::new() };
            let Some(p) = prev else { return Vec::new() };
            (card, comments::history(&[], false, &[step(v, p.clone()), step(v, v["content"].clone())], board), None)
        }
        Some(t @ ("m.room.message" | "m.room.encrypted")) => {
            let content = &v["content"];
            let Some(card) = comments::thread_of(content).and_then(|r| cards.card_of_root(&r).map(str::to_string)) else { return Vec::new() };
            let mut e = json!({ "event_id": v["event_id"], "sender": sender, "ts": v["origin_server_ts"], "action": "comment" });
            if t == "m.room.encrypted" {
                e["utd"] = json!(true);
            } else {
                e["body"] = json!(content["body"].as_str().map(|b| crate::calendar::ics::clip_chars(b.trim(), PREVIEW_CHARS)));
                e["msgtype"] = content["msgtype"].clone();
            }
            let via = content[comments::VIA_KEY].as_str().filter(|x| *x == "agent");
            if let Some(x) = via {
                e["via"] = json!(x);
            }
            return vec![annotate(e, &card, None, cards, me)];
        }
        _ => return Vec::new(),
    };
    let card = card.to_string();
    let via = v["content"]["via"].as_str().filter(|x| *x == "agent");
    out.reverse();
    out.into_iter()
        .map(|mut e| {
            if let Some(x) = via {
                e["via"] = json!(x);
            }
            annotate(e, &card, title.as_deref(), cards, me)
        })
        .collect()
}

fn annotate(mut e: Value, card: &str, title: Option<&str>, cards: &Cards, me: &str) -> Value {
    e["kind"] = json!(kind(e["action"].as_str().unwrap_or_default()));
    e["card"] = json!(card);
    e["task_id"] = json!(cards.task(card));
    e["title"] = json!(title.or_else(|| cards.title(card)));
    e["own"] = json!(!me.is_empty() && e["sender"] == me);
    e
}

/// The board's columns and the user's Matrix ID on it, for [`entries`].
pub fn board_of(conn: &Connection, list_id: i64) -> Result<(Board, String), String> {
    let board: Option<String> = conn.query_row("SELECT board FROM task_lists WHERE id = ?1", params![list_id], |r| r.get(0)).map_err(sql)?;
    let me = shared::room(conn, list_id)?.map(|r| r.user_id).unwrap_or_default();
    Ok((Board::read(board.as_deref()), me))
}

#[cfg(test)]
#[path = "activity_tests.rs"]
mod tests;
