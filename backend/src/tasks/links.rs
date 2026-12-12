//! Links between cards (docs/tasks.md "Links between cards"; issue #45):
//! *blocks*, *is blocked by* and *related to*, between cards of the same
//! board (task list), named by their numbers (#12, `super::marks`).
//!
//! - **Stored once**, on one of the two tasks (`tasks.links`, V128); the
//!   other side ("is blocked by" for "blocks") is worked out when tasks are
//!   read ([`attach`]). Rave stores "A blocks B" on B as "B is blocked by
//!   A", so the task that waits carries it; other apps' "blocks" is read too.
//!   - **Shared boards**: the card's `links: [{type, card}]` (the other
//!     card's number), checked as everything another member writes: only
//!     the three types and numbers 1 to [`super::marks::MAX_NUMBER`], each
//!     once, at most [`MAX_CARD_LINKS`]; anything else is left out and the
//!     card stays readable.
//!   - **Rave's own and CalDAV lists**: RELATED-TO lines naming the other
//!     task's UID, RELTYPE=DEPENDS-ON (RFC 9253) for *is blocked by*,
//!     X-RAVE-BLOCKS and X-RAVE-RELATED for the others (`super::vtodo`), so
//!     a CalDAV server keeps them; the row keeps `{type, uid}`.
//!   - **Google lists** have nowhere to put them: kept in Rave (`{type, card}`).
//! - A link to a card the board no longer has (deleted, moved away) is kept
//!   but not shown. A card is **blocked** while a card it is blocked by is
//!   not done.

use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use super::store::{self, sql, TaskView};
use super::{vtodo, Backends, TaskError};
use crate::db;

pub const BLOCKS: &str = "blocks";
pub const BLOCKED_BY: &str = "blocked_by";
pub const RELATED: &str = "related";
/// The link types, in the order a task shows them.
pub const TYPES: [&str; 3] = [BLOCKED_BY, BLOCKS, RELATED];
/// Links one card holds, and one card can be given.
pub const MAX_CARD_LINKS: usize = 50;

/// The other side of a link.
pub fn inverse(kind: &str) -> &'static str {
    match kind {
        BLOCKS => BLOCKED_BY,
        BLOCKED_BY => BLOCKS,
        _ => RELATED,
    }
}

fn known(kind: &str) -> Option<&'static str> {
    TYPES.into_iter().find(|t| *t == kind)
}

/// A link as a task stores it: the other card by its number or its UID.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Stored {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uid: Option<String>,
}

/// A task's stored links (the `tasks.links` column); junk read as none.
pub fn read_stored(s: &str) -> Vec<Stored> {
    serde_json::from_str::<Vec<Stored>>(s).unwrap_or_default().into_iter().filter(|l| known(&l.kind).is_some() && (l.card.is_some() || l.uid.is_some())).collect()
}

pub fn stored_json(links: &[Stored]) -> String {
    json!(links).to_string()
}

/// The links a task's RELATED-TO lines name (Rave's own and CalDAV lists).
pub fn of_todo(t: &vtodo::Todo) -> Vec<Stored> {
    t.links.iter().map(|(k, u)| Stored { kind: k.clone(), card: None, uid: Some(u.clone()) }).collect()
}

/// A card's `links` from another member: a list of `{type, card}`; entries
/// with another type, a number out of range or repeated are left out, past
/// [`MAX_CARD_LINKS`] too. Never makes the card unreadable.
pub fn card_links(v: Option<&Value>) -> Vec<Stored> {
    let mut out: Vec<Stored> = Vec::new();
    for x in v.and_then(Value::as_array).into_iter().flatten() {
        if out.len() >= MAX_CARD_LINKS {
            break;
        }
        let Some(o) = x.as_object() else { continue };
        let Some(kind) = o.get("type").and_then(Value::as_str).and_then(known) else { continue };
        let Some(card) = super::marks::card_number(o.get("card")) else { continue };
        let l = Stored { kind: kind.to_string(), card: Some(card), uid: None };
        if !out.contains(&l) {
            out.push(l);
        }
    }
    out
}

/// Links as a card's content holds them (none: the key removed).
pub fn card_json(links: &[Stored]) -> Value {
    let v: Vec<Value> = links.iter().filter_map(|l| Some(json!({ "type": l.kind, "card": l.card? }))).collect();
    if v.is_empty() { Value::Null } else { Value::Array(v) }
}

/// After a task was stored: on Rave's own and CalDAV lists its links as its
/// RELATED-TO lines name them (other lists keep theirs as they are).
pub fn after_put(conn: &Connection, task_id: &str, list_id: i64, t: &vtodo::Todo) -> Result<(), String> {
    let kind: Option<String> = conn.prepare_cached("SELECT kind FROM task_lists WHERE id = ?1").map_err(sql)?.query_row([list_id], |r| r.get(0)).optional().map_err(sql)?;
    if !kind.as_deref().is_some_and(super::marks::uses_categories) {
        return Ok(());
    }
    conn.prepare_cached("UPDATE tasks SET links = ?2 WHERE id = ?1").map_err(sql)?.execute(params![task_id, stored_json(&of_todo(t))]).map_err(sql)?;
    Ok(())
}

/// A link as a task shows it: the other card's number, Rave id, title and
/// whether it is done.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LinkView {
    #[serde(rename = "type")]
    pub kind: String,
    pub card: i64,
    pub id: String,
    pub title: String,
    pub done: bool,
}

/// Whether a task with these links is blocked: by a card not done.
pub fn blocked(links: &[LinkView]) -> bool {
    links.iter().any(|l| l.kind == BLOCKED_BY && !l.done)
}

// ---------------------------------------------------------------------------
// A list's links, both sides
// ---------------------------------------------------------------------------

struct Node {
    number: Option<i64>,
    uid: String,
    title: String,
    done: bool,
    stored: Vec<Stored>,
}

/// One side of a link as a task shows it, and which stored link makes it.
#[derive(Debug, Clone)]
struct Edge {
    kind: &'static str,
    other: String,
    /// The task that stores it, and the link there.
    holder: String,
    link: Stored,
}

/// The tasks of a list with what links need of them.
pub struct Graph {
    nodes: HashMap<String, Node>,
    by_number: HashMap<i64, String>,
    by_uid: HashMap<String, String>,
}

impl Graph {
    pub fn load(conn: &Connection, list_id: i64) -> Result<Graph, String> {
        let mut st = conn.prepare_cached("SELECT id, uid, number, title, completed, links FROM tasks WHERE list_id = ?1 ORDER BY created_at, id").map_err(sql)?;
        let rows = st
            .query_map([list_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    Node { uid: r.get(1)?, number: r.get(2)?, title: r.get(3)?, done: r.get::<_, i64>(4)? != 0, stored: read_stored(&r.get::<_, String>(5)?) },
                ))
            })
            .map_err(sql)?;
        let mut g = Graph { nodes: HashMap::new(), by_number: HashMap::new(), by_uid: HashMap::new() };
        for row in rows {
            let (id, n) = row.map_err(sql)?;
            if let Some(num) = n.number {
                g.by_number.entry(num).or_insert_with(|| id.clone());
            }
            g.by_uid.entry(n.uid.clone()).or_insert_with(|| id.clone());
            g.nodes.insert(id, n);
        }
        Ok(g)
    }

    /// The task a stored link names.
    fn target(&self, l: &Stored) -> Option<&String> {
        match (&l.uid, l.card) {
            (Some(u), _) => self.by_uid.get(u),
            (None, Some(n)) => self.by_number.get(&n),
            _ => None,
        }
    }

    /// Every link of the list, from both sides, by task.
    fn edges(&self) -> HashMap<String, Vec<Edge>> {
        let mut out: HashMap<String, Vec<Edge>> = HashMap::new();
        for (holder, n) in &self.nodes {
            for l in &n.stored {
                let (Some(kind), Some(other)) = (known(&l.kind), self.target(l)) else { continue };
                if other == holder {
                    continue;
                }
                out.entry(holder.clone()).or_default().push(Edge { kind, other: other.clone(), holder: holder.clone(), link: l.clone() });
                out.entry(other.clone()).or_default().push(Edge { kind: inverse(kind), other: holder.clone(), holder: holder.clone(), link: l.clone() });
            }
        }
        out
    }

    fn view_of(&self, edges: &[Edge]) -> Vec<LinkView> {
        let mut seen = HashSet::new();
        let mut out: Vec<LinkView> = edges
            .iter()
            .filter(|e| seen.insert((e.kind, e.other.clone())))
            .filter_map(|e| {
                let n = self.nodes.get(&e.other)?;
                Some(LinkView { kind: e.kind.to_string(), card: n.number?, id: e.other.clone(), title: n.title.clone(), done: n.done })
            })
            .collect();
        out.sort_by_key(|l| (TYPES.iter().position(|t| *t == l.kind), l.card));
        out
    }

    /// A task's links as it shows them.
    #[cfg(test)]
    fn links_of(&self, id: &str) -> Vec<LinkView> {
        self.edges().get(id).map(|e| self.view_of(e)).unwrap_or_default()
    }
}

/// Fill in the links of tasks read (both sides) and whether each is blocked.
pub fn attach(conn: &Connection, tasks: &mut [TaskView]) -> Result<(), String> {
    let lists: HashSet<i64> = tasks.iter().map(|t| t.list_id).collect();
    let mut st = conn.prepare_cached("SELECT EXISTS (SELECT 1 FROM tasks WHERE list_id = ?1 AND links != '[]')").map_err(sql)?;
    for list in lists {
        if st.query_row([list], |r| r.get::<_, i64>(0)).map_err(sql)? == 0 {
            continue;
        }
        let g = Graph::load(conn, list)?;
        let edges = g.edges();
        for t in tasks.iter_mut().filter(|t| t.list_id == list) {
            if let Some(e) = edges.get(&t.id) {
                t.links = g.view_of(e);
                t.blocked = blocked(&t.links);
            }
        }
    }
    Ok(())
}

/// A task's links as the user (or an agent) sets them: all of them.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct LinkInput {
    #[serde(rename = "type")]
    pub kind: String,
    pub card: i64,
}

/// A task's links as the user (or an agent) sets them: all of them, or some
/// added and some taken away, so links someone else made meanwhile stay.
#[derive(Debug, Clone, PartialEq)]
pub enum LinksWant {
    All(Vec<LinkInput>),
    Change { add: Vec<LinkInput>, remove: Vec<LinkInput> },
}

/// What setting a task's links to `want` stores: the tasks whose stored
/// links change, with all their links. `by_uid`: the list names tasks by
/// UID (Rave's own and CalDAV lists), else by number. Removing a link takes
/// it from whichever task stores it; a new *blocks* goes on the other task
/// as *is blocked by*.
fn plan(g: &Graph, me: &str, want: &[(&'static str, String)], by_uid: bool) -> HashMap<String, Vec<Stored>> {
    let edges = g.edges();
    let mine: Vec<Edge> = edges.get(me).cloned().unwrap_or_default();
    let mut out: HashMap<String, Vec<Stored>> = HashMap::new();
    let links_of = |out: &mut HashMap<String, Vec<Stored>>, id: &str| -> bool {
        if !out.contains_key(id) {
            let Some(n) = g.nodes.get(id) else { return false };
            out.insert(id.to_string(), n.stored.clone());
        }
        true
    };
    let wanted: HashSet<(&str, &str)> = want.iter().map(|(k, o)| (*k, o.as_str())).collect();
    for e in &mine {
        if !wanted.contains(&(e.kind, e.other.as_str())) && links_of(&mut out, &e.holder) {
            out.get_mut(&e.holder).expect("just put").retain(|l| *l != e.link);
        }
    }
    let have: HashSet<(&str, &str)> = mine.iter().map(|e| (e.kind, e.other.as_str())).collect();
    let name = |id: &str| -> Option<Stored> {
        let n = g.nodes.get(id)?;
        Some(if by_uid { Stored { kind: String::new(), card: None, uid: Some(n.uid.clone()) } } else { Stored { kind: String::new(), card: Some(n.number?), uid: None } })
    };
    for (kind, other) in want {
        if have.contains(&(*kind, other.as_str())) {
            continue;
        }
        // "Blocks" is kept on the card that waits, when it can be named.
        let (holder, kind, target) = match (*kind, name(me)) {
            (BLOCKS, Some(me_ref)) => (other.as_str(), BLOCKED_BY, Some(me_ref)),
            (k, _) => (me, k, name(other)),
        };
        let Some(mut link) = target else { continue };
        link.kind = kind.to_string();
        if links_of(&mut out, holder) {
            let l = out.get_mut(holder).expect("just put");
            if !l.contains(&link) {
                l.push(link);
            }
        }
    }
    out.retain(|id, links| g.nodes.get(id).is_some_and(|n| n.stored != *links));
    out
}

fn internal(e: String) -> TaskError {
    TaskError::Internal(e)
}

/// Set a task's links (all of them, to cards of its own list by number):
/// written to whichever tasks store them, on a shared board as card changes
/// (no notice: an edit), on Rave's own and CalDAV lists as RELATED-TO (on
/// the server), on Google lists in Rave.
pub async fn set(b: &Backends<'_>, pool: &db::pool::DbPoolManager, user: &str, id: &str, want: &LinksWant) -> Result<TaskView, TaskError> {
    let (tid, want) = (id.to_string(), want.clone());
    let found = db::pool::with_user_db(pool, user, move |c| {
        let Some(s) = store::stored(c, &tid)? else { return Ok(None) };
        let g = Graph::load(c, s.list_id)?;
        Ok(Some((s, g)))
    })
    .await
    .map_err(internal)?;
    let (s, g) = found.ok_or(TaskError::NotFound)?;
    if !s.can_write {
        return Err(TaskError::ReadOnly);
    }
    let changes = changes_for(&g, &s.id, &s.kind, &want)?;
    match s.kind.as_str() {
        "matrix" => {
            let (tid, want) = (s.id.clone(), want.clone());
            db::pool::with_user_db(pool, user, move |c| change_on_board(c, &tid, &want)).await.map_err(internal)??;
            super::shared::wake(user);
        }
        "local" | "caldav" => {
            // The task itself first: a refusal there changes nothing else.
            let mut order: Vec<(String, Vec<Stored>)> = changes.into_iter().collect();
            order.sort_by_key(|(id, _)| *id != s.id);
            for (tid, links) in order {
                let pairs = links.iter().filter_map(|l| Some((l.kind.clone(), l.uid.clone().or_else(|| g.target(l).and_then(|t| g.nodes.get(t)).map(|n| n.uid.clone()))?))).collect();
                super::update_with(b, pool, user, &tid, &vtodo::Patch { links: Some(pairs), ..vtodo::Patch::default() }).await?;
            }
        }
        _ => {
            db::pool::with_user_db(pool, user, move |c| {
                let tx = store::write_tx(c)?;
                for (tid, links) in &changes {
                    super::hooks::touch(&tx, tid, None)?;
                    tx.execute("UPDATE tasks SET links = ?2 WHERE id = ?1", params![tid, stored_json(links)]).map_err(sql)?;
                }
                tx.commit().map_err(sql)
            })
            .await
            .map_err(internal)?;
        }
    }
    super::view(pool, user, s.id.clone()).await
}

/// One link asked for, checked: a type, and a card of the list that is not
/// the task itself.
fn pick(g: &Graph, me: &str, w: &LinkInput) -> Result<(&'static str, String), TaskError> {
    let k = known(w.kind.trim()).ok_or_else(|| TaskError::Invalid(format!("Not a link type: use {}", TYPES.join(", "))))?;
    let other = g.by_number.get(&w.card).ok_or_else(|| TaskError::Invalid(format!("No card #{} on this board", w.card)))?;
    if other == me {
        return Err(TaskError::Invalid("A card cannot be linked to itself".into()));
    }
    Ok((k, other.clone()))
}

/// What setting task `me`'s links to `want` changes, checked: the types,
/// cards of the list (not itself), at most [`MAX_CARD_LINKS`]. A change
/// goes on the task's links as the list has them now.
fn changes_for(g: &Graph, me: &str, kind: &str, want: &LinksWant) -> Result<HashMap<String, Vec<Stored>>, TaskError> {
    let mut picked: Vec<(&'static str, String)> = Vec::new();
    let put = |p: (&'static str, String), picked: &mut Vec<(&'static str, String)>| {
        if !picked.contains(&p) {
            picked.push(p);
        }
    };
    match want {
        LinksWant::All(all) => {
            for w in all {
                put(pick(g, me, w)?, &mut picked);
            }
        }
        LinksWant::Change { add, remove } => {
            for e in g.edges().get(me).into_iter().flatten() {
                put((e.kind, e.other.clone()), &mut picked);
            }
            // A link taken away that is no longer there (or names no card): nothing to take.
            for w in remove {
                if let (Some(k), Some(other)) = (known(w.kind.trim()), g.by_number.get(&w.card)) {
                    picked.retain(|(x, o)| !(*x == k && o == other));
                }
            }
            for w in add {
                put(pick(g, me, w)?, &mut picked);
            }
        }
    }
    if picked.len() > MAX_CARD_LINKS {
        return Err(TaskError::Invalid(format!("At most {MAX_CARD_LINKS} links")));
    }
    let changes = plan(g, me, &picked, super::marks::uses_categories(kind));
    if changes.values().any(|l| l.len() > MAX_CARD_LINKS) {
        return Err(TaskError::Invalid(format!("At most {MAX_CARD_LINKS} links on a card")));
    }
    Ok(changes)
}

/// Set a shared card's links (all of them, as [`set`] does), in the user's database.
#[cfg(test)]
pub fn set_on_board(conn: &Connection, task_id: &str, want: &[LinkInput]) -> Result<Result<(), TaskError>, String> {
    change_on_board(conn, task_id, &LinksWant::All(want.to_vec()))
}

/// Set or change a shared card's links on the board as the user's database has it now.
pub fn change_on_board(conn: &Connection, task_id: &str, want: &LinksWant) -> Result<Result<(), TaskError>, String> {
    let Some(s) = store::stored(conn, task_id)? else { return Ok(Err(TaskError::NotFound)) };
    let g = Graph::load(conn, s.list_id)?;
    match changes_for(&g, &s.id, &s.kind, want) {
        Ok(changes) => set_cards(conn, &changes),
        Err(e) => Ok(Err(e)),
    }
}

/// Shared cards' new links, in one transaction (each card one change).
fn set_cards(conn: &Connection, changes: &HashMap<String, Vec<Stored>>) -> Result<Result<(), TaskError>, String> {
    let tx = store::write_tx(conn)?;
    for (tid, links) in changes {
        let Some(t) = super::shared::target(&tx, tid)? else { return Ok(Err(TaskError::NotFound)) };
        if !t.can_write {
            return Ok(Err(TaskError::ReadOnly));
        }
        let before = super::shared::visible_content(&tx, t.list_id, &t.card)?;
        let mut p = Map::new();
        p.insert("links".into(), card_json(links));
        if before.get("links").unwrap_or(&Value::Null) == &p["links"] {
            continue;
        }
        let after = super::shared::apply_patch(&before, &p);
        if !matches!(super::shared::read_card(&Value::Object(after)), super::shared::CardRead::Card(_)) {
            return Ok(Err(TaskError::Invalid("Too long for a shared board".into())));
        }
        super::shared::queue_card_fields(&tx, t.list_id, &t.card, p)?;
    }
    tx.commit().map_err(sql)?;
    Ok(Ok(()))
}

// ---------------------------------------------------------------------------
// Sharing a list and leaving a board
// ---------------------------------------------------------------------------

/// A task's stored links by card number, as a card carries them (links by
/// UID are looked up in the list; ones that name no numbered task go).
pub fn as_card_links(g: &Graph, id: &str) -> Vec<Stored> {
    let Some(n) = g.nodes.get(id) else { return Vec::new() };
    let mut out: Vec<Stored> = Vec::new();
    for l in &n.stored {
        let Some(num) = g.target(l).and_then(|t| g.nodes.get(t)).and_then(|t| t.number) else { continue };
        let s = Stored { kind: l.kind.clone(), card: Some(num), uid: None };
        if !out.contains(&s) && out.len() < MAX_CARD_LINKS {
            out.push(s);
        }
    }
    out
}

/// A task's stored links by UID, as a list of Rave's own keeps them (ones
/// that name no task of the list go).
pub fn as_uid_links(g: &Graph, id: &str) -> Vec<(String, String)> {
    let Some(n) = g.nodes.get(id) else { return Vec::new() };
    let mut out: Vec<(String, String)> = Vec::new();
    for l in &n.stored {
        let Some(t) = g.target(l).and_then(|t| g.nodes.get(t)) else { continue };
        let p = (l.kind.clone(), t.uid.clone());
        if !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

#[cfg(test)]
#[path = "links_tests.rs"]
mod tests;
