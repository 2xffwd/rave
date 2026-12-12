//! Labels, milestones and card numbers on boards (docs/tasks.md "Labels,
//! milestones and numbers"; design: docs/design/task-boards.md §4.3, phase
//! 3b and 3d).
//!
//! - **Definitions** live in the board layout ([`Board`]'s unknown keys, so
//!   a shared board's board event carries them as they are):
//!   `labels: [{id, name, color}]` and
//!   `milestones: [{id, name, date?, state: open|released}]`. Colours are
//!   names from [`LABEL_COLORS`], never free CSS. On a shared board only
//!   managers change them, as columns.
//! - **On a card**: its label ids, one milestone id and its number, in the
//!   `tasks` row (`labels`, `milestone`, `number`, V125).
//!   - A shared board's card holds them in its content (`labels`,
//!     `milestone`, `number`).
//!   - Rave's own and CalDAV lists keep labels as the task's CATEGORIES (a
//!     category named as a label is that label; other categories stay as
//!     they are), so other apps see them. Google Tasks has no categories:
//!     there Rave keeps the labels itself.
//!   - Milestones and numbers of lists that are not shared are Rave's own.
//! - **Numbers** are unique per board and never given twice: a new card
//!   gets the highest number the board has shown plus one. Two members of a
//!   shared board making a card at the same moment can both pick the same
//!   one: the card made later (then by id) is renumbered by its maker's Rave
//!   ([`fix_numbers`]). Cards made before numbers existed are numbered by
//!   their maker's Rave the same way (cards other apps made: by a manager's).
//! - Everything read from another member is checked: ids as column ids,
//!   names up to [`MAX_NAME_CHARS`] without control characters, at most
//!   [`MAX_LABELS`] / [`MAX_MILESTONES`] per board and
//!   [`MAX_CARD_LABELS`] per card, numbers 1 to [`MAX_NUMBER`]; anything else
//!   is left out (an unknown colour reads as gray).

use std::collections::HashSet;

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use super::board::{self, Board, BoardView, LayoutError};
use super::store::{self, sql, TaskView};
use super::vtodo::{self, is_column_id};
use super::{Backends, TaskError};
use crate::db;

/// The colours a label can have.
pub const LABEL_COLORS: [&str; 9] = ["gray", "blue", "red", "green", "yellow", "purple", "pink", "orange", "teal"];
pub const MAX_LABELS: usize = 50;
pub const MAX_MILESTONES: usize = 50;
/// A label's or milestone's name.
pub const MAX_NAME_CHARS: usize = 60;
/// Labels on one card.
pub const MAX_CARD_LABELS: usize = 20;
pub const MAX_NUMBER: i64 = 1_000_000_000;
/// Unknown keys of a label or milestone kept (serialised); more are dropped.
const MAX_ITEM_EXTRA_BYTES: usize = 512;
/// Cards one look renumbers at most (the rest at the next).
const RENUMBER_BATCH: usize = 50;

/// A milestone not released yet, and one that was.
pub const OPEN: &str = "open";
pub const RELEASED: &str = "released";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Label {
    pub id: String,
    pub name: String,
    pub color: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Milestone {
    pub id: String,
    pub name: String,
    /// `YYYY-MM-DD`: when it is planned for, or was released.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    /// open | released
    pub state: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// A board's labels and milestones.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Marks {
    pub labels: Vec<Label>,
    pub milestones: Vec<Milestone>,
}

fn clean_name(v: Option<&Value>) -> Option<String> {
    let n = v?.as_str()?.trim();
    (!n.is_empty() && n.chars().count() <= MAX_NAME_CHARS && !n.chars().any(char::is_control)).then(|| n.to_string())
}

fn is_day(d: &str) -> bool {
    d.len() == 10 && chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").is_ok()
}

fn item_extra(o: &Map<String, Value>, known: &[&str]) -> Map<String, Value> {
    let extra: Map<String, Value> = o.iter().filter(|(k, _)| !known.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect();
    if serde_json::to_string(&extra).map_or(true, |s| s.len() > MAX_ITEM_EXTRA_BYTES) { Map::new() } else { extra }
}

impl Marks {
    /// A layout's labels and milestones as anyone may have written them,
    /// checked: entries with a bad or repeated id or a bad name left out.
    pub fn of(b: &Board) -> Marks {
        let mut ids = HashSet::new();
        let mut labels = Vec::new();
        for v in b.extra.get("labels").and_then(Value::as_array).into_iter().flatten() {
            let Some(o) = v.as_object() else { continue };
            let (Some(id), Some(name)) = (o.get("id").and_then(Value::as_str).filter(|i| is_column_id(i)), clean_name(o.get("name"))) else { continue };
            if labels.len() >= MAX_LABELS || !ids.insert(id.to_string()) {
                continue;
            }
            let color = o.get("color").and_then(Value::as_str).filter(|c| LABEL_COLORS.contains(c)).unwrap_or("gray");
            labels.push(Label { id: id.to_string(), name, color: color.to_string(), extra: item_extra(o, &["id", "name", "color"]) });
        }
        let mut ids = HashSet::new();
        let mut milestones = Vec::new();
        for v in b.extra.get("milestones").and_then(Value::as_array).into_iter().flatten() {
            let Some(o) = v.as_object() else { continue };
            let (Some(id), Some(name)) = (o.get("id").and_then(Value::as_str).filter(|i| is_column_id(i)), clean_name(o.get("name"))) else { continue };
            if milestones.len() >= MAX_MILESTONES || !ids.insert(id.to_string()) {
                continue;
            }
            let date = o.get("date").and_then(Value::as_str).filter(|d| is_day(d)).map(str::to_string);
            let state = if o.get("state").and_then(Value::as_str) == Some(RELEASED) { RELEASED } else { OPEN };
            milestones.push(Milestone { id: id.to_string(), name, date, state: state.to_string(), extra: item_extra(o, &["id", "name", "date", "state"]) });
        }
        Marks { labels, milestones }
    }

    pub fn of_stored(stored: Option<&str>) -> Marks {
        Marks::of(&Board::read(stored))
    }

    /// As the API shows them: unknown keys left out.
    pub fn public(&self) -> Marks {
        Marks {
            labels: self.labels.iter().map(|l| Label { extra: Map::new(), ..l.clone() }).collect(),
            milestones: self.milestones.iter().map(|m| Milestone { extra: Map::new(), ..m.clone() }).collect(),
        }
    }

    pub fn label(&self, id: &str) -> Option<&Label> {
        self.labels.iter().find(|l| l.id == id)
    }

    pub fn milestone(&self, id: &str) -> Option<&Milestone> {
        self.milestones.iter().find(|m| m.id == id)
    }

    /// A label as a person or agent names it: its id, else its name in any case.
    pub fn find_label(&self, want: &str) -> Option<&Label> {
        let want = want.trim();
        self.label(want).or_else(|| self.labels.iter().find(|l| l.name.to_lowercase() == want.to_lowercase()))
    }

    pub fn find_milestone(&self, want: &str) -> Option<&Milestone> {
        let want = want.trim();
        self.milestone(want).or_else(|| self.milestones.iter().find(|m| m.name.to_lowercase() == want.to_lowercase()))
    }

    /// The label ids for labels named by id or name (each once), checked:
    /// `Err` names the first one the board does not have.
    pub fn pick_labels(&self, want: &[String]) -> Result<Vec<String>, String> {
        let mut out: Vec<String> = Vec::new();
        for w in want.iter().map(|w| w.trim()).filter(|w| !w.is_empty()) {
            let l = self.find_label(w).ok_or_else(|| w.chars().take(MAX_NAME_CHARS).collect::<String>())?;
            if !out.contains(&l.id) {
                out.push(l.id.clone());
            }
        }
        Ok(out)
    }

    /// The labels a task's categories name (a category named as a label),
    /// in the board's order.
    pub fn labels_of_categories(&self, categories: &[String]) -> Vec<String> {
        let cats: HashSet<String> = categories.iter().map(|c| c.to_lowercase()).collect();
        self.labels.iter().filter(|l| cats.contains(&l.name.to_lowercase())).map(|l| l.id.clone()).collect()
    }

    /// A task's categories with the labels `ids` set: the categories that
    /// are not labels stay, then the labels' names.
    pub fn categories_with(&self, categories: &[String], ids: &[String]) -> Vec<String> {
        let names: HashSet<String> = self.labels.iter().map(|l| l.name.to_lowercase()).collect();
        let mut out: Vec<String> = categories.iter().filter(|c| !names.contains(&c.to_lowercase())).cloned().collect();
        for id in ids {
            if let Some(l) = self.label(id)
                && !out.iter().any(|c| c.eq_ignore_ascii_case(&l.name))
            {
                out.push(l.name.clone());
            }
        }
        out
    }
}

// ---------------------------------------------------------------------------
// A card's fields (shared boards)
// ---------------------------------------------------------------------------

/// A card's `labels` from another member: strings, at most
/// [`MAX_CARD_LABELS`]; only valid ids kept (each once). `None`: not a list
/// of strings, or too long (the card is not read).
pub fn card_labels(v: Option<&Value>) -> Option<Vec<String>> {
    let all = match v {
        None | Some(Value::Null) => return Some(Vec::new()),
        Some(Value::Array(a)) if a.len() <= MAX_CARD_LABELS => a,
        _ => return None,
    };
    let mut out: Vec<String> = Vec::new();
    for a in all {
        let a = a.as_str()?;
        if is_column_id(a) && !out.iter().any(|x| x == a) {
            out.push(a.to_string());
        }
    }
    Some(out)
}

/// A card's `milestone`: an id, else none.
pub fn card_milestone(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str).filter(|m| is_column_id(m)).map(str::to_string)
}

/// A card's `number`: 1 to [`MAX_NUMBER`], else none.
pub fn card_number(v: Option<&Value>) -> Option<i64> {
    v.and_then(Value::as_i64).filter(|n| (1..=MAX_NUMBER).contains(n))
}

// ---------------------------------------------------------------------------
// Changing the definitions
// ---------------------------------------------------------------------------

/// A label as the user sends it (no id: a new one).
#[derive(Debug, Clone, Deserialize)]
pub struct LabelInput {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub color: Option<String>,
}

/// A milestone as the user sends it (no id: a new one).
#[derive(Debug, Clone, Deserialize)]
pub struct MilestoneInput {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub date: Option<String>,
    /// open (default) | released
    #[serde(default)]
    pub state: Option<String>,
}

fn new_id(prefix: char, taken: &HashSet<String>) -> String {
    loop {
        let id = format!("{prefix}{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
        if !taken.contains(&id) {
            return id;
        }
    }
}

/// A name as the user sends it, checked; `names`: the ones taken (lowercase).
fn input_name(name: &str, names: &mut HashSet<String>) -> Result<String, LayoutError> {
    let n = clean_name(Some(&Value::String(name.to_string()))).ok_or("name")?;
    if !names.insert(n.to_lowercase()) {
        return Err("name");
    }
    Ok(n)
}

/// The layout with the labels the user set (in order; an id keeps a label
/// and whatever else it holds), everything else kept.
pub fn with_labels(stored: Option<&str>, input: &[LabelInput]) -> Result<Board, LayoutError> {
    if input.len() > MAX_LABELS {
        return Err("labels");
    }
    let mut b = Board::read(stored);
    let old = Marks::of(&b);
    let mut ids: HashSet<String> = old.labels.iter().map(|l| l.id.clone()).collect();
    let (mut names, mut seen, mut out) = (HashSet::new(), HashSet::new(), Vec::with_capacity(input.len()));
    for l in input {
        let kept = match l.id.as_deref().map(str::trim).filter(|i| !i.is_empty()) {
            Some(id) => Some(old.label(id).ok_or("label_id")?),
            None => None,
        };
        let id = kept.map_or_else(|| new_id('l', &ids), |k| k.id.clone());
        if !seen.insert(id.clone()) {
            return Err("label_id");
        }
        ids.insert(id.clone());
        let color = l.color.as_deref().map(str::trim).filter(|c| !c.is_empty()).unwrap_or("gray");
        if !LABEL_COLORS.contains(&color) {
            return Err("color");
        }
        out.push(Label { id, name: input_name(&l.name, &mut names)?, color: color.to_string(), extra: kept.map(|k| k.extra.clone()).unwrap_or_default() });
    }
    b.extra.insert("labels".into(), serde_json::to_value(&out).map_err(|_| "labels")?);
    b.format = board::FORMAT;
    b.check()?;
    Ok(b)
}

/// The layout with the milestones the user set (as [`with_labels`]).
pub fn with_milestones(stored: Option<&str>, input: &[MilestoneInput]) -> Result<Board, LayoutError> {
    if input.len() > MAX_MILESTONES {
        return Err("milestones");
    }
    let mut b = Board::read(stored);
    let old = Marks::of(&b);
    let mut ids: HashSet<String> = old.milestones.iter().map(|m| m.id.clone()).collect();
    let (mut names, mut seen, mut out) = (HashSet::new(), HashSet::new(), Vec::with_capacity(input.len()));
    for m in input {
        let kept = match m.id.as_deref().map(str::trim).filter(|i| !i.is_empty()) {
            Some(id) => Some(old.milestone(id).ok_or("milestone_id")?),
            None => None,
        };
        let id = kept.map_or_else(|| new_id('m', &ids), |k| k.id.clone());
        if !seen.insert(id.clone()) {
            return Err("milestone_id");
        }
        ids.insert(id.clone());
        let date = m.date.as_deref().map(str::trim).filter(|d| !d.is_empty()).map(str::to_string);
        if date.as_deref().is_some_and(|d| !is_day(d)) {
            return Err("date");
        }
        let state = match m.state.as_deref().map(str::trim) {
            None | Some("") | Some(OPEN) => OPEN,
            Some(RELEASED) => RELEASED,
            Some(_) => return Err("state"),
        };
        out.push(Milestone { id, name: input_name(&m.name, &mut names)?, date, state: state.to_string(), extra: kept.map(|k| k.extra.clone()).unwrap_or_default() });
    }
    b.extra.insert("milestones".into(), serde_json::to_value(&out).map_err(|_| "milestones")?);
    b.format = board::FORMAT;
    b.check()?;
    Ok(b)
}

/// Labels renamed between two definitions: (old name, new name).
pub fn renamed(before: &Marks, after: &Marks) -> Vec<(String, String)> {
    before
        .labels
        .iter()
        .filter_map(|o| after.label(&o.id).filter(|n| n.name != o.name).map(|n| (o.name.clone(), n.name.clone())))
        .collect()
}

// ---------------------------------------------------------------------------
// The database
// ---------------------------------------------------------------------------

/// A list's labels and milestones.
pub fn of_list(conn: &Connection, list_id: i64) -> Result<Marks, String> {
    Ok(Marks::of_stored(board::stored_layout(conn, list_id)?.flatten().as_deref()))
}

/// Whether a list keeps labels as CATEGORIES (Rave's own and CalDAV lists).
pub fn uses_categories(kind: &str) -> bool {
    matches!(kind, "local" | "caldav")
}

/// After a task of a list was stored: a number when it has none (lists that
/// are not shared), and its labels from its categories for lists that keep
/// them so (others keep theirs as they are).
pub fn after_put(conn: &Connection, task_id: &str, list_id: i64, categories: &[String]) -> Result<(), String> {
    let row: Option<(String, Option<String>)> = conn
        .prepare_cached("SELECT kind, board FROM task_lists WHERE id = ?1")
        .map_err(sql)?
        .query_row([list_id], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()
        .map_err(sql)?;
    let Some((kind, layout)) = row else { return Ok(()) };
    if kind != "matrix" {
        let has: Option<Option<i64>> = conn.prepare_cached("SELECT number FROM tasks WHERE id = ?1").map_err(sql)?.query_row([task_id], |r| r.get(0)).optional().map_err(sql)?;
        if has == Some(None) {
            let n = next_number(conn, list_id)?;
            conn.prepare_cached("UPDATE tasks SET number = ?2 WHERE id = ?1").map_err(sql)?.execute(params![task_id, n]).map_err(sql)?;
            note_number(conn, list_id, n)?;
        }
    }
    if !uses_categories(&kind) {
        return Ok(());
    }
    let ids = if categories.is_empty() || layout.as_deref().is_none_or(|l| !l.contains("\"labels\"")) {
        Vec::new()
    } else {
        Marks::of_stored(layout.as_deref()).labels_of_categories(categories)
    };
    conn.prepare_cached("UPDATE tasks SET labels = ?2 WHERE id = ?1").map_err(sql)?.execute(params![task_id, json!(ids).to_string()]).map_err(sql)?;
    Ok(())
}

/// A list's labels drawn again from its tasks' categories (after its label
/// definitions changed).
pub fn redraw_labels(conn: &Connection, list_id: i64) -> Result<(), String> {
    if !store::list_kind(conn, list_id)?.as_deref().is_some_and(uses_categories) {
        return Ok(());
    }
    let marks = of_list(conn, list_id)?;
    let rows: Vec<(String, String)> = {
        let mut st = conn.prepare("SELECT id, raw FROM tasks WHERE list_id = ?1").map_err(sql)?;
        st.query_map([list_id], |r| Ok((r.get(0)?, r.get(1)?))).map_err(sql)?.collect::<Result<_, _>>().map_err(sql)?
    };
    let mut st = conn.prepare_cached("UPDATE tasks SET labels = ?2 WHERE id = ?1").map_err(sql)?;
    for (id, raw) in rows {
        let cats = vtodo::parse(&raw, chrono_tz::UTC).map(|t| t.categories).unwrap_or_default();
        st.execute(params![id, json!(marks.labels_of_categories(&cats)).to_string()]).map_err(sql)?;
    }
    Ok(())
}

/// Tasks of a list that carry a category named `name` (any case), with all
/// their categories.
pub fn tasks_with_category(conn: &Connection, list_id: i64, name: &str) -> Result<Vec<(String, Vec<String>)>, String> {
    let rows: Vec<(String, String)> = {
        let mut st = conn.prepare("SELECT id, raw FROM tasks WHERE list_id = ?1").map_err(sql)?;
        st.query_map([list_id], |r| Ok((r.get(0)?, r.get(1)?))).map_err(sql)?.collect::<Result<_, _>>().map_err(sql)?
    };
    Ok(rows
        .into_iter()
        .filter_map(|(id, raw)| {
            let cats = vtodo::parse(&raw, chrono_tz::UTC)?.categories;
            cats.iter().any(|c| c.eq_ignore_ascii_case(name)).then_some((id, cats))
        })
        .collect())
}

/// A task's categories with one renamed (`from` in any case).
pub fn rename_category(cats: &[String], from: &str, to: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for c in cats {
        let c = if c.eq_ignore_ascii_case(from) { to.to_string() } else { c.clone() };
        if !out.iter().any(|x| x.eq_ignore_ascii_case(&c)) {
            out.push(c);
        }
    }
    out
}

/// How far above the numbers a board has given or shown another member's
/// card may be numbered and still count as given (a run of cards deleted
/// before the user saw them). A number further up (a member wrote one near
/// [`MAX_NUMBER`]) is not built on: new cards are numbered above the rest.
pub const NUMBER_GAP: i64 = 1_000;

/// The top of a list's numbers: the highest it gave or showed
/// (`top_number`), raised by its tasks' numbers that follow on from it in
/// steps of at most [`NUMBER_GAP`].
fn sane_top(conn: &Connection, list_id: i64) -> Result<i64, String> {
    let stored: i64 = conn.prepare_cached("SELECT COALESCE((SELECT top_number FROM task_lists WHERE id = ?1), 0)").map_err(sql)?.query_row([list_id], |r| r.get(0)).map_err(sql)?;
    let mut st = conn.prepare_cached("SELECT DISTINCT number FROM tasks WHERE list_id = ?1 AND number > ?2 ORDER BY number").map_err(sql)?;
    let mut top = stored;
    for n in st.query_map(params![list_id, stored], |r| r.get::<_, i64>(0)).map_err(sql)? {
        let n = n.map_err(sql)?;
        if n - top > NUMBER_GAP {
            break;
        }
        top = n;
    }
    Ok(top)
}

/// The lowest number no task of the list has.
fn lowest_free(conn: &Connection, list_id: i64) -> Result<i64, String> {
    let n: Option<i64> = conn
        .query_row(
            "SELECT MIN(n) FROM (SELECT 1 AS n UNION ALL SELECT number + 1 FROM tasks WHERE list_id = ?1 AND number IS NOT NULL)
             WHERE n <= ?2 AND n NOT IN (SELECT number FROM tasks WHERE list_id = ?1 AND number IS NOT NULL)",
            params![list_id, MAX_NUMBER],
            |r| r.get(0),
        )
        .map_err(sql)?;
    Ok(n.unwrap_or(MAX_NUMBER))
}

/// The number a new card of a list gets: above every number it has given
/// or shown (no task has it: one would have raised the top), or, once that
/// reaches [`MAX_NUMBER`], the lowest number no card has.
pub fn next_number(conn: &Connection, list_id: i64) -> Result<i64, String> {
    let top = sane_top(conn, list_id)?;
    if top < MAX_NUMBER {
        return Ok(top + 1);
    }
    lowest_free(conn, list_id)
}

/// A card of a shared board drawn with its number: the list's top goes up
/// when the number follows on from it (not when it is far above).
pub fn note_shown(conn: &Connection, list_id: i64) -> Result<(), String> {
    let top = sane_top(conn, list_id)?;
    note_number(conn, list_id, top)
}

/// A number a list gave or showed: not given again.
pub fn note_number(conn: &Connection, list_id: i64, n: i64) -> Result<(), String> {
    conn.prepare_cached("UPDATE task_lists SET top_number = MAX(top_number, ?2) WHERE id = ?1").map_err(sql)?.execute(params![list_id, n]).map_err(sql)?;
    Ok(())
}

/// Number the tasks of a list that is not shared that have none (in the
/// order they were made), as a list kept from a shared board needs.
pub fn fill_numbers(conn: &Connection, list_id: i64) -> Result<(), String> {
    let ids: Vec<String> = {
        let mut st = conn.prepare("SELECT id FROM tasks WHERE list_id = ?1 AND number IS NULL ORDER BY created_at, id").map_err(sql)?;
        st.query_map([list_id], |r| r.get(0)).map_err(sql)?.collect::<Result<_, _>>().map_err(sql)?
    };
    for id in ids {
        let n = next_number(conn, list_id)?;
        conn.execute("UPDATE tasks SET number = ?2 WHERE id = ?1", params![id, n]).map_err(sql)?;
        note_number(conn, list_id, n)?;
    }
    Ok(())
}

/// A list kept from a shared board: its cards' labels become their
/// categories (a list of Rave's own keeps labels so), their links to other
/// cards RELATED-TO lines naming those tasks' UIDs (`super::links`), and
/// cards without a number get one.
pub fn keep_from_board(conn: &Connection, list_id: i64) -> Result<(), String> {
    let marks = of_list(conn, list_id)?;
    let graph = super::links::Graph::load(conn, list_id)?;
    let rows: Vec<(String, String, String)> = {
        let mut st = conn.prepare("SELECT id, labels, links FROM tasks WHERE list_id = ?1 AND (labels != '[]' OR links != '[]')").map_err(sql)?;
        st.query_map([list_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(sql)?.collect::<Result<_, _>>().map_err(sql)?
    };
    let zone = vtodo::zone_or_utc(crate::db::calendar::saved_time_zone(conn).as_deref());
    for (id, labels, links) in rows {
        let ids: Vec<String> = serde_json::from_str(&labels).unwrap_or_default();
        let Some(s) = store::stored(conn, &id)? else { continue };
        let todo = vtodo::parse(&s.raw, zone);
        let cats = todo.as_ref().map(|t| t.categories.clone()).unwrap_or_default();
        let want = marks.categories_with(&cats, &ids);
        let had_links = todo.as_ref().map(|t| t.links.clone()).unwrap_or_default();
        let want_links = if links == "[]" { had_links.clone() } else { super::links::as_uid_links(&graph, &id) };
        if want == cats && want_links == had_links {
            continue;
        }
        let patch = vtodo::Patch { categories: Some(want), links: Some(want_links), ..vtodo::Patch::default() };
        let Ok(raw) = vtodo::apply(&s.raw, &patch, chrono::Utc::now()) else { continue };
        let Some(todo) = vtodo::parse(&raw, zone) else { continue };
        let (key, archived): (String, i64) = conn.query_row("SELECT order_key, archived FROM tasks WHERE id = ?1", [&id], |r| Ok((r.get(0)?, r.get(1)?))).map_err(sql)?;
        store::put_task(conn, &id, list_id, &store::RemoteRef::default(), &raw, &todo, "")?;
        conn.execute("UPDATE tasks SET order_key = ?2, archived = ?3 WHERE id = ?1", params![id, key, archived]).map_err(sql)?;
    }
    fill_numbers(conn, list_id)
}

/// A card's number as others may already use it: of two cards with one
/// number, the one whose content event came first (then by id) keeps it.
/// The time is the homeserver's (`content_ts`), the same for every member,
/// not the `created_ts` a member writes into the card.
struct Numbered {
    card: String,
    number: Option<i64>,
    created_by: Option<String>,
    created_ts: i64,
    content_ts: i64,
}

/// Whether another live card of the board has the number card `card` has.
pub fn duplicated(conn: &Connection, list_id: i64, card: &str) -> Result<bool, String> {
    let n: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM tasks WHERE list_id = ?1 AND number = (SELECT t.number FROM tasks t JOIN board_cards c ON c.task_id = t.id WHERE c.list_id = ?1 AND c.card_id = ?2)",
            params![list_id, card],
            |r| r.get(0),
        )
        .map_err(sql)?;
    Ok(n > 1)
}

/// Renumber what the user's Rave is to renumber on a shared board: their
/// cards that share a number with one whose event came before, and
/// (`unnumbered`) their cards without a number, or, for a manager, cards
/// without a number made by other apps (in the order made). Each gets a
/// number no card has ([`next_number`]), so a renumbered card never clashes
/// again. Returns whether anything was queued.
pub fn fix_numbers(conn: &Connection, list_id: i64, unnumbered: bool) -> Result<bool, String> {
    let Some(r) = super::shared::room(conn, list_id)? else { return Ok(false) };
    if r.user_id.is_empty() || r.levels.me < r.levels.card {
        return Ok(false);
    }
    let manager = r.levels.me >= r.levels.manage;
    let mut cards: Vec<Numbered> = {
        let mut st = conn
            .prepare(
                "SELECT c.card_id, t.number, json_extract(c.content_json, '$.created_by'), json_extract(c.content_json, '$.created_ts'), COALESCE(c.content_ts, c.updated_ts)
                 FROM board_cards c JOIN tasks t ON t.id = c.task_id WHERE c.list_id = ?1",
            )
            .map_err(sql)?;
        st.query_map([list_id], |x| {
            Ok(Numbered {
                card: x.get(0)?,
                number: x.get(1)?,
                created_by: x.get::<_, Option<String>>(2).ok().flatten(),
                created_ts: x.get::<_, Option<i64>>(3).ok().flatten().unwrap_or(i64::MAX),
                content_ts: x.get::<_, Option<i64>>(4).ok().flatten().unwrap_or(i64::MAX),
            })
        })
        .map_err(sql)?
        .collect::<Result<_, _>>()
        .map_err(sql)?
    };
    let mine = |c: &Numbered| c.created_by.as_deref() == Some(r.user_id.as_str());
    cards.sort_by(|a, b| a.content_ts.cmp(&b.content_ts).then_with(|| a.card.cmp(&b.card)));
    let mut seen = HashSet::new();
    let mut todo: Vec<(String, Option<i64>)> = Vec::new();
    for c in &cards {
        if let Some(n) = c.number
            && !seen.insert(n)
            && mine(c)
        {
            todo.push((c.card.clone(), c.number));
        }
    }
    if unnumbered {
        cards.sort_by(|a, b| a.created_ts.cmp(&b.created_ts).then_with(|| a.card.cmp(&b.card)));
        for c in cards.iter().filter(|c| c.number.is_none()) {
            let by_app = c.created_by.as_deref().is_none_or(|u| !super::shared::is_user_id(u));
            if mine(c) || (by_app && manager) {
                todo.push((c.card.clone(), None));
            }
        }
    }
    todo.truncate(RENUMBER_BATCH);
    let mut queued = false;
    for (card, had) in &todo {
        let n = next_number(conn, list_id)?;
        // Never the number it has (that would go round for ever).
        if Some(n) == *had {
            continue;
        }
        let mut p = Map::new();
        p.insert("number".into(), json!(n));
        super::shared::queue_card_fields(conn, list_id, card, p)?;
        note_number(conn, list_id, n)?;
        queued = true;
    }
    Ok(queued)
}

// ---------------------------------------------------------------------------
// Search
// ---------------------------------------------------------------------------

/// What a task search asks for: words, and the operators `label:`,
/// `milestone:` (a name, `none`, or `open` for any open milestone) and
/// `#12` (a card number). A name with spaces goes in quotes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Query {
    pub words: Vec<String>,
    pub labels: Vec<String>,
    pub milestone: Option<String>,
    pub number: Option<i64>,
}

impl Query {
    pub fn parse(q: &str) -> Query {
        let mut out = Query::default();
        let mut rest = q.trim();
        while !rest.is_empty() {
            let (token, after) = next_token(rest);
            rest = after.trim_start();
            let lower = token.to_lowercase();
            if let Some(v) = lower.strip_prefix("label:").map(|_| unquote(&token["label:".len()..])).filter(|v| !v.is_empty()) {
                out.labels.push(v);
            } else if let Some(v) = lower.strip_prefix("milestone:").map(|_| unquote(&token["milestone:".len()..])).filter(|v| !v.is_empty()) {
                out.milestone = Some(v);
            } else if let Some(n) = token.strip_prefix('#').and_then(|n| n.parse::<i64>().ok()).filter(|n| *n > 0) {
                out.number = Some(n);
            } else {
                out.words.push(lower);
            }
        }
        out
    }

    pub fn has_marks(&self) -> bool {
        !self.labels.is_empty() || self.milestone.is_some() || self.number.is_some()
    }

    /// Whether a task (its label ids, milestone id and number) matches the
    /// operators, by its list's definitions.
    pub fn matches(&self, marks: &Marks, labels: &[String], milestone: Option<&str>, number: Option<i64>) -> bool {
        if self.number.is_some_and(|n| number != Some(n)) {
            return false;
        }
        for want in &self.labels {
            let Some(l) = marks.find_label(want) else { return false };
            if !labels.contains(&l.id) {
                return false;
            }
        }
        match self.milestone.as_deref() {
            None => true,
            Some(w) => match marks.find_milestone(w) {
                Some(m) => milestone == Some(m.id.as_str()),
                None if w.eq_ignore_ascii_case("none") => milestone.is_none_or(|id| marks.milestone(id).is_none()),
                None if w.eq_ignore_ascii_case(OPEN) => milestone.and_then(|id| marks.milestone(id)).is_some_and(|m| m.state == OPEN),
                None => false,
            },
        }
    }
}

/// One token: up to the next space outside quotes.
fn next_token(s: &str) -> (String, &str) {
    let mut quoted = false;
    for (i, c) in s.char_indices() {
        if c == '"' {
            quoted = !quoted;
        } else if c.is_whitespace() && !quoted {
            return (s[..i].to_string(), &s[i..]);
        }
    }
    (s.to_string(), "")
}

fn unquote(v: &str) -> String {
    v.trim().trim_matches('"').trim().to_string()
}

// ---------------------------------------------------------------------------
// Writing (the routes and the MCP tools)
// ---------------------------------------------------------------------------

fn internal(e: String) -> TaskError {
    TaskError::Internal(e)
}

/// A task's labels as the user (or an agent) sets them: all of them, or
/// some added and some taken away (by id or name), so labels someone else
/// set meanwhile stay.
#[derive(Debug, Clone, PartialEq)]
pub enum LabelsWant {
    All(Vec<String>),
    Change { add: Vec<String>, remove: Vec<String> },
}

/// [`LabelsWant`] by label ids (checked).
#[derive(Debug, Clone, PartialEq)]
pub enum LabelIds {
    All(Vec<String>),
    Change { add: Vec<String>, remove: Vec<String> },
}

impl LabelIds {
    /// The labels a task with `current` has after the change.
    pub fn apply(&self, current: &[String]) -> Vec<String> {
        match self {
            LabelIds::All(ids) => ids.clone(),
            LabelIds::Change { add, remove } => {
                let mut out: Vec<String> = current.iter().filter(|c| !remove.contains(c)).cloned().collect();
                for a in add {
                    if !out.contains(a) {
                        out.push(a.clone());
                    }
                }
                out
            }
        }
    }
}

/// Set a shared card's labels and milestone (ids, checked by the caller),
/// in one change of its content. No notice: an edit.
fn set_card(conn: &Connection, task_id: &str, labels: Option<&[String]>, milestone: Option<Option<&str>>) -> Result<Result<(), TaskError>, String> {
    set_card_ids(conn, task_id, labels.map(|l| LabelIds::All(l.to_vec())).as_ref(), milestone)
}

/// [`set_card`] with the labels as a change of the card's labels as they
/// are in this transaction.
fn set_card_ids(conn: &Connection, task_id: &str, labels: Option<&LabelIds>, milestone: Option<Option<&str>>) -> Result<Result<(), TaskError>, String> {
    let Some(t) = super::shared::target(conn, task_id)? else { return Ok(Err(TaskError::NotFound)) };
    if !t.can_write {
        return Ok(Err(TaskError::ReadOnly));
    }
    let tx = super::store::write_tx(conn)?;
    let before = super::shared::visible_content(&tx, t.list_id, &t.card)?;
    let mut p = Map::new();
    if let Some(change) = labels {
        let l = change.apply(&card_labels(before.get("labels")).unwrap_or_default());
        if l.len() > MAX_CARD_LABELS {
            return Ok(Err(TaskError::Invalid(format!("At most {MAX_CARD_LABELS} labels"))));
        }
        p.insert("labels".into(), if l.is_empty() { Value::Null } else { json!(l) });
    }
    if let Some(m) = milestone {
        p.insert("milestone".into(), m.map_or(Value::Null, |m| json!(m)));
    }
    p.retain(|k, v| before.get(k).unwrap_or(&Value::Null) != v);
    if !p.is_empty() {
        super::shared::queue_card_fields(&tx, t.list_id, &t.card, p)?;
    }
    tx.commit().map_err(sql)?;
    Ok(Ok(()))
}

/// [`set_with`] with all of a task's labels.
#[cfg(test)]
pub async fn set(b: &Backends<'_>, pool: &db::pool::DbPoolManager, user: &str, id: &str, labels: Option<&[String]>, milestone: Option<Option<&str>>) -> Result<TaskView, TaskError> {
    set_with(b, pool, user, id, labels.map(|l| LabelsWant::All(l.to_vec())), milestone).await
}

/// Set a task's labels (`Some`: all of them, by id or name, or a change of
/// them, [`LabelsWant`]) and milestone (`Some(None)` clears it), on
/// whichever kind of list it is: a shared board's card, the CATEGORIES of a
/// task of Rave's own or of a CalDAV list (written to its server), or
/// Rave's own record (Google labels, and milestones off shared boards).
pub async fn set_with(b: &Backends<'_>, pool: &db::pool::DbPoolManager, user: &str, id: &str, labels: Option<LabelsWant>, milestone: Option<Option<&str>>) -> Result<TaskView, TaskError> {
    let tid = id.to_string();
    let found = db::pool::with_user_db(pool, user, move |c| {
        let Some(s) = store::stored(c, &tid)? else { return Ok(None) };
        let marks = of_list(c, s.list_id)?;
        let current: String = c.query_row("SELECT labels FROM tasks WHERE id = ?1", [&tid], |r| r.get(0)).map_err(sql)?;
        Ok(Some((s, marks, current)))
    })
    .await
    .map_err(internal)?;
    let (s, marks, current) = found.ok_or(TaskError::NotFound)?;
    if !s.can_write {
        return Err(TaskError::ReadOnly);
    }
    let no_label = |name: String| TaskError::Invalid(format!("No such label on this board: {name}"));
    let labels = match labels {
        Some(LabelsWant::All(want)) => {
            let ids = marks.pick_labels(&want).map_err(no_label)?;
            if ids.len() > MAX_CARD_LABELS {
                return Err(TaskError::Invalid(format!("At most {MAX_CARD_LABELS} labels")));
            }
            Some(LabelIds::All(ids))
        }
        Some(LabelsWant::Change { add, remove }) => {
            let add = marks.pick_labels(&add).map_err(no_label)?;
            // A label taken away that the board no longer has: nothing to take.
            let remove = remove.iter().filter_map(|r| marks.find_label(r.trim()).map(|l| l.id.clone())).collect();
            Some(LabelIds::Change { add, remove })
        }
        None => None,
    };
    let milestone = match milestone {
        Some(Some(w)) if !w.trim().is_empty() => {
            Some(Some(marks.find_milestone(w).map(|m| m.id.clone()).ok_or_else(|| TaskError::Invalid(format!("No such milestone on this board: {}", w.trim().chars().take(MAX_NAME_CHARS).collect::<String>())))?))
        }
        Some(_) => Some(None),
        None => None,
    };
    if s.kind == "matrix" {
        let (tid, l, m) = (s.id.clone(), labels.clone(), milestone.clone());
        db::pool::with_user_db(pool, user, move |c| set_card_ids(c, &tid, l.as_ref(), m.as_ref().map(|m| m.as_deref()))).await.map_err(internal)??;
        super::shared::wake(user);
        return super::view(pool, user, s.id.clone()).await;
    }
    if let Some(change) = &labels {
        let current: Vec<String> = serde_json::from_str(&current).unwrap_or_default();
        let ids = &change.apply(&current);
        if ids.len() > MAX_CARD_LABELS {
            return Err(TaskError::Invalid(format!("At most {MAX_CARD_LABELS} labels")));
        }
        if uses_categories(&s.kind) {
            let cats = vtodo::parse(&s.raw, chrono_tz::UTC).map(|t| t.categories).unwrap_or_default();
            let want = marks.categories_with(&cats, ids);
            if want != cats {
                super::update_with(b, pool, user, &s.id, &vtodo::Patch { categories: Some(want), ..vtodo::Patch::default() }).await?;
            }
        } else {
            let (tid, v) = (s.id.clone(), json!(ids).to_string());
            db::pool::with_user_db(pool, user, move |c| {
                let tx = store::write_tx(c)?;
                super::hooks::touch(&tx, &tid, None)?;
                tx.execute("UPDATE tasks SET labels = ?2 WHERE id = ?1", params![tid, v]).map_err(sql)?;
                tx.commit().map_err(sql)
            })
            .await
            .map_err(internal)?;
        }
    }
    if let Some(m) = milestone {
        let tid = s.id.clone();
        db::pool::with_user_db(pool, user, move |c| {
            let tx = store::write_tx(c)?;
            super::hooks::touch(&tx, &tid, None)?;
            tx.execute("UPDATE tasks SET milestone = ?2 WHERE id = ?1", params![tid, m]).map_err(sql)?;
            tx.commit().map_err(sql)
        })
        .await
        .map_err(internal)?;
    }
    super::view(pool, user, s.id.clone()).await
}

/// Why new definitions were not saved: a field (as the routes name it), or
/// the task error (a shared board the user may not manage, no such list).
#[derive(Debug, Clone, PartialEq)]
pub enum DefError {
    Field(&'static str),
    Task(TaskError),
}

impl From<TaskError> for DefError {
    fn from(e: TaskError) -> Self {
        DefError::Task(e)
    }
}

/// Save a list's new layout (labels or milestones changed): a shared
/// board's to its room (managers only), else in Rave, its tasks' labels
/// drawn again from their categories.
fn save(conn: &Connection, user: &str, list_id: i64, layout: &Board, key: &str) -> Result<Result<(), TaskError>, String> {
    if store::list_kind(conn, list_id)?.as_deref() == Some("matrix") {
        let mut p = Map::new();
        p.insert(key.into(), layout.extra.get(key).cloned().unwrap_or(json!([])));
        p.insert("format".into(), json!(board::FORMAT));
        if let Err(e) = super::shared::set_board_fields(conn, list_id, p)? {
            return Ok(Err(e));
        }
        super::shared::wake(user);
        return Ok(Ok(()));
    }
    board::save_layout(conn, list_id, layout)?;
    redraw_labels(conn, list_id)?;
    Ok(Ok(()))
}

/// Set a list's labels, as the board's *Labels* editor does (all of them,
/// in order; an id keeps one). A label renamed on a list that keeps labels
/// as categories renames the category in its tasks too (on a CalDAV list,
/// on the server: a task that fails keeps the old name). Returns the board.
pub async fn set_labels(b: &Backends<'_>, pool: &db::pool::DbPoolManager, user: &str, list_id: i64, input: Vec<LabelInput>) -> Result<BoardView, DefError> {
    let u = user.to_string();
    let renames = db::pool::with_user_db(pool, user, move |c| {
        let Some(stored) = board::stored_layout(c, list_id)? else { return Ok(Err(DefError::Task(TaskError::NotFound))) };
        let layout = match with_labels(stored.as_deref(), &input) {
            Ok(l) => l,
            Err(f) => return Ok(Err(DefError::Field(f))),
        };
        let renames = renamed(&Marks::of_stored(stored.as_deref()), &Marks::of(&layout));
        if let Err(e) = save(c, &u, list_id, &layout, "labels")? {
            return Ok(Err(DefError::Task(e)));
        }
        let kind = store::list_kind(c, list_id)?.unwrap_or_default();
        Ok(Ok(if uses_categories(&kind) { renames } else { Vec::new() }))
    })
    .await
    .map_err(|e| DefError::Task(internal(e)))??;
    for (from, to) in renames {
        let f = from.clone();
        let hits = db::pool::with_user_db(pool, user, move |c| tasks_with_category(c, list_id, &f)).await.map_err(|e| DefError::Task(internal(e)))?;
        for (id, cats) in hits {
            let patch = vtodo::Patch { categories: Some(rename_category(&cats, &from, &to)), ..vtodo::Patch::default() };
            if let Err(e) = super::update_with(b, pool, user, &id, &patch).await {
                tracing::info!(error = %e, "Tasks: a renamed label's category not changed in a task");
            }
        }
    }
    load(pool, user, list_id).await
}

/// Set a list's milestones, as the board's *Milestones* editor does.
pub async fn set_milestones(pool: &db::pool::DbPoolManager, user: &str, list_id: i64, input: Vec<MilestoneInput>) -> Result<BoardView, DefError> {
    let u = user.to_string();
    db::pool::with_user_db(pool, user, move |c| {
        let Some(stored) = board::stored_layout(c, list_id)? else { return Ok(Err(DefError::Task(TaskError::NotFound))) };
        let layout = match with_milestones(stored.as_deref(), &input) {
            Ok(l) => l,
            Err(f) => return Ok(Err(DefError::Field(f))),
        };
        Ok(save(c, &u, list_id, &layout, "milestones")?.map_err(DefError::Task))
    })
    .await
    .map_err(|e| DefError::Task(internal(e)))??;
    load(pool, user, list_id).await
}

async fn load(pool: &db::pool::DbPoolManager, user: &str, list_id: i64) -> Result<BoardView, DefError> {
    db::pool::with_user_db(pool, user, move |c| board::load(c, list_id)).await.map_err(|e| DefError::Task(internal(e)))?.ok_or(DefError::Task(TaskError::NotFound))
}

/// The cards *Archive done as release…* takes: those in the board's Done
/// column, not archived yet, with milestone `id` (the one released; `None`:
/// a new one) or none (a milestone the board no longer has counts as
/// none). Cards of another milestone stay in Done.
fn released_cards<'a>(view: &'a BoardView, marks: &'a Marks, id: Option<&'a str>) -> impl Iterator<Item = &'a board::Card> + 'a {
    let done: HashSet<&str> = view.columns.iter().filter(|col| col.role() == Some(board::Role::Done)).map(|col| col.id.as_str()).collect();
    view.cards.iter().filter(move |k| {
        !k.archived && done.contains(k.column.as_str()) && k.task.milestone.as_deref().is_none_or(|m| Some(m) == id || marks.milestone(m).is_none())
    })
}

/// *Archive done as release…*: every card in the board's Done column (not
/// archived yet) with this milestone or none ([`released_cards`]) gets
/// milestone `want` (an id or name; a name the board
/// does not have makes a new milestone) and is archived; the milestone is
/// marked released, on `date` (default: its own date, else today). On a
/// shared board only managers can (it changes the milestones). Returns the
/// board and how many cards were archived.
pub async fn release(pool: &db::pool::DbPoolManager, user: &str, list_id: i64, want: &str, date: Option<&str>) -> Result<(BoardView, usize), DefError> {
    let want = want.trim().to_string();
    if clean_name(Some(&Value::String(want.clone()))).is_none() {
        return Err(DefError::Field("milestone"));
    }
    if date.is_some_and(|d| !is_day(d)) {
        return Err(DefError::Field("date"));
    }
    let (u, date) = (user.to_string(), date.map(str::to_string));
    let (id, cards, shared) = db::pool::with_user_db(pool, user, move |c| {
        let Some(view) = board::load(c, list_id)? else { return Ok(Err(DefError::Task(TaskError::NotFound))) };
        let shared = view.kind == "matrix";
        if !view.can_write || view.shared.as_ref().is_some_and(|s| !s.can_manage) {
            return Ok(Err(DefError::Task(TaskError::ReadOnly)));
        }
        let stored = board::stored_layout(c, list_id)?.flatten();
        let marks = Marks::of_stored(stored.as_deref());
        let found = marks.find_milestone(&want).map(|m| m.id.clone());
        let cards: Vec<String> = released_cards(&view, &marks, found.as_deref()).map(|k| k.task.id.clone()).collect();
        let today = || {
            let zone = vtodo::zone_or_utc(crate::db::calendar::saved_time_zone(c).as_deref());
            chrono::Utc::now().with_timezone(&zone).format("%Y-%m-%d").to_string()
        };
        let mut input: Vec<MilestoneInput> = marks
            .milestones
            .iter()
            .map(|m| MilestoneInput { id: Some(m.id.clone()), name: m.name.clone(), date: m.date.clone(), state: Some(m.state.clone()) })
            .collect();
        match found.as_deref().and_then(|id| input.iter_mut().find(|m| m.id.as_deref() == Some(id))) {
            Some(m) => {
                m.state = Some(RELEASED.to_string());
                m.date = date.clone().or(m.date.clone()).or_else(|| Some(today()));
            }
            None => input.push(MilestoneInput { id: None, name: want.clone(), date: date.clone().or_else(|| Some(today())), state: Some(RELEASED.to_string()) }),
        }
        let layout = match with_milestones(stored.as_deref(), &input) {
            Ok(l) => l,
            Err(f) => return Ok(Err(DefError::Field(f))),
        };
        let Some(id) = Marks::of(&layout).find_milestone(&want).map(|m| m.id.clone()) else { return Ok(Err(DefError::Field("milestone"))) };
        if let Err(e) = save(c, &u, list_id, &layout, "milestones")? {
            return Ok(Err(DefError::Task(e)));
        }
        if !shared {
            let tx = store::write_tx(c)?;
            for t in &cards {
                super::hooks::touch(&tx, t, None)?;
                tx.execute("UPDATE tasks SET milestone = ?2, archived = 1 WHERE id = ?1", params![t, id]).map_err(sql)?;
            }
            tx.commit().map_err(sql)?;
        }
        Ok(Ok((id, cards, shared)))
    })
    .await
    .map_err(|e| DefError::Task(internal(e)))??;
    let n = cards.len();
    if shared {
        db::pool::with_user_db(pool, user, move |c| {
            for t in &cards {
                let done = match set_card(c, t, None, Some(Some(&id)))? {
                    Ok(()) => super::shared::set_archived(c, t, true)?.map(|_| ()),
                    Err(e) => Err(e),
                };
                if let Err(e) = done {
                    tracing::debug!(error = %e, "Boards: a card not released");
                }
            }
            Ok(())
        })
        .await
        .map_err(|e| DefError::Task(internal(e)))?;
        super::shared::wake(user);
    }
    Ok((load(pool, user, list_id).await?, n))
}

#[cfg(test)]
#[path = "marks_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "marks_board_tests.rs"]
mod board_tests;
