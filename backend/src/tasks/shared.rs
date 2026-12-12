//! Shared boards (docs/tasks.md "Shared boards"; design:
//! docs/design/task-boards.md §4–§7): a task list of kind `matrix` is a
//! Matrix room of type [`ROOM_TYPE`]. This module is the part without
//! Matrix: the event format, the projection of the room's state into the
//! user's database, the outbox of the user's changes, and the change
//! notices. `crate::matrix::boards` moves events between it and the room.
//!
//! - **The room's state is the board.** The board event ([`BOARD_EVENT`],
//!   state key "") holds the columns and settings in the shape of a list's
//!   board layout ([`super::board::Board`]). Each card is two state events
//!   keyed by its id: its content ([`CARD_EVENT`]: title, notes, due,
//!   priority, ...) and its place ([`PLACE_EVENT`]: column, order,
//!   archived), so a move and an edit never overwrite each other. A deleted
//!   card's content is `{}` (a redacted one too). Unknown keys are kept on
//!   every change.
//! - **Projection:** `board_rooms` (the room, power levels), `board_cards`
//!   (each card's events as received) and a `tasks` row per live card with a
//!   VTODO made from it, so the calendar, reminders, search and the task
//!   views work as for any list. The reminder and the mail a task was made
//!   from stay on that row and never go to the room.
//! - **Writing:** a change is stored in `board_outbox` and shown at once
//!   (the row is drawn from the confirmed content plus the pending changes,
//!   [`render_card`]); the writer sends it and the echo confirms it. When
//!   someone else changed the card in between, the fields the user changed
//!   are put on top of theirs, or, when both changed a field, theirs stays
//!   and the user is told ([`Outcome::conflicts`]).
//! - **Notices** (`m.notice`, decision 3: on by default, a per-board switch
//!   turns them off): one per user and board at most every
//!   [`NOTICE_GAP_MS`], listing the cards created, moved, done or deleted
//!   meanwhile, built from the cards as Rave has them.
//! - The card content is plain text to the members' homeservers (decision
//!   1); the shapes stay those MSC4362's encrypted state would carry.

// The room side lives in `crate::matrix::boards` (feature `matrix`).
#![cfg_attr(not(feature = "matrix"), allow(dead_code))]

use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use serde_json::{json, Map, Value};

use super::board::{self, Board, Held, Role, Spot};
use super::order;
use super::store::{self, sql, write_tx};
use super::vtodo::{self, DueInput, MailLink, Patch};
use super::TaskError;

/// The room type, and the board event's type.
pub const ROOM_TYPE: &str = "se.sensnology.rave.board";
pub const BOARD_EVENT: &str = ROOM_TYPE;
pub const CARD_EVENT: &str = "se.sensnology.rave.card";
pub const PLACE_EVENT: &str = "se.sensnology.rave.card.place";
/// The structured changes in a notice.
pub const CHANGE_KEY: &str = "se.sensnology.rave.board.change";
/// In a card's content or place: `"agent"` when an MCP agent made that
/// change with the user's account (a person's change drops it).
pub const VIA_KEY: &str = "via";

/// Mark a card's content patch or place as an agent's when an MCP agent is
/// making the change ([`crate::db::pool::by_agent`]), else drop the mark.
fn mark_agent(m: &mut Map<String, Value>) {
    if crate::db::pool::by_agent() {
        m.insert(VIA_KEY.into(), json!("agent"));
    } else {
        m.remove(VIA_KEY);
    }
}

/// A card's content event, serialised.
pub const MAX_CARD_BYTES: usize = 16 * 1024;
pub const MAX_TITLE_CHARS: usize = 200;
pub const MAX_NOTES_CHARS: usize = 8_000;
/// Unknown keys of a card's place kept (serialised); more are dropped.
pub const MAX_PLACE_EXTRA_BYTES: usize = 1024;
/// Assignees and labels per card.
pub const MAX_CARD_ITEMS: usize = 20;
/// Cards on a board: live ones, and every card id ever used (a state key
/// cannot be removed).
pub const MAX_LIVE_CARDS: i64 = 2_000;
pub const MAX_TOTAL_CARDS: i64 = 5_000;
/// Shared boards per user (each is a room in sync).
pub const MAX_SHARED_BOARDS: i64 = 50;
/// One notice per user and board at most this often.
pub const NOTICE_GAP_MS: i64 = 60_000;
/// A change waits this long for others to join its notice.
pub const NOTICE_WAIT_MS: i64 = 5_000;
/// State events one look at a board's outbox sends at most (a shared list's
/// cards go out over several, so the room's echoes are read in between).
pub const SEND_BATCH: i64 = 100;
/// A change the homeserver kept refusing for this long is dropped.
pub const GIVE_UP_MS: i64 = 24 * 3600 * 1000;
/// A sent change whose echo has not come this long after: the state is read
/// again to see what happened to it.
pub const ECHO_WAIT_MS: i64 = 30_000;
/// The column name a notice uses for a column named after its role.
fn role_name(role: Option<Role>) -> &'static str {
    match role {
        Some(Role::Todo) => "To do",
        Some(Role::InProgress) => "In progress",
        Some(Role::Done) => "Done",
        Some(Role::Cancelled) => "Cancelled",
        None => "?",
    }
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

// ---------------------------------------------------------------------------
// The card format
// ---------------------------------------------------------------------------

/// A card id: 16 characters of lowercase base32, random.
pub fn is_card_id(s: &str) -> bool {
    s.len() == 16 && s.bytes().all(|b| b.is_ascii_lowercase() || (b'2'..=b'7').contains(&b))
}

pub fn new_card_id() -> String {
    const ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
    let bytes = uuid::Uuid::new_v4();
    bytes.as_bytes().iter().take(16).map(|b| ALPHABET[(*b & 31) as usize] as char).collect()
}

/// A card's fields as Rave reads them.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CardFields {
    pub title: String,
    pub notes: String,
    pub due: Option<DueInput>,
    /// 0: none.
    pub priority: i64,
    pub labels: Vec<String>,
    pub assignees: Vec<String>,
    pub created_by: Option<String>,
    pub created_ts: Option<i64>,
    /// The milestone's id, and the card's number (`super::marks`).
    pub milestone: Option<String>,
    pub number: Option<i64>,
    /// Links to other cards by number (`super::links`).
    pub links: Vec<super::links::Stored>,
}

/// What a card's content is.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum CardRead {
    /// `{}` (deleted, or redacted).
    Deleted,
    /// Wrong types or over the limits: not shown.
    Unreadable,
    Card(CardFields),
}

/// A card's assignees: strings, at most [`MAX_CARD_ITEMS`]; only valid
/// Matrix user IDs are kept (each once), anything else another member wrote
/// is dropped without making the card unreadable.
fn user_list(v: Option<&Value>) -> Option<Vec<String>> {
    let all = match v {
        None | Some(Value::Null) => return Some(Vec::new()),
        Some(Value::Array(a)) if a.len() <= MAX_CARD_ITEMS => a,
        _ => return None,
    };
    let mut out: Vec<String> = Vec::new();
    for a in all {
        let a = a.as_str()?;
        if is_user_id(a) && !out.iter().any(|x| x == a) {
            out.push(a.to_string());
        }
    }
    Some(out)
}

fn no_controls(s: &str, newlines: bool) -> bool {
    !s.chars().any(|c| c.is_control() && !(newlines && (c == '\n' || c == '\t')))
}

/// A card's `due`: `{"date": "YYYY-MM-DD"}`, or `{"at": "YYYY-MM-DDTHH:MM:SS"
/// (Z for UTC), "tz": zone}` (no tz: floating).
pub fn read_due(v: &Value) -> Option<DueInput> {
    let o = v.as_object()?;
    let d = if let Some(date) = o.get("date") {
        DueInput { value: date.as_str()?.to_string(), all_day: true, zone: None }
    } else {
        let at = o.get("at")?.as_str()?.to_string();
        let zone = match o.get("tz") {
            None | Some(Value::Null) => None,
            Some(z) => Some(z.as_str()?.to_string()),
        };
        DueInput { value: at, all_day: false, zone }
    };
    if d.value.len() > 32 || d.zone.as_ref().is_some_and(|z| z.len() > 64) {
        return None;
    }
    d.dt().map(|_| d)
}

/// A due date as a card holds it.
pub fn due_json(d: &DueInput) -> Value {
    let v = d.value.trim();
    if d.all_day {
        return json!({ "date": v });
    }
    // HH:MM → HH:MM:SS, so every client reads the same.
    let at = if v.len() == 16 { format!("{v}:00") } else if v.len() == 17 && v.ends_with('Z') { format!("{}:00Z", &v[..16]) } else { v.to_string() };
    match &d.zone {
        Some(z) if !at.ends_with('Z') => json!({ "at": at, "tz": z }),
        _ => json!({ "at": at }),
    }
}

/// Read a card's content (another member's text: checked, never trusted).
pub fn read_card(content: &Value) -> CardRead {
    let Some(o) = content.as_object() else { return CardRead::Unreadable };
    if o.is_empty() || (o.get("title").is_none() && o.keys().all(|k| k.starts_with("se.sensnology.") || k == VIA_KEY)) {
        return CardRead::Deleted;
    }
    if serde_json::to_string(content).map_or(true, |s| s.len() > MAX_CARD_BYTES) {
        return CardRead::Unreadable;
    }
    let title = match o.get("title").and_then(Value::as_str) {
        Some(t) if t.chars().count() <= MAX_TITLE_CHARS && no_controls(t, false) => t.trim().to_string(),
        _ => return CardRead::Unreadable,
    };
    let notes = match o.get("notes") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(n)) if n.chars().count() <= MAX_NOTES_CHARS && no_controls(n, true) => n.clone(),
        _ => return CardRead::Unreadable,
    };
    let due = match o.get("due") {
        None | Some(Value::Null) => None,
        Some(d) => match read_due(d) {
            Some(d) => Some(d),
            None => return CardRead::Unreadable,
        },
    };
    let priority = match o.get("priority") {
        None | Some(Value::Null) => 0,
        Some(p) => match p.as_i64() {
            Some(p) if (1..=9).contains(&p) => p,
            _ => return CardRead::Unreadable,
        },
    };
    let (Some(labels), Some(assignees)) = (super::marks::card_labels(o.get("labels")), user_list(o.get("assignees"))) else { return CardRead::Unreadable };
    let (milestone, number) = (super::marks::card_milestone(o.get("milestone")), super::marks::card_number(o.get("number")));
    let created_by = o.get("created_by").and_then(Value::as_str).filter(|s| s.len() <= 255).map(str::to_string);
    let created_ts = o.get("created_ts").and_then(Value::as_i64).filter(|t| *t > 0);
    let links = super::links::card_links(o.get("links"));
    CardRead::Card(CardFields { title, notes, due, priority, labels, assignees, created_by, created_ts, milestone, number, links })
}

/// The card fields a task change sets, as content keys (null: removed).
pub fn content_patch(p: &Patch) -> Map<String, Value> {
    let mut m = Map::new();
    if let Some(t) = &p.title {
        m.insert("title".into(), Value::String(t.trim().to_string()));
    }
    if let Some(n) = &p.notes {
        m.insert("notes".into(), if n.trim().is_empty() { Value::Null } else { Value::String(n.trim_end().to_string()) });
    }
    if let Some(d) = &p.due {
        m.insert("due".into(), d.as_ref().map_or(Value::Null, due_json));
    }
    if let Some(pr) = p.priority {
        m.insert("priority".into(), if pr == 0 { Value::Null } else { json!(pr) });
    }
    m
}

/// A content with the patch on it (null removes a key). A change by a
/// person drops the agent mark.
pub fn apply_patch(base: &Map<String, Value>, patch: &Map<String, Value>) -> Map<String, Value> {
    let mut out = base.clone();
    out.remove(VIA_KEY);
    for (k, v) in patch {
        if v.is_null() {
            out.remove(k);
        } else {
            out.insert(k.clone(), v.clone());
        }
    }
    out
}

/// Whether someone else changed a field the patch changes too (to another
/// value): `base` is what the patch was made on, `fresh` theirs.
pub fn clashes(base: &Map<String, Value>, fresh: &Map<String, Value>, patch: &Map<String, Value>) -> bool {
    patch.iter().any(|(k, want)| {
        let (b, f) = (base.get(k).unwrap_or(&Value::Null), fresh.get(k).unwrap_or(&Value::Null));
        b != f && f != want
    })
}

/// A card's place.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Place {
    pub column: String,
    /// '' when invalid or missing (sorts last).
    pub order: String,
    pub archived: bool,
    pub extra: Map<String, Value>,
}

impl Place {
    pub fn read(v: &Value) -> Place {
        let mut extra = v.as_object().cloned().unwrap_or_default();
        let column = extra.remove("column").and_then(|c| c.as_str().map(str::to_string)).filter(|c| vtodo::is_column_id(c)).unwrap_or_default();
        let order = extra.remove("order").and_then(|o| o.as_str().map(str::to_string)).filter(|o| order::sorts(o)).unwrap_or_default();
        let archived = extra.remove("archived").and_then(|a| a.as_bool()).unwrap_or(false);
        // Other keys are kept and sent again with the user's moves, unless
        // there is more of them than a place needs.
        if serde_json::to_string(&extra).map_or(true, |x| x.len() > MAX_PLACE_EXTRA_BYTES) {
            extra = Map::new();
        }
        Place { column, order, archived, extra }
    }

    pub fn to_json(&self) -> Value {
        let mut m = self.extra.clone();
        m.insert("column".into(), Value::String(self.column.clone()));
        if !self.order.is_empty() {
            m.insert("order".into(), Value::String(self.order.clone()));
        }
        m.insert("archived".into(), Value::Bool(self.archived));
        Value::Object(m)
    }
}

// ---------------------------------------------------------------------------
// Power levels and roles
// ---------------------------------------------------------------------------

/// What the room's power levels say, as Rave uses them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Levels {
    /// The user's (a room creator in room version 12: `i64::MAX`).
    pub me: i64,
    /// To change cards (the higher of the card and place events).
    pub card: i64,
    /// To change the board (columns, settings).
    pub manage: i64,
    pub invite: i64,
    pub kick: i64,
    /// To change power levels (roles).
    pub roles: i64,
    pub users_default: i64,
}

impl Default for Levels {
    fn default() -> Self {
        Levels { me: 0, card: 0, manage: 50, invite: 0, kick: 50, roles: 100, users_default: 0 }
    }
}

/// The levels Rave gives its roles.
pub const OWNER: i64 = 100;
pub const MANAGER: i64 = 50;
/// Card events need this when the board has viewers.
pub const MEMBER_WITH_VIEWERS: i64 = 10;

/// A power level as the content has it (old room versions allow strings).
fn pl_int(v: Option<&Value>) -> Option<i64> {
    let v = v?;
    v.as_i64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
}

/// Room versions whose creators stand above every power level (12 on).
fn creators_privileged(version: &str) -> bool {
    version == "org.matrix.hydra.11" || version.parse::<u32>().is_ok_and(|v| v >= 12)
}

/// The board's [`Levels`] for `me` and its joined members, from the room's
/// whole state as `/state` gives it (the client's own copy of a room it has
/// just made or joined can still be empty). `None`: no power levels in it.
pub fn levels_from_state(state: &[Value], me: &str) -> Option<(Levels, i64)> {
    let find = |t: &str| state.iter().find(|e| e["type"] == t && e["state_key"] == "");
    let pl = &find("m.room.power_levels")?["content"];
    let get = |k: &str, d: i64| pl_int(pl.get(k)).unwrap_or(d);
    let state_default = get("state_default", 50);
    let event = |t: &str| pl_int(pl.get("events").and_then(|e| e.get(t))).unwrap_or(state_default);
    let users_default = get("users_default", 0);
    let creator = find("m.room.create").is_some_and(|c| {
        let version = c["content"]["room_version"].as_str().unwrap_or("1");
        let extra = c["content"]["additional_creators"].as_array().is_some_and(|a| a.iter().any(|u| u == me));
        creators_privileged(version) && (c["sender"] == me || extra)
    });
    let mine = if creator { i64::MAX } else { pl_int(pl.get("users").and_then(|u| u.get(me))).unwrap_or(users_default) };
    let l = Levels {
        me: mine,
        card: event(CARD_EVENT).max(event(PLACE_EVENT)),
        manage: event(BOARD_EVENT),
        invite: get("invite", 0),
        kick: get("kick", 50),
        roles: event("m.room.power_levels"),
        users_default,
    };
    let members = state.iter().filter(|e| e["type"] == "m.room.member" && e["content"]["membership"] == "join").count() as i64;
    Some((l, members))
}

/// A member's role on a board from their level.
pub fn role(level: i64, l: &Levels) -> &'static str {
    if level >= l.roles.max(OWNER) {
        "owner"
    } else if level >= l.manage {
        "manager"
    } else if level >= l.card {
        "member"
    } else {
        "viewer"
    }
}

/// The power levels content with `user` given `role` (owner, manager,
/// member, viewer). A viewer needs the card events above members' default:
/// they and the default go up to [`MEMBER_WITH_VIEWERS`] when they are not.
pub fn with_role(pl: &Value, user: &str, role: &str) -> Option<Value> {
    let mut pl = pl.as_object().cloned().unwrap_or_default();
    let mut events = pl.get("events").and_then(Value::as_object).cloned().unwrap_or_default();
    let level = |m: &Map<String, Value>, k: &str, d: i64| m.get(k).and_then(Value::as_i64).unwrap_or(d);
    let card = level(&events, CARD_EVENT, level(&pl, "events_default", 0)).max(level(&events, PLACE_EVENT, level(&pl, "events_default", 0)));
    let users_default = level(&pl, "users_default", 0);
    let mut users = pl.get("users").and_then(Value::as_object).cloned().unwrap_or_default();
    let want = match role {
        "owner" => OWNER,
        "manager" => MANAGER,
        "member" => card.max(users_default),
        "viewer" => {
            if card <= users_default || card == 0 {
                let raised = MEMBER_WITH_VIEWERS.max(users_default);
                events.insert(CARD_EVENT.into(), json!(raised));
                events.insert(PLACE_EVENT.into(), json!(raised));
                pl.insert("users_default".into(), json!(raised));
                pl.insert("events".into(), Value::Object(events));
                // Members who had the old default keep being members.
                for (_, v) in users.iter_mut() {
                    if v.as_i64().is_some_and(|l| l == users_default) {
                        *v = json!(raised);
                    }
                }
                0
            } else {
                users_default.min(card - 1)
            }
        }
        _ => return None,
    };
    let def = pl.get("users_default").and_then(Value::as_i64).unwrap_or(0);
    if want == def {
        users.remove(user);
    } else {
        users.insert(user.to_string(), json!(want));
    }
    pl.insert("users".into(), Value::Object(users));
    Some(Value::Object(pl))
}

/// The power levels a new board's room gets (merged by the homeserver over
/// its defaults; the creator gets 100, or more in room version 12).
pub fn initial_power_levels() -> Value {
    json!({
        "users_default": 0,
        "events_default": 0,
        "state_default": 50,
        "events": {
            BOARD_EVENT: MANAGER,
            CARD_EVENT: 0,
            PLACE_EVENT: 0,
            "m.room.power_levels": OWNER,
            "m.room.name": MANAGER,
            "m.room.topic": MANAGER,
            "m.room.avatar": MANAGER,
            "m.room.canonical_alias": MANAGER,
            "m.room.history_visibility": OWNER,
            "m.room.encryption": OWNER,
            "m.room.server_acl": OWNER,
            "m.room.tombstone": OWNER,
            "m.space.parent": OWNER,
        },
        "invite": 0,
        "kick": MANAGER,
        "ban": MANAGER,
        "redact": MANAGER,
    })
}

/// A new board's event: the default columns, its title, notices on.
pub fn initial_board(title: &str, layout: Option<&Board>) -> Value {
    let mut b = layout.cloned().unwrap_or_default();
    b.format = board::FORMAT;
    let mut v = serde_json::to_value(&b).unwrap_or_else(|_| json!({}));
    v["title"] = json!(title);
    v["notices"] = json!("changes");
    v
}

// ---------------------------------------------------------------------------
// Rooms in the database
// ---------------------------------------------------------------------------

/// A shared board's room as stored.
#[derive(Debug, Clone, PartialEq)]
pub struct BoardRoom {
    pub list_id: i64,
    pub account: String,
    pub room_id: String,
    pub user_id: String,
    pub board_event: Option<String>,
    pub levels: Levels,
    pub members: i64,
    pub state_synced_at: Option<i64>,
    pub notice_at: Option<i64>,
}

const ROOM_SQL: &str = "SELECT list_id, account, room_id, user_id, board_event, my_level, card_level, manage_level, invite_level, kick_level,
        roles_level, users_default, members, state_synced_at, notice_at FROM board_rooms";

fn row_to_room(r: &rusqlite::Row<'_>) -> rusqlite::Result<BoardRoom> {
    Ok(BoardRoom {
        list_id: r.get(0)?,
        account: r.get(1)?,
        room_id: r.get(2)?,
        user_id: r.get(3)?,
        board_event: r.get(4)?,
        levels: Levels { me: r.get(5)?, card: r.get(6)?, manage: r.get(7)?, invite: r.get(8)?, kick: r.get(9)?, roles: r.get(10)?, users_default: r.get(11)? },
        members: r.get(12)?,
        state_synced_at: r.get(13)?,
        notice_at: r.get(14)?,
    })
}

pub fn room(conn: &Connection, list_id: i64) -> Result<Option<BoardRoom>, String> {
    conn.query_row(&format!("{ROOM_SQL} WHERE list_id = ?1"), [list_id], row_to_room).optional().map_err(sql)
}

/// The user's shared boards on one account.
pub fn rooms(conn: &Connection, account: &str) -> Result<Vec<BoardRoom>, String> {
    let mut st = conn.prepare(&format!("{ROOM_SQL} WHERE account = ?1 ORDER BY list_id")).map_err(sql)?;
    st.query_map([account], row_to_room).map_err(sql)?.collect::<Result<_, _>>().map_err(sql)
}

pub fn list_for_room(conn: &Connection, account: &str, room_id: &str) -> Result<Option<i64>, String> {
    conn.query_row("SELECT list_id FROM board_rooms WHERE account = ?1 AND room_id = ?2", params![account, room_id], |r| r.get(0)).optional().map_err(sql)
}

/// How many shared boards the user has.
pub fn count(conn: &Connection) -> Result<i64, String> {
    conn.query_row("SELECT COUNT(*) FROM board_rooms", [], |r| r.get(0)).map_err(sql)
}

/// A list for a board room the user is in (made or joined). `Ok(None)`: at
/// [`MAX_SHARED_BOARDS`].
pub fn create_list(conn: &Connection, account: &str, room_id: &str, user_id: &str, name: &str) -> Result<Option<i64>, String> {
    // Looked up under the write lock: the request that made or joined the
    // room and the board worker (which sees the join come in) both get here.
    let tx = write_tx(conn)?;
    if let Some(id) = list_for_room(&tx, account, room_id)? {
        return Ok(Some(id));
    }
    if count(&tx)? >= MAX_SHARED_BOARDS {
        return Ok(None);
    }
    let id = insert_list(&tx, account, room_id, user_id, name)?;
    tx.commit().map_err(sql)?;
    Ok(Some(id))
}

/// A board list and its room row (the caller's transaction).
fn insert_list(conn: &Connection, account: &str, room_id: &str, user_id: &str, name: &str) -> Result<i64, String> {
    let name = store::clean_list_name(name).unwrap_or_else(|| "Board".to_string());
    let pos: i64 = conn.query_row("SELECT COALESCE(MAX(position), 0) + 1 FROM task_lists WHERE kind = 'matrix'", [], |r| r.get(0)).map_err(sql)?;
    conn.execute(
        "INSERT INTO task_lists (kind, remote_id, name, color, position, view_mode, can_write) VALUES ('matrix', ?1, ?2, 'teal', ?3, 'board', 0)",
        params![room_id, name, pos],
    )
    .map_err(sql)?;
    let id = conn.last_insert_rowid();
    conn.execute("INSERT INTO board_rooms (list_id, account, room_id, user_id) VALUES (?1, ?2, ?3, ?4)", params![id, account, room_id, user_id]).map_err(sql)?;
    Ok(id)
}

/// The room's power levels as read now, and its member count.
pub fn set_levels(conn: &Connection, list_id: i64, l: &Levels, members: Option<i64>) -> Result<(), String> {
    conn.execute(
        "UPDATE board_rooms SET my_level = ?2, card_level = ?3, manage_level = ?4, invite_level = ?5, kick_level = ?6, roles_level = ?7,
             users_default = ?8, members = COALESCE(?9, members) WHERE list_id = ?1",
        params![list_id, l.me, l.card, l.manage, l.invite, l.kick, l.roles, l.users_default, members],
    )
    .map_err(sql)?;
    refresh_can_write(conn, list_id)
}

/// The list is writable when the user may change cards and knows the
/// board's format.
fn refresh_can_write(conn: &Connection, list_id: i64) -> Result<(), String> {
    let Some(r) = room(conn, list_id)? else { return Ok(()) };
    let format_ok = effective_board(conn, list_id)?.get("format").and_then(Value::as_u64).is_none_or(|f| f <= u64::from(board::FORMAT));
    let w = r.levels.me >= r.levels.card && format_ok;
    conn.execute("UPDATE task_lists SET can_write = ?2 WHERE id = ?1", params![list_id, w as i64]).map_err(sql)?;
    Ok(())
}

/// What the Tasks view shows of a shared board.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct SharedView {
    pub account: String,
    pub room_id: String,
    pub user_id: String,
    /// owner | manager | member | viewer
    pub role: String,
    pub members: i64,
    /// Change notices posted to the room.
    pub notices: bool,
    pub can_manage: bool,
    pub can_invite: bool,
    pub can_set_roles: bool,
    /// Made with a newer Rave: read-only here.
    pub newer_format: bool,
    /// Changes not confirmed by the homeserver yet.
    pub pending: i64,
    /// The whole state has been read at least once.
    pub loaded: bool,
    /// Cards someone else changed since the user last looked (`super::seen`).
    pub changed: i64,
    /// A list shared as this board whose cards are still going out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sharing: Option<ShareProgress>,
}

/// How far sharing a list has come: cards sent of all.
#[derive(Debug, Clone, Copy, Serialize, PartialEq)]
pub struct ShareProgress {
    pub sent: i64,
    pub total: i64,
}

pub fn shared_view(conn: &Connection, list_id: i64) -> Result<Option<SharedView>, String> {
    let Some(r) = room(conn, list_id)? else { return Ok(None) };
    let b = effective_board(conn, list_id)?;
    let pending: i64 = conn.query_row("SELECT COUNT(*) FROM board_outbox WHERE list_id = ?1 AND kind != 'notice'", [list_id], |x| x.get(0)).map_err(sql)?;
    let l = r.levels;
    Ok(Some(SharedView {
        account: r.account,
        room_id: r.room_id,
        user_id: r.user_id,
        role: role(l.me, &l).to_string(),
        members: r.members,
        notices: b.get("notices").and_then(Value::as_str) != Some("off"),
        can_manage: l.me >= l.manage,
        can_invite: l.me >= l.invite,
        can_set_roles: l.me >= l.roles,
        newer_format: b.get("format").and_then(Value::as_u64).is_some_and(|f| f > u64::from(board::FORMAT)),
        pending,
        loaded: r.state_synced_at.is_some(),
        changed: super::seen::changed_count(conn, list_id)?,
        sharing: share_progress(conn, list_id)?,
    }))
}

// ---------------------------------------------------------------------------
// The projection
// ---------------------------------------------------------------------------

/// A state event of a board room as it came (live or from `/state`).
#[derive(Debug, Clone, PartialEq)]
pub struct StateEvent {
    pub kind: String,
    pub state_key: String,
    pub event_id: String,
    pub sender: String,
    pub ts: i64,
    pub content: Value,
    /// `unsigned.replaces_state`: the event this one replaced.
    pub replaces: Option<String>,
}

impl StateEvent {
    /// From an event's JSON (a sync or `/state` event); `None`: not a
    /// state event of the board format.
    pub fn parse(v: &Value) -> Option<StateEvent> {
        let kind = v["type"].as_str()?;
        if ![BOARD_EVENT, CARD_EVENT, PLACE_EVENT].contains(&kind) {
            return None;
        }
        Some(StateEvent {
            kind: kind.to_string(),
            state_key: v["state_key"].as_str()?.to_string(),
            event_id: v["event_id"].as_str()?.to_string(),
            sender: v["sender"].as_str().unwrap_or_default().to_string(),
            ts: v["origin_server_ts"].as_i64().unwrap_or(0),
            content: v.get("content").cloned().unwrap_or(Value::Null),
            replaces: v["unsigned"]["replaces_state"].as_str().map(str::to_string),
        })
    }
}

/// What applying events did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Outcome {
    pub changed: bool,
    /// An event replaced one Rave had not seen: read the whole state again.
    pub gap: bool,
    /// Cards (ids) where the user's change lost to someone else's.
    pub conflicts: Vec<String>,
    /// The user's moves that lost to someone else's at the same time.
    pub moves: Vec<LostMove>,
    /// Something is ready to send (again).
    pub send: bool,
}

/// A move of the user's that lost to someone else's made at the same time:
/// the card stays where they put it.
#[derive(Debug, Clone, PartialEq)]
pub struct LostMove {
    pub card: String,
    /// Who moved it (Matrix ID).
    pub by: String,
    /// The column it stays in (its name), and the card's title.
    pub column: String,
    pub title: String,
}

/// The board content as the user sees it: the room's, with their pending
/// change on top.
pub fn effective_board(conn: &Connection, list_id: i64) -> Result<Map<String, Value>, String> {
    let held: Option<String> = conn.query_row("SELECT board_json FROM board_rooms WHERE list_id = ?1", [list_id], |r| r.get(0)).optional().map_err(sql)?.flatten();
    let mut b = held.and_then(|s| serde_json::from_str::<Map<String, Value>>(&s).ok()).unwrap_or_default();
    for (patch, exact) in pending_patches(conn, list_id, "board", "")? {
        b = match exact {
            Some(e) => e,
            None => apply_patch(&b, &patch),
        };
    }
    Ok(b)
}

/// A queued change: its patch, and the exact content when it replaces all.
type Pending = (Map<String, Value>, Option<Map<String, Value>>);

/// Pending patches of a card or the board, oldest first.
fn pending_patches(conn: &Connection, list_id: i64, kind: &str, card: &str) -> Result<Vec<Pending>, String> {
    let mut st = conn.prepare_cached("SELECT patch_json, exact_json FROM board_outbox WHERE list_id = ?1 AND kind = ?2 AND card_id = ?3 ORDER BY id").map_err(sql)?;
    let rows = st
        .query_map(params![list_id, kind, card], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)))
        .map_err(sql)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(sql)?;
    Ok(rows
        .into_iter()
        .map(|(p, e)| (serde_json::from_str(&p).unwrap_or_default(), e.and_then(|e| serde_json::from_str(&e).ok())))
        .collect())
}

/// Write the board as the user sees it into the list (name, layout) and
/// draw the cards again when the columns changed (a column's role may have),
/// or always (`all`: after a full read, or new cards).
fn render_board(conn: &Connection, list_id: i64, all: bool) -> Result<(), String> {
    let b = effective_board(conn, list_id)?;
    let json = serde_json::to_string(&b).map_err(|e| e.to_string())?;
    let old: Option<String> = conn.query_row("SELECT board FROM task_lists WHERE id = ?1", [list_id], |r| r.get(0)).optional().map_err(sql)?.flatten();
    let same_columns = Board::read(old.as_deref()).columns == Board::read(Some(&json)).columns;
    let title = b.get("title").and_then(Value::as_str).and_then(store::clean_list_name);
    conn.execute("UPDATE task_lists SET board = ?2 WHERE id = ?1", params![list_id, json]).map_err(sql)?;
    if let Some(t) = title {
        conn.execute("UPDATE task_lists SET name = ?2 WHERE id = ?1", params![list_id, t]).map_err(sql)?;
    }
    refresh_can_write(conn, list_id)?;
    if same_columns && !all {
        return Ok(());
    }
    let ids: Vec<String> = {
        let mut st = conn.prepare("SELECT card_id FROM board_cards WHERE list_id = ?1").map_err(sql)?;
        st.query_map([list_id], |r| r.get(0)).map_err(sql)?.collect::<Result<_, _>>().map_err(sql)?
    };
    let layout = Board::read(Some(&json));
    for id in ids {
        render_with(conn, list_id, &id, &layout)?;
    }
    Ok(())
}

struct CardRow {
    task_id: Option<String>,
    content: Map<String, Value>,
    place: Value,
    updated_ts: Option<i64>,
}

fn card_row(conn: &Connection, list_id: i64, card: &str) -> Result<Option<CardRow>, String> {
    conn.query_row(
        "SELECT task_id, content_json, place_json, updated_ts FROM board_cards WHERE list_id = ?1 AND card_id = ?2",
        params![list_id, card],
        |r| {
            let c: String = r.get(1)?;
            let p: String = r.get(2)?;
            Ok(CardRow {
                task_id: r.get(0)?,
                content: serde_json::from_str(&c).unwrap_or_default(),
                place: serde_json::from_str(&p).unwrap_or(Value::Null),
                updated_ts: r.get(3)?,
            })
        },
    )
    .optional()
    .map_err(sql)
}

/// The card's content and place as the user sees them.
fn effective_card(conn: &Connection, list_id: i64, card: &str, row: &CardRow) -> Result<(Map<String, Value>, Place), String> {
    let mut content = row.content.clone();
    for (patch, exact) in pending_patches(conn, list_id, "content", card)? {
        content = match exact {
            Some(e) => e,
            None => apply_patch(&content, &patch),
        };
    }
    let place = match pending_patches(conn, list_id, "place", card)?.pop() {
        // Someone else's place sent again (their move won): that one.
        Some((p, e)) => Place::read(&Value::Object(e.unwrap_or(p))),
        None => Place::read(&row.place),
    };
    Ok((content, place))
}

/// Draw one card's tasks row from the room's state and the user's pending
/// changes (made, changed, or removed when deleted or unreadable).
pub fn render_card(conn: &Connection, list_id: i64, card: &str) -> Result<(), String> {
    let layout = Board::read(conn.query_row("SELECT board FROM task_lists WHERE id = ?1", [list_id], |r| r.get::<_, Option<String>>(0)).optional().map_err(sql)?.flatten().as_deref());
    render_with(conn, list_id, card, &layout)
}

fn render_with(conn: &Connection, list_id: i64, card: &str, layout: &Board) -> Result<(), String> {
    let Some(row) = card_row(conn, list_id, card)? else { return Ok(()) };
    let (content, place) = effective_card(conn, list_id, card, &row)?;
    let fields = match read_card(&Value::Object(content)) {
        CardRead::Card(f) => f,
        CardRead::Deleted | CardRead::Unreadable => {
            if let Some(t) = &row.task_id {
                store::remove_task(conn, t)?;
            }
            conn.execute("UPDATE board_cards SET task_id = NULL WHERE list_id = ?1 AND card_id = ?2", params![list_id, card]).map_err(sql)?;
            return Ok(());
        }
    };
    // The card's column; one that no longer exists: its status's (the first
    // open column).
    let col = layout.columns.iter().find(|c| c.id == place.column);
    let held = col.map_or(Held::NeedsAction, |c| c.held(false));
    // What stays on the user's row: the reminder, the mail, and the rest of
    // its object a card does not carry (a list of Rave's own shared keeps
    // its tasks' UIDs and other properties; [`vtodo::as_card`]).
    type Local = (Option<i64>, Option<String>, Option<String>, Option<u32>, String);
    let local: Option<Local> = match &row.task_id {
        Some(t) => conn
            .query_row("SELECT reminder_minutes, mail_message_id, mail_folder, mail_uid, raw FROM tasks WHERE id = ?1", [t], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .optional()
            .map_err(sql)?,
        None => None,
    };
    let (reminder, mail, kept) = match local {
        Some((rem, mid, folder, uid, raw)) => (rem, (mid.is_some() || folder.is_some() || uid.is_some()).then_some(MailLink { message_id: mid, folder, uid }), vtodo::as_card(&raw)),
        None => (None, None, None),
    };
    let patch = Patch {
        title: Some(fields.title.clone()),
        notes: Some(fields.notes.clone()),
        due: Some(fields.due.clone()),
        priority: Some(fields.priority),
        status: Some(held.status().to_string()),
        column: Some(col.filter(|c| c.role().is_none()).map(|c| c.id.clone())),
        reminder_minutes: Some(reminder.filter(|_| fields.due.is_some())),
        mail: Some(mail),
        parent_uid: Some(None),
        ..Patch::default()
    };
    let when = row.updated_ts.or(fields.created_ts).and_then(chrono::DateTime::from_timestamp_millis).unwrap_or_else(chrono::Utc::now);
    let created = fields.created_ts.and_then(chrono::DateTime::from_timestamp_millis).unwrap_or(when);
    let drawn = match kept {
        Some(k) => vtodo::apply(&k, &patch, when),
        None => vtodo::new_object(card, &patch, created).and_then(|r| if held == Held::Completed { vtodo::apply(&r, &Patch { status: Some("COMPLETED".into()), ..Patch::default() }, when) } else { Ok(r) }),
    };
    let raw = match drawn {
        Ok(r) => r,
        Err(e) => {
            tracing::debug!(error = ?e, "shared board: card not drawn");
            return Ok(());
        }
    };
    let zone = vtodo::zone_or_utc(crate::db::calendar::saved_time_zone(conn).as_deref());
    let Some(todo) = vtodo::parse(&raw, zone) else { return Ok(()) };
    let task_id = row.task_id.clone().unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    store::put_task(conn, &task_id, list_id, &store::RemoteRef::default(), &raw, &todo, "")?;
    let assignees = serde_json::to_string(&fields.assignees).map_err(|e| e.to_string())?;
    conn.execute("UPDATE tasks SET order_key = ?2, archived = ?3, assignees = ?4 WHERE id = ?1", params![task_id, place.order, place.archived as i64, assignees]).map_err(sql)?;
    // Labels, milestone and number as the card has them (`super::marks`).
    conn.execute(
        "UPDATE tasks SET labels = ?2, milestone = ?3, number = ?4, links = ?5 WHERE id = ?1",
        params![task_id, json!(fields.labels).to_string(), fields.milestone, fields.number, super::links::stored_json(&fields.links)],
    )
    .map_err(sql)?;
    if fields.number.is_some() {
        super::marks::note_shown(conn, list_id)?;
    }
    conn.execute("UPDATE board_cards SET task_id = ?3 WHERE list_id = ?1 AND card_id = ?2", params![list_id, card, task_id]).map_err(sql)?;
    Ok(())
}

/// Boards already told about in the log as over [`MAX_TOTAL_CARDS`].
static OVER_CARDS: std::sync::Mutex<Option<HashSet<String>>> = std::sync::Mutex::new(None);

/// Whether a card id is new to the board while it holds
/// [`MAX_TOTAL_CARDS`] already: such a card (sent by another member past
/// the limit) is not taken in. Logged once per board.
fn over_cards(conn: &Connection, list_id: i64, card: &str) -> Result<bool, String> {
    let known: bool =
        conn.query_row("SELECT COUNT(*) FROM board_cards WHERE list_id = ?1 AND card_id = ?2", params![list_id, card], |r| r.get::<_, i64>(0)).map_err(sql)? > 0;
    if known {
        return Ok(false);
    }
    let total: i64 = conn.query_row("SELECT COUNT(*) FROM board_cards WHERE list_id = ?1", [list_id], |r| r.get(0)).map_err(sql)?;
    if total < MAX_TOTAL_CARDS {
        return Ok(false);
    }
    let room_id = room(conn, list_id)?.map(|r| r.room_id).unwrap_or_default();
    let mut told = OVER_CARDS.lock().unwrap_or_else(|e| e.into_inner());
    if told.get_or_insert_with(HashSet::new).insert(room_id) {
        tracing::warn!(list_id, "shared board: more cards than a board holds; new ones are left out");
    }
    Ok(true)
}

/// Store a state event's content as held for its card or the board.
/// Returns false when the card was left out ([`over_cards`]).
fn hold(conn: &Connection, list_id: i64, ev: &StateEvent) -> Result<bool, String> {
    if ev.kind != BOARD_EVENT && over_cards(conn, list_id, &ev.state_key)? {
        return Ok(false);
    }
    let content = serde_json::to_string(&ev.content).map_err(|e| e.to_string())?;
    match ev.kind.as_str() {
        BOARD_EVENT => {
            conn.execute("UPDATE board_rooms SET board_event = ?2, board_json = ?3 WHERE list_id = ?1", params![list_id, ev.event_id, content]).map_err(sql)?;
        }
        CARD_EVENT => {
            conn.execute(
                "INSERT INTO board_cards (list_id, card_id, content_event, content_json, updated_by, updated_ts, content_ts) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)
                 ON CONFLICT (list_id, card_id) DO UPDATE SET content_event = excluded.content_event, content_json = excluded.content_json,
                     updated_by = excluded.updated_by, updated_ts = excluded.updated_ts, content_ts = excluded.content_ts",
                params![list_id, ev.state_key, ev.event_id, content, ev.sender, ev.ts],
            )
            .map_err(sql)?;
        }
        PLACE_EVENT => {
            conn.execute(
                "INSERT INTO board_cards (list_id, card_id, place_event, place_json, updated_by, updated_ts, place_by) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?5)
                 ON CONFLICT (list_id, card_id) DO UPDATE SET place_event = excluded.place_event, place_json = excluded.place_json,
                     updated_by = excluded.updated_by, updated_ts = excluded.updated_ts, place_by = excluded.place_by",
                params![list_id, ev.state_key, ev.event_id, content, ev.sender, ev.ts],
            )
            .map_err(sql)?;
        }
        _ => {}
    }
    Ok(true)
}

/// The event held for an event's (type, state key), with its content.
fn held_of(conn: &Connection, list_id: i64, kind: &str, key: &str) -> Result<(Option<String>, Map<String, Value>), String> {
    let row: Option<(Option<String>, Option<String>)> = match kind {
        BOARD_EVENT => conn.query_row("SELECT board_event, board_json FROM board_rooms WHERE list_id = ?1", [list_id], |r| Ok((r.get(0)?, r.get(1)?))).optional(),
        CARD_EVENT => conn
            .query_row("SELECT content_event, content_json FROM board_cards WHERE list_id = ?1 AND card_id = ?2", params![list_id, key], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional(),
        _ => conn
            .query_row("SELECT place_event, place_json FROM board_cards WHERE list_id = ?1 AND card_id = ?2", params![list_id, key], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional(),
    }
    .map_err(sql)?;
    let (ev, content) = row.unwrap_or((None, None));
    Ok((ev, content.and_then(|c| serde_json::from_str(&c).ok()).unwrap_or_default()))
}

/// A sent entry waiting for its echo.
struct InFlight {
    id: i64,
    sent_on: Option<String>,
    base_json: Map<String, Value>,
    patch: Map<String, Value>,
    exact: bool,
    retried: bool,
    /// A neighbour's place sent again only to respace the column.
    respace: bool,
}

fn in_flight(conn: &Connection, list_id: i64, event_id: &str) -> Result<Option<InFlight>, String> {
    conn.query_row(
        "SELECT id, sent_on, base_json, patch_json, exact_json IS NOT NULL, retried, base_event IS ?3 FROM board_outbox WHERE list_id = ?1 AND sent_event = ?2",
        params![list_id, event_id, RESPACE_MARK],
        |r| {
            Ok(InFlight {
                id: r.get(0)?,
                sent_on: r.get(1)?,
                base_json: r.get::<_, Option<String>>(2)?.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default(),
                patch: serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or_default(),
                exact: r.get(4)?,
                retried: r.get::<_, i64>(5)? != 0,
                respace: r.get::<_, i64>(6)? != 0,
            })
        },
    )
    .optional()
    .map_err(sql)
}

/// A state event seen live (sync). Its echo confirms the user's change, or
/// shows that another came in between (§4.6): the fields the user changed
/// go on top of theirs once, or theirs stays when both changed one.
pub fn apply_live(conn: &Connection, list_id: i64, ev: &StateEvent) -> Result<Outcome, String> {
    let mut out = Outcome::default();
    let (held, before) = held_of(conn, list_id, &ev.kind, &ev.state_key)?;
    if held.as_deref() == Some(ev.event_id.as_str()) {
        // Already read (from /state): only the echo's entry is left to clear.
        conn.execute("DELETE FROM board_outbox WHERE list_id = ?1 AND sent_event = ?2", params![list_id, ev.event_id]).map_err(sql)?;
        return Ok(out);
    }
    if ev.kind != BOARD_EVENT && !is_card_id(&ev.state_key) {
        return Ok(out);
    }
    if ev.kind == BOARD_EVENT && !ev.state_key.is_empty() {
        return Ok(out);
    }
    let tx = write_tx(conn)?;
    let _by = super::hooks::acting(super::hooks::Actor::Member(ev.sender.clone()));
    // Replaced an event Rave did not have: something was missed.
    if ev.replaces.is_some() && ev.replaces != held {
        out.gap = true;
    }
    if let Some(f) = in_flight(&tx, list_id, &ev.event_id)? {
        let overwrote = ev.replaces.is_some() && ev.replaces != f.sent_on;
        let theirs = Place::read(&Value::Object(before.clone()));
        let moved_away = ev.kind == PLACE_EVENT && !theirs.column.is_empty() && theirs.column != Place::read(&Value::Object(f.patch.clone())).column;
        if overwrote && moved_away && !f.retried && ev.replaces == held {
            // Someone else moved the card to another column just before
            // ours (§4.6: a concurrent move by someone else wins): their
            // place goes out again on top of ours, and the user is told.
            // A neighbour's place sent only to respace: theirs goes back
            // out the same, but the user moved nothing to be told about.
            if !f.respace {
                let by: Option<String> = tx
                    .query_row("SELECT place_by FROM board_cards WHERE list_id = ?1 AND card_id = ?2", params![list_id, ev.state_key], |r| r.get(0))
                    .optional()
                    .map_err(sql)?
                    .flatten();
                let b = layout(&tx, list_id)?;
                let title = visible_content(&tx, list_id, &ev.state_key)?.get("title").and_then(Value::as_str).unwrap_or("").to_string();
                out.moves.push(LostMove { card: ev.state_key.clone(), by: by.unwrap_or_default(), column: column_name(&b, &theirs.column).unwrap_or_default(), title });
            }
            tx.execute(
                "UPDATE board_outbox SET exact_json = ?2, base_event = ?3, sent_event = NULL, sent_on = NULL, sent_at = NULL, retried = 1, next_at = ?4 WHERE id = ?1",
                params![f.id, Value::Object(before.clone()).to_string(), ev.event_id, now_ms()],
            )
            .map_err(sql)?;
            out.send = true;
        } else if !overwrote || ev.kind == PLACE_EVENT || f.retried || (f.exact && f.patch.is_empty()) {
            // Confirmed (a move by someone else in between: last write wins).
            tx.execute("DELETE FROM board_outbox WHERE id = ?1", [f.id]).map_err(sql)?;
        } else if ev.replaces == held {
            // Theirs came just before ours: put the user's fields on theirs,
            // or give theirs back when both changed a field.
            let fresh = before.clone();
            let clash = clashes(&f.base_json, &fresh, &f.patch);
            let exact = if clash { fresh } else { apply_patch(&fresh, &f.patch) };
            if clash {
                out.conflicts.push(ev.state_key.clone());
                // Theirs stays: an assignment of the user's made here no longer counts.
                forget_assignment(&tx, list_id, &ev.state_key)?;
            }
            tx.execute(
                "UPDATE board_outbox SET exact_json = ?2, base_event = ?3, sent_event = NULL, sent_on = NULL, sent_at = NULL, retried = 1, next_at = ?4 WHERE id = ?1",
                params![f.id, serde_json::to_string(&exact).map_err(|e| e.to_string())?, ev.event_id, now_ms()],
            )
            .map_err(sql)?;
            out.send = true;
        } else {
            tx.execute("DELETE FROM board_outbox WHERE id = ?1", [f.id]).map_err(sql)?;
        }
    }
    super::seen::note_state(&tx, list_id, ev, &before)?;
    if !hold(&tx, list_id, ev)? {
        tx.commit().map_err(sql)?;
        return Ok(out);
    }
    if ev.kind == BOARD_EVENT {
        render_board(&tx, list_id, false)?;
    } else {
        render_card(&tx, list_id, &ev.state_key)?;
    }
    // A card numbered as one of the user's made later: theirs gets another
    // (the user's Rave renumbers it, not the member whose event came in).
    if ev.kind == CARD_EVENT && super::marks::duplicated(&tx, list_id, &ev.state_key)? {
        let _me = super::hooks::acting(super::hooks::Actor::Me);
        if super::marks::fix_numbers(&tx, list_id, false)? {
            out.send = true;
        }
    }
    tx.commit().map_err(sql)?;
    out.changed = true;
    Ok(out)
}

/// The whole state as `/state` gave it: every board event held, sent
/// changes settled. The caller keeps live events of the room waiting
/// meanwhile, so none is older than what it holds after.
pub fn apply_full(conn: &Connection, list_id: i64, events: &[StateEvent], now: i64) -> Result<Outcome, String> {
    let mut out = Outcome::default();
    let tx = write_tx(conn)?;
    // The board's first read is its projection, not a change (no task events).
    let first: bool = tx.query_row("SELECT state_synced_at IS NULL FROM board_rooms WHERE list_id = ?1", [list_id], |r| r.get(0)).optional().map_err(sql)?.unwrap_or(true);
    let _by = super::hooks::acting(if first { super::hooks::Actor::Quiet } else { super::hooks::Actor::Board });
    if first {
        // What changes since is news (`super::seen`).
        super::seen::seen_at(&tx, list_id)?;
    }
    for ev in events {
        if (ev.kind == BOARD_EVENT && !ev.state_key.is_empty()) || (ev.kind != BOARD_EVENT && !is_card_id(&ev.state_key)) {
            continue;
        }
        // The same event: unless it was redacted since (its content gone).
        let (held, content) = held_of(&tx, list_id, &ev.kind, &ev.state_key)?;
        if held.as_deref() == Some(ev.event_id.as_str()) && ev.content.as_object() == Some(&content) {
            continue;
        }
        // Read again after something was missed: changes by others are news
        // (the first read is the board as it was).
        if !first && held.as_deref() != Some(ev.event_id.as_str()) {
            super::seen::note_state(&tx, list_id, ev, &content)?;
        }
        out.changed |= hold(&tx, list_id, ev)?;
    }
    // Sent changes: the state shows theirs or a later one, or (long after)
    // nothing came of them.
    let sent: Vec<(i64, String, String, String, Option<String>, i64)> = {
        let mut st = tx.prepare("SELECT id, kind, card_id, sent_event, sent_on, COALESCE(sent_at, 0) FROM board_outbox WHERE list_id = ?1 AND sent_event IS NOT NULL").map_err(sql)?;
        st.query_map([list_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))).map_err(sql)?.collect::<Result<_, _>>().map_err(sql)?
    };
    for (id, kind, card, sent_event, sent_on, sent_at) in sent {
        let ek = match kind.as_str() {
            "board" => BOARD_EVENT,
            "content" => CARD_EVENT,
            _ => PLACE_EVENT,
        };
        let (held, _) = held_of(&tx, list_id, ek, &card)?;
        let settled = held.as_deref() == Some(sent_event.as_str()) || (held != sent_on) || now - sent_at > 10 * ECHO_WAIT_MS;
        if settled {
            tx.execute("DELETE FROM board_outbox WHERE id = ?1", [id]).map_err(sql)?;
        }
    }
    tx.execute("UPDATE board_rooms SET state_synced_at = ?2 WHERE list_id = ?1", params![list_id, now]).map_err(sql)?;
    render_board(&tx, list_id, true)?;
    // Cards of the user's without a number, or numbered as another made
    // before (the user's renumbering, not a member's).
    let renumbered = {
        let _me = super::hooks::acting(if first { super::hooks::Actor::Quiet } else { super::hooks::Actor::Me });
        super::marks::fix_numbers(&tx, list_id, true)?
    };
    if renumbered {
        out.send = true;
    }
    tx.commit().map_err(sql)?;
    Ok(out)
}

/// The held event ids of a board (to tell whether a redaction hit one).
pub fn holds_event(conn: &Connection, list_id: i64, event_id: &str) -> Result<bool, String> {
    let n: i64 = conn
        .query_row(
            "SELECT (SELECT COUNT(*) FROM board_rooms WHERE list_id = ?1 AND board_event = ?2)
                  + (SELECT COUNT(*) FROM board_cards WHERE list_id = ?1 AND (content_event = ?2 OR place_event = ?2))",
            params![list_id, event_id],
            |r| r.get(0),
        )
        .map_err(sql)?;
    Ok(n > 0)
}

// ---------------------------------------------------------------------------
// The user's changes
// ---------------------------------------------------------------------------

/// A change to post in the room's next notice.
#[derive(Debug, Clone, PartialEq, Serialize, serde::Deserialize)]
pub struct Change {
    pub card: String,
    /// created | moved | done | deleted | edited | archived | assigned |
    /// unassigned (`to_name`: the assignees)
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// The card's title as Rave had it (not sent as a field).
    #[serde(default)]
    pub title: String,
    /// The columns' names then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_name: Option<String>,
}

/// `at` is the entry's (list, card, kind).
fn queue(conn: &Connection, at: (i64, &str, &str), base: (Option<String>, Option<String>), patch: &Value, exact: Option<&Value>, next_at: i64) -> Result<(), String> {
    let (list_id, card, kind) = at;
    let now = now_ms();
    conn.execute(
        "INSERT INTO board_outbox (list_id, card_id, kind, base_event, base_json, patch_json, exact_json, next_at, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![list_id, card, kind, base.0, base.1, patch.to_string(), exact.map(|e| e.to_string()), next_at, now],
    )
    .map_err(sql)?;
    Ok(())
}

/// Queue a change of fields of a card's content or the board: joined to an
/// unsent one, else made on what the user sees (the held event, or the one
/// a sent change of theirs is about to become).
fn queue_fields(conn: &Connection, list_id: i64, kind: &str, card: &str, mut patch: Map<String, Value>) -> Result<(), String> {
    if kind == "content" {
        mark_agent(&mut patch);
    }
    let unsent: Option<(i64, String, Option<String>)> = conn
        .query_row(
            "SELECT id, patch_json, exact_json FROM board_outbox WHERE list_id = ?1 AND kind = ?2 AND card_id = ?3 AND sent_event IS NULL ORDER BY id DESC LIMIT 1",
            params![list_id, kind, card],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(sql)?;
    if let Some((id, p, exact)) = unsent {
        match exact {
            // A delete waiting: nothing else matters.
            Some(e) if e == "{}" => {}
            Some(e) => {
                let e: Map<String, Value> = serde_json::from_str(&e).unwrap_or_default();
                let merged = apply_patch(&e, &patch);
                conn.execute("UPDATE board_outbox SET exact_json = ?2 WHERE id = ?1", params![id, Value::Object(merged).to_string()]).map_err(sql)?;
            }
            None => {
                let mut p: Map<String, Value> = serde_json::from_str(&p).unwrap_or_default();
                // The latest change says whose it is.
                p.remove(VIA_KEY);
                p.extend(patch);
                conn.execute("UPDATE board_outbox SET patch_json = ?2 WHERE id = ?1", params![id, Value::Object(p).to_string()]).map_err(sql)?;
            }
        }
        return Ok(());
    }
    let ek = if kind == "board" { BOARD_EVENT } else { CARD_EVENT };
    let (held, held_json) = held_of(conn, list_id, ek, card)?;
    let flying: Option<String> = conn
        .query_row(
            "SELECT sent_event FROM board_outbox WHERE list_id = ?1 AND kind = ?2 AND card_id = ?3 AND sent_event IS NOT NULL ORDER BY id DESC LIMIT 1",
            params![list_id, kind, card],
            |r| r.get(0),
        )
        .optional()
        .map_err(sql)?;
    let base = match flying {
        Some(ev) => {
            let seen = if kind == "board" { effective_board(conn, list_id)? } else { visible_content(conn, list_id, card)? };
            (Some(ev), Some(Value::Object(seen).to_string()))
        }
        None => (held, Some(Value::Object(held_json).to_string())),
    };
    queue(conn, (list_id, card, kind), base, &Value::Object(patch), None, now_ms())
}

/// Queue a change of a card's content fields (no notice) and draw the card
/// again, in the caller's transaction.
pub(super) fn queue_card_fields(conn: &Connection, list_id: i64, card: &str, patch: Map<String, Value>) -> Result<(), String> {
    queue_fields(conn, list_id, "content", card, patch)?;
    render_card(conn, list_id, card)
}

pub(super) fn visible_content(conn: &Connection, list_id: i64, card: &str) -> Result<Map<String, Value>, String> {
    match card_row(conn, list_id, card)? {
        Some(row) => Ok(effective_card(conn, list_id, card, &row)?.0),
        None => Ok(Map::new()),
    }
}

/// Queue a card's place (replacing one not sent yet).
fn queue_place(conn: &Connection, list_id: i64, card: &str, place: &Place) -> Result<(), String> {
    queue_place_as(conn, list_id, card, place, None)
}

/// The base event of a place sent only because its column was respaced
/// around a card the user moved: losing it to someone else's move is not
/// the user's move lost.
const RESPACE_MARK: &str = "respace";

fn queue_place_as(conn: &Connection, list_id: i64, card: &str, place: &Place, mark: Option<&str>) -> Result<(), String> {
    // A move of the card itself still waiting stays the user's move.
    let moved: bool = conn
        .query_row(
            "SELECT COUNT(*) FROM board_outbox WHERE list_id = ?1 AND kind = 'place' AND card_id = ?2 AND sent_event IS NULL AND base_event IS NULL",
            params![list_id, card],
            |r| r.get::<_, i64>(0),
        )
        .map_err(sql)?
        > 0;
    let mark = mark.filter(|_| !moved);
    let mut v = place.to_json();
    if let Some(m) = v.as_object_mut() {
        mark_agent(m);
    }
    // Replaced in its row: one the writer has taken already is split off
    // again when it went out ([`state_sent`]).
    let unsent: Option<i64> = conn
        .query_row(
            "SELECT id FROM board_outbox WHERE list_id = ?1 AND kind = 'place' AND card_id = ?2 AND sent_event IS NULL ORDER BY id DESC LIMIT 1",
            params![list_id, card],
            |r| r.get(0),
        )
        .optional()
        .map_err(sql)?;
    let Some(id) = unsent else { return queue(conn, (list_id, card, "place"), (mark.map(str::to_string), None), &v, None, now_ms()) };
    conn.execute("DELETE FROM board_outbox WHERE list_id = ?1 AND kind = 'place' AND card_id = ?2 AND sent_event IS NULL AND id != ?3", params![list_id, card, id]).map_err(sql)?;
    let now = now_ms();
    conn.execute(
        "UPDATE board_outbox SET base_event = ?2, base_json = NULL, patch_json = ?3, exact_json = NULL, retried = 0, next_at = ?4, created_at = ?4 WHERE id = ?1",
        params![id, mark, v.to_string(), now],
    )
    .map_err(sql)?;
    Ok(())
}

/// Queue a notice line when the board posts that kind of change.
fn queue_notice(conn: &Connection, list_id: i64, change: &Change) -> Result<(), String> {
    let b = effective_board(conn, list_id)?;
    let level = b.get("notices").and_then(Value::as_str).unwrap_or("changes");
    let posted = match level {
        "off" => false,
        "all" => true,
        _ => change.action != "edited",
    };
    if !posted {
        return Ok(());
    }
    let last: Option<i64> = conn.query_row("SELECT notice_at FROM board_rooms WHERE list_id = ?1", [list_id], |r| r.get(0)).optional().map_err(sql)?.flatten();
    let now = now_ms();
    let next = (now + NOTICE_WAIT_MS).max(last.map_or(0, |l| l + NOTICE_GAP_MS));
    // Joined to one waiting already, so the group goes out together.
    let waiting: Option<i64> = conn.query_row("SELECT MIN(next_at) FROM board_outbox WHERE list_id = ?1 AND kind = 'notice'", [list_id], |r| r.get(0)).map_err(sql)?;
    let next = waiting.unwrap_or(next);
    queue(conn, (list_id, "", "notice"), (None, None), &serde_json::to_value(change).map_err(|e| e.to_string())?, None, next)
}

/// A card on a shared board as a write needs it.
pub(super) struct Target {
    pub list_id: i64,
    pub card: String,
    pub can_write: bool,
}

pub(super) fn target(conn: &Connection, task_id: &str) -> Result<Option<Target>, String> {
    conn.query_row(
        "SELECT c.list_id, c.card_id, l.can_write FROM board_cards c JOIN task_lists l ON l.id = c.list_id WHERE c.task_id = ?1 AND l.kind = 'matrix'",
        [task_id],
        |r| Ok(Target { list_id: r.get(0)?, card: r.get(1)?, can_write: r.get::<_, i64>(2)? != 0 }),
    )
    .optional()
    .map_err(sql)
}

fn layout(conn: &Connection, list_id: i64) -> Result<Board, String> {
    Ok(Board::read(conn.query_row("SELECT board FROM task_lists WHERE id = ?1", [list_id], |r| r.get::<_, Option<String>>(0)).map_err(sql)?.as_deref()))
}

fn column_name(b: &Board, id: &str) -> Option<String> {
    b.columns.iter().find(|c| c.id == id).map(|c| if c.name.trim().is_empty() { role_name(c.role()).to_string() } else { c.name.clone() })
}

/// The column a task's status goes to on this board.
fn column_for_status(b: &Board, status: Held) -> Option<String> {
    b.column_for(status, None, false).map(|i| b.columns[i].id.clone())
}

/// The key at the bottom of a column (after its last keyed card).
fn bottom_key(conn: &Connection, list_id: i64, b: &Board, column: &str, except: &str) -> Result<String, String> {
    let Some(ci) = b.columns.iter().position(|c| c.id == column) else { return Ok(String::new()) };
    let facts = board::facts(conn, list_id, false)?;
    let cols = board::arrange(b, &facts, false);
    let column: Vec<(String, String)> = cols[ci].iter().map(|&i| &facts[i]).filter(|f| f.id != except).map(|f| (f.id.clone(), f.key.clone())).collect();
    let last = column.iter().rev().find(|(_, k)| order::is_valid(k)).map(|(_, k)| k.clone());
    Ok(order::key_between(last.as_deref(), None).unwrap_or_default())
}

/// A card without assignees (the tests' shorthand).
#[cfg(test)]
pub fn create_card(conn: &Connection, list_id: i64, patch: &Patch, column: Option<&str>) -> Result<Result<String, TaskError>, String> {
    create_card_for(conn, list_id, patch, column, &[])
}

/// A new card on a shared board from a task's fields (`column`: where; else
/// the column of the task's status), assigned to `assignees` (Matrix IDs or
/// "me", as [`assign_card`] takes them) in its first content event. Returns
/// the task's id.
pub fn create_card_for(conn: &Connection, list_id: i64, patch: &Patch, column: Option<&str>, assignees: &[String]) -> Result<Result<String, TaskError>, String> {
    let Some(r) = room(conn, list_id)? else { return Ok(Err(TaskError::NotFound)) };
    let who = match clean_assignees(assignees, &r.user_id) {
        Ok(w) => w,
        Err(e) => return Ok(Err(e)),
    };
    let can_write: bool = conn.query_row("SELECT can_write FROM task_lists WHERE id = ?1", [list_id], |x| x.get::<_, i64>(0)).map_err(sql)? != 0;
    if !can_write {
        return Ok(Err(TaskError::ReadOnly));
    }
    let (live, total): (i64, i64) =
        conn.query_row("SELECT COUNT(task_id), COUNT(*) FROM board_cards WHERE list_id = ?1", [list_id], |x| Ok((x.get(0)?, x.get(1)?))).map_err(sql)?;
    if live >= MAX_LIVE_CARDS || total >= MAX_TOTAL_CARDS {
        return Ok(Err(TaskError::Limit));
    }
    let mut c = content_patch(patch);
    let title = c.get("title").and_then(Value::as_str).unwrap_or("").to_string();
    if title.chars().count() > MAX_TITLE_CHARS || c.get("notes").and_then(Value::as_str).is_some_and(|n| n.chars().count() > MAX_NOTES_CHARS) {
        return Ok(Err(TaskError::Invalid("Too long for a shared board".into())));
    }
    c.insert("title".into(), Value::String(title.clone()));
    c.retain(|_, v| !v.is_null());
    if !r.user_id.is_empty() {
        c.insert("created_by".into(), Value::String(r.user_id.clone()));
    }
    c.insert("created_ts".into(), json!(now_ms()));
    c.insert("number".into(), json!(super::marks::next_number(conn, list_id)?));
    mark_agent(&mut c);
    if !who.is_empty() {
        c.insert("assignees".into(), json!(who));
    }
    if serde_json::to_string(&c).map_or(true, |s| s.len() > MAX_CARD_BYTES) {
        return Ok(Err(TaskError::Limit));
    }
    let b = layout(conn, list_id)?;
    let status = match (&patch.status, patch.completed) {
        (Some(s), _) => Held::of(Some(s), false, false),
        (None, Some(true)) => Held::Completed,
        _ => Held::NeedsAction,
    };
    let col = column.filter(|c| b.columns.iter().any(|x| x.id == *c)).map(str::to_string).or_else(|| column_for_status(&b, status));
    let Some(col) = col else { return Ok(Err(TaskError::Invalid("Invalid column".into()))) };
    let card = loop {
        let id = new_card_id();
        let taken: bool = conn.query_row("SELECT COUNT(*) FROM board_cards WHERE list_id = ?1 AND card_id = ?2", params![list_id, id], |x| x.get::<_, i64>(0)).map_err(sql)? > 0;
        if !taken {
            break id;
        }
    };
    let tx = write_tx(conn)?;
    let key = bottom_key(&tx, list_id, &b, &col, "")?;
    tx.execute("INSERT INTO board_cards (list_id, card_id, updated_ts) VALUES (?1, ?2, ?3)", params![list_id, card, now_ms()]).map_err(sql)?;
    let content = Value::Object(c);
    queue(&tx, (list_id, &card, "content"), (None, Some("{}".into())), &Value::Object(Map::new()), Some(&content), now_ms())?;
    queue_place(&tx, list_id, &card, &Place { column: col.clone(), order: key, archived: false, extra: Map::new() })?;
    queue_notice(&tx, list_id, &Change { card: card.clone(), action: "created".into(), from: None, to: Some(col.clone()), title, from_name: None, to_name: column_name(&b, &col) })?;
    render_with(&tx, list_id, &card, &b)?;
    let task: Option<String> = tx.query_row("SELECT task_id FROM board_cards WHERE list_id = ?1 AND card_id = ?2", params![list_id, card], |x| x.get(0)).map_err(sql)?;
    let Some(task) = task else { return Ok(Err(TaskError::Invalid("unreadable".into()))) };
    set_local(&tx, &task, patch)?;
    tx.commit().map_err(sql)?;
    if !who.is_empty() {
        note_assignment(&r.room_id, &card, &who);
    }
    Ok(Ok(task))
}

/// The reminder and the mail of a card's task (never sent to the room).
fn set_local(conn: &Connection, task_id: &str, patch: &Patch) -> Result<(), String> {
    if patch.reminder_minutes.is_none() && patch.mail.is_none() {
        return Ok(());
    }
    let Some(s) = store::stored(conn, task_id)? else { return Ok(()) };
    let local = Patch { reminder_minutes: patch.reminder_minutes, mail: patch.mail.clone(), ..Patch::default() };
    let Ok(raw) = vtodo::apply(&s.raw, &local, chrono::Utc::now()) else { return Ok(()) };
    let zone = vtodo::zone_or_utc(crate::db::calendar::saved_time_zone(conn).as_deref());
    let Some(todo) = vtodo::parse(&raw, zone) else { return Ok(()) };
    let (key, archived): (String, i64) = conn.query_row("SELECT order_key, archived FROM tasks WHERE id = ?1", [task_id], |r| Ok((r.get(0)?, r.get(1)?))).map_err(sql)?;
    store::put_task(conn, task_id, s.list_id, &store::RemoteRef::default(), &raw, &todo, "")?;
    conn.execute("UPDATE tasks SET order_key = ?2, archived = ?3 WHERE id = ?1", params![task_id, key, archived]).map_err(sql).map(|_| ())
}

/// Whether a task is a card on a shared board.
pub fn is_card(conn: &Connection, task_id: &str) -> Result<bool, String> {
    Ok(target(conn, task_id)?.is_some())
}

/// Change a card from a task change: title, notes, due date and priority go
/// to its content; done, status or column move it; the reminder and the
/// mail stay on the user's row.
pub fn update_card(conn: &Connection, task_id: &str, patch: &Patch) -> Result<Result<(), TaskError>, String> {
    let Some(t) = target(conn, task_id)? else { return Ok(Err(TaskError::NotFound)) };
    if !t.can_write {
        return Ok(Err(TaskError::ReadOnly));
    }
    let mut c = content_patch(patch);
    let tx = write_tx(conn)?;
    let b = layout(&tx, t.list_id)?;
    let before = visible_content(&tx, t.list_id, &t.card)?;
    let title = before.get("title").and_then(Value::as_str).unwrap_or("").to_string();
    // Appended to the notes as the card has them now (in this transaction);
    // only the notes go out, as for any notes change.
    if let Some(add) = &patch.notes_append {
        let notes = vtodo::append_notes(before.get("notes").and_then(Value::as_str).unwrap_or(""), add);
        if notes.chars().count() > MAX_NOTES_CHARS {
            return Ok(Err(TaskError::Invalid(format!("The notes would be over the {MAX_NOTES_CHARS} characters a shared board's card holds"))));
        }
        c.insert("notes".into(), Value::String(notes));
    }
    if !c.is_empty() {
        let after = apply_patch(&before, &c);
        if !matches!(read_card(&Value::Object(after.clone())), CardRead::Card(_)) {
            return Ok(Err(TaskError::Invalid("Too long for a shared board".into())));
        }
        if c.iter().any(|(k, v)| before.get(k).unwrap_or(&Value::Null) != v) {
            queue_fields(&tx, t.list_id, "content", &t.card, c)?;
            let new_title = after.get("title").and_then(Value::as_str).unwrap_or("").to_string();
            queue_notice(&tx, t.list_id, &Change { card: t.card.clone(), action: "edited".into(), from: None, to: None, title: new_title, from_name: None, to_name: None })?;
        }
    }
    // A status change moves the card to that status's column.
    let want = match (&patch.status, patch.completed, &patch.column) {
        (_, _, Some(Some(col))) => Some(col.clone()),
        (Some(s), _, _) => column_for_status(&b, Held::of(Some(s), false, false)),
        (None, Some(done), _) => column_for_status(&b, if done { Held::Completed } else { Held::NeedsAction }),
        _ => None,
    };
    if let Some(to) = want {
        move_in(&tx, &Moving { list_id: t.list_id, card: &t.card, task_id, title: &title }, &b, &to, &Spot::default(), true)?;
    }
    render_with(&tx, t.list_id, &t.card, &b)?;
    set_local(&tx, task_id, patch)?;
    tx.commit().map_err(sql)?;
    Ok(Ok(()))
}

/// Delete a card (its content becomes `{}`).
pub fn delete_card(conn: &Connection, task_id: &str) -> Result<Result<(), TaskError>, String> {
    let Some(t) = target(conn, task_id)? else { return Ok(Err(TaskError::NotFound)) };
    if !t.can_write {
        return Ok(Err(TaskError::ReadOnly));
    }
    let tx = write_tx(conn)?;
    let title = visible_content(&tx, t.list_id, &t.card)?.get("title").and_then(Value::as_str).unwrap_or("").to_string();
    // Unsent changes of the card go; the delete goes out whatever else
    // changed it meanwhile.
    tx.execute("DELETE FROM board_outbox WHERE list_id = ?1 AND card_id = ?2 AND kind = 'content' AND sent_event IS NULL", params![t.list_id, t.card]).map_err(sql)?;
    queue(&tx, (t.list_id, &t.card, "content"), (None, None), &Value::Object(Map::new()), Some(&json!({})), now_ms())?;
    queue_notice(&tx, t.list_id, &Change { card: t.card.clone(), action: "deleted".into(), from: None, to: None, title, from_name: None, to_name: None })?;
    render_card(&tx, t.list_id, &t.card)?;
    tx.commit().map_err(sql)?;
    Ok(Ok(()))
}

/// Move a card in the projection and queue the place events (the card's,
/// and its neighbours' when the gap had to be respaced).
/// The card being moved: its list, card id, task id and title.
struct Moving<'a> {
    list_id: i64,
    card: &'a str,
    task_id: &'a str,
    title: &'a str,
}

fn move_in(conn: &Connection, m: &Moving, b: &Board, to: &str, spot: &Spot, bottom_only: bool) -> Result<(), String> {
    let Moving { list_id, card, task_id, title } = *m;
    let Some(to_idx) = b.columns.iter().position(|c| c.id == to) else { return Ok(()) };
    let facts = board::facts(conn, list_id, false)?;
    let cols = board::arrange(b, &facts, false);
    let from = cols.iter().position(|c| c.iter().any(|&i| facts[i].id == task_id)).map(|i| b.columns[i].id.clone());
    if bottom_only && from.as_deref() == Some(to) {
        return Ok(());
    }
    let column: Vec<(String, String)> = cols[to_idx].iter().map(|&i| &facts[i]).filter(|f| f.id != task_id).map(|f| (f.id.clone(), f.key.clone())).collect();
    let pos = |id: &Option<String>| id.as_ref().and_then(|id| column.iter().position(|(c, _)| c == id));
    let index = match (pos(&spot.after), pos(&spot.before)) {
        (Some(a), _) => a + 1,
        (None, Some(bf)) => bf,
        (None, None) => column.len(),
    };
    let cards: HashMap<String, String> = {
        let mut st = conn.prepare("SELECT task_id, card_id FROM board_cards WHERE list_id = ?1 AND task_id IS NOT NULL").map_err(sql)?;
        st.query_map([list_id], |r| Ok((r.get(0)?, r.get(1)?))).map_err(sql)?.collect::<Result<_, _>>().map_err(sql)?
    };
    for (id, key) in order::place(&column, index, task_id) {
        let Some(c) = cards.get(&id) else { continue };
        let Some(row) = card_row(conn, list_id, c)? else { continue };
        let (_, mut place) = effective_card(conn, list_id, c, &row)?;
        if id == task_id {
            place.column = to.to_string();
            place.archived = false;
        } else if place.column.is_empty() || !b.columns.iter().any(|x| x.id == place.column) {
            // A neighbour respaced keeps the column it shows in.
            place.column = b.columns[to_idx].id.clone();
        }
        place.order = key;
        queue_place_as(conn, list_id, c, &place, (id != task_id).then_some(RESPACE_MARK))?;
        conn.execute("UPDATE tasks SET order_key = ?2 WHERE id = ?1", params![id, place.order]).map_err(sql)?;
    }
    if from.as_deref() != Some(to) {
        let done = b.columns[to_idx].role() == Some(Role::Done);
        queue_notice(
            conn,
            list_id,
            &Change {
                card: card.to_string(),
                action: if done { "done" } else { "moved" }.into(),
                from: from.clone(),
                to: Some(to.to_string()),
                title: title.to_string(),
                from_name: from.as_deref().and_then(|f| column_name(b, f)),
                to_name: column_name(b, to),
            },
        )?;
    }
    Ok(())
}

/// Move a card to column `to` at `spot` (board view). Returns the list.
pub fn move_card(conn: &Connection, task_id: &str, to: &str, spot: &Spot) -> Result<Result<i64, TaskError>, String> {
    let Some(t) = target(conn, task_id)? else { return Ok(Err(TaskError::NotFound)) };
    if !t.can_write {
        return Ok(Err(TaskError::ReadOnly));
    }
    let tx = write_tx(conn)?;
    let b = layout(&tx, t.list_id)?;
    if !b.columns.iter().any(|c| c.id == to) {
        return Ok(Err(TaskError::Invalid("Invalid column".into())));
    }
    let title = visible_content(&tx, t.list_id, &t.card)?.get("title").and_then(Value::as_str).unwrap_or("").to_string();
    move_in(&tx, &Moving { list_id: t.list_id, card: &t.card, task_id, title: &title }, &b, to, spot, false)?;
    render_with(&tx, t.list_id, &t.card, &b)?;
    tx.commit().map_err(sql)?;
    Ok(Ok(t.list_id))
}

/// Archive a card or bring it back. Returns the list.
pub fn set_archived(conn: &Connection, task_id: &str, archived: bool) -> Result<Result<i64, TaskError>, String> {
    let Some(t) = target(conn, task_id)? else { return Ok(Err(TaskError::NotFound)) };
    if !t.can_write {
        return Ok(Err(TaskError::ReadOnly));
    }
    let tx = write_tx(conn)?;
    let Some(row) = card_row(&tx, t.list_id, &t.card)? else { return Ok(Err(TaskError::NotFound)) };
    let (content, mut place) = effective_card(&tx, t.list_id, &t.card, &row)?;
    if place.archived != archived {
        if place.column.is_empty() {
            let b = layout(&tx, t.list_id)?;
            place.column = column_for_status(&b, Held::NeedsAction).unwrap_or_default();
        }
        place.archived = archived;
        queue_place(&tx, t.list_id, &t.card, &place)?;
        if archived {
            let title = content.get("title").and_then(Value::as_str).unwrap_or("").to_string();
            queue_notice(&tx, t.list_id, &Change { card: t.card.clone(), action: "archived".into(), from: None, to: None, title, from_name: None, to_name: None })?;
        }
        render_card(&tx, t.list_id, &t.card)?;
    }
    tx.commit().map_err(sql)?;
    Ok(Ok(t.list_id))
}

// ---------------------------------------------------------------------------
// Assignees and claims
// ---------------------------------------------------------------------------

/// A Matrix user ID as a card's assignee (`@local:server`).
pub fn is_user_id(s: &str) -> bool {
    s.len() <= 255 && s.len() > 3 && s.starts_with('@') && s[1..].contains(':') && !s.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// The assignees a change asks for, as a card holds them: "me" is the
/// user's Matrix ID on the board; Matrix IDs only, each once, at most
/// [`MAX_CARD_ITEMS`].
pub fn clean_assignees(want: &[String], me: &str) -> Result<Vec<String>, TaskError> {
    let mut out: Vec<String> = Vec::new();
    for w in want {
        let w = w.trim();
        let id = if w.eq_ignore_ascii_case("me") { me } else { w };
        if !is_user_id(id) {
            return Err(TaskError::Invalid("Invalid assignees: give Matrix IDs of the board's members (or \"me\")".into()));
        }
        if !out.iter().any(|x| x == id) {
            out.push(id.to_string());
        }
    }
    if out.len() > MAX_CARD_ITEMS {
        return Err(TaskError::Invalid(format!("At most {MAX_CARD_ITEMS} assignees")));
    }
    Ok(out)
}

/// Assignments written on this Rave server lately, by any of its users:
/// (room, card) → the assignees and when (ms). A claim checks them besides
/// the user's own projection, which another user's change on this server
/// reaches only after their homeserver echoed it.
type RecentMap = HashMap<(String, String), (Vec<String>, i64)>;
type Recent = std::sync::Mutex<RecentMap>;
static RECENT: std::sync::OnceLock<Recent> = std::sync::OnceLock::new();
/// One claim at a time on this server: the check and the write are one step.
static CLAIMING: std::sync::Mutex<()> = std::sync::Mutex::new(());
/// How long an assignment written here counts over the projection.
const RECENT_MS: i64 = 5 * 60_000;

fn recent() -> std::sync::MutexGuard<'static, RecentMap> {
    RECENT.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// Hold the server's claim lock (a poisoned lock still serialises).
pub fn claim_lock() -> std::sync::MutexGuard<'static, ()> {
    CLAIMING.lock().unwrap_or_else(|e| e.into_inner())
}

fn note_assignment(room: &str, card: &str, who: &[String]) {
    let now = now_ms();
    let mut r = recent();
    r.retain(|_, (_, at)| now - *at < RECENT_MS);
    r.insert((room.to_string(), card.to_string()), (who.to_vec(), now));
}

/// An assignment written here did not make it (refused, or given back for
/// someone else's): the projection counts again.
fn forget_assignment(conn: &Connection, list_id: i64, card: &str) -> Result<(), String> {
    if let Some(r) = room(conn, list_id)? {
        recent().remove(&(r.room_id, card.to_string()));
    }
    Ok(())
}

/// Who a card is assigned to as the user sees it: their projection, or an
/// assignment made on this server after the event the projection holds.
fn current_assignees(conn: &Connection, room_id: &str, list_id: i64, card: &str) -> Result<Vec<String>, String> {
    let content = visible_content(conn, list_id, card)?;
    let seen = match read_card(&Value::Object(content)) {
        CardRead::Card(f) => f.assignees,
        _ => Vec::new(),
    };
    let held_ts: Option<i64> = conn.query_row("SELECT updated_ts FROM board_cards WHERE list_id = ?1 AND card_id = ?2", params![list_id, card], |r| r.get(0)).optional().map_err(sql)?.flatten();
    let now = now_ms();
    Ok(match recent().get(&(room_id.to_string(), card.to_string())) {
        Some((who, at)) if now - *at < RECENT_MS && held_ts.is_none_or(|t| *at > t) => who.clone(),
        _ => seen,
    })
}

/// Set who a card is assigned to (`want` cleaned by [`clean_assignees`]),
/// in the caller's transaction. A claim (`claim`: the user's Matrix ID)
/// writes only when the card is free, checked here on what the card holds
/// inside the transaction. Returns what was found and the assignees to note
/// once the transaction is committed (`None`: nothing changed).
fn assign_in(conn: &Connection, t: &Target, room_id: &str, want: &[String], claim: Option<&str>) -> Result<(Claim, Option<Vec<String>>), String> {
    let before = visible_content(conn, t.list_id, &t.card)?;
    let was = match read_card(&Value::Object(before.clone())) {
        CardRead::Card(f) => f.assignees,
        // Deleted meanwhile: nothing to assign.
        _ => return Ok((Claim::Already, None)),
    };
    if let Some(me) = claim {
        // The projection, or a claim made on this server it has not seen yet.
        let now = current_assignees(conn, room_id, t.list_id, &t.card)?;
        if now.iter().any(|w| w == me) {
            return Ok((Claim::Already, None));
        }
        if !now.is_empty() {
            return Ok((Claim::Taken(now), None));
        }
    }
    if was == want {
        return Ok((Claim::Already, None));
    }
    let mut p = Map::new();
    p.insert("assignees".into(), if want.is_empty() { Value::Null } else { json!(want) });
    queue_fields(conn, t.list_id, "content", &t.card, p)?;
    let title = before.get("title").and_then(Value::as_str).unwrap_or("").to_string();
    let (action, to_name) = if want.is_empty() { ("unassigned", None) } else { ("assigned", Some(want.join(", "))) };
    queue_notice(conn, t.list_id, &Change { card: t.card.clone(), action: action.into(), from: None, to: None, title, from_name: None, to_name })?;
    render_card(conn, t.list_id, &t.card)?;
    Ok((Claim::Claimed, Some(want.to_vec())))
}

/// Assign a card to members of the board (Matrix IDs, or "me"); none
/// unassigns it.
pub fn assign_card(conn: &Connection, task_id: &str, want: &[String]) -> Result<Result<(), TaskError>, String> {
    let Some(t) = target(conn, task_id)? else { return Ok(Err(TaskError::NotFound)) };
    if !t.can_write {
        return Ok(Err(TaskError::ReadOnly));
    }
    let Some(r) = room(conn, t.list_id)? else { return Ok(Err(TaskError::NotFound)) };
    let want = match clean_assignees(want, &r.user_id) {
        Ok(w) => w,
        Err(e) => return Ok(Err(e)),
    };
    let _one = claim_lock();
    let tx = write_tx(conn)?;
    let (_, changed) = assign_in(&tx, &t, &r.room_id, &want, None)?;
    tx.commit().map_err(sql)?;
    if let Some(who) = changed {
        note_assignment(&r.room_id, &t.card, &who);
    }
    Ok(Ok(()))
}

/// What a claim found.
#[derive(Debug, Clone, PartialEq)]
pub enum Claim {
    /// Assigned to the user now.
    Claimed,
    /// It was assigned to them already.
    Already,
    /// Someone else has it (their Matrix IDs).
    Taken(Vec<String>),
}

/// Claim a card for the user: assigned to them only when it is unassigned
/// (or theirs already). The check and the write are one step on this
/// server ([`claim_lock`], one immediate transaction). What this cannot
/// see is a claim made at the same time through another homeserver: the
/// homeserver takes both, and which one stays is decided by state
/// resolution when they meet. The loser's Rave finds out at the echo when
/// the other claim came first (it gives that one back and reports a
/// conflict, [`claim_settled`]); the MCP tool then reads the card from the
/// user's homeserver before it says "claimed", so a claim that reached
/// that homeserver first shows as taken. A claim still travelling between
/// homeservers can win later: "claimed" is the homeserver's view at the
/// time, not a lock.
pub fn claim_card(conn: &Connection, task_id: &str) -> Result<Result<Claim, TaskError>, String> {
    let Some(t) = target(conn, task_id)? else { return Ok(Err(TaskError::NotFound)) };
    if !t.can_write {
        return Ok(Err(TaskError::ReadOnly));
    }
    let Some(r) = room(conn, t.list_id)? else { return Ok(Err(TaskError::NotFound)) };
    if r.user_id.is_empty() {
        return Ok(Err(TaskError::Unavailable));
    }
    let _one = claim_lock();
    let tx = write_tx(conn)?;
    let (got, changed) = assign_in(&tx, &t, &r.room_id, std::slice::from_ref(&r.user_id), Some(&r.user_id))?;
    tx.commit().map_err(sql)?;
    if let Some(who) = changed {
        note_assignment(&r.room_id, &t.card, &who);
    }
    Ok(Ok(got))
}

/// Where a card is, for reading it from the homeserver: (account, room,
/// card id, the user's Matrix ID). `None`: not a card on a shared board.
pub fn card_ref(conn: &Connection, task_id: &str) -> Result<Option<(String, String, String, String)>, String> {
    let Some(t) = target(conn, task_id)? else { return Ok(None) };
    Ok(room(conn, t.list_id)?.map(|r| (r.account, r.room_id, t.card, r.user_id)))
}

/// Whether a card's content changes have all been confirmed by the
/// homeserver (none left in the outbox), so its assignees are what the
/// room has.
pub fn claim_settled(conn: &Connection, task_id: &str) -> Result<bool, String> {
    let Some(t) = target(conn, task_id)? else { return Ok(true) };
    let n: i64 = conn
        .query_row("SELECT COUNT(*) FROM board_outbox WHERE list_id = ?1 AND card_id = ?2 AND kind = 'content'", params![t.list_id, t.card], |r| r.get(0))
        .map_err(sql)?;
    Ok(n == 0)
}

/// The root of a card's comment thread as the card shows it now (its
/// `thread` key, the user's change not yet confirmed included; see
/// [`super::comments`]).
pub fn card_thread(conn: &Connection, list_id: i64, card: &str) -> Result<Option<String>, String> {
    Ok(visible_content(conn, list_id, card)?.get("thread").and_then(Value::as_str).filter(|t| t.starts_with('$') && t.len() <= 255).map(str::to_string))
}

/// Put the root of a card's comments into the card (`thread`) when it has
/// none and the user may change cards; `false`: left as it is.
pub fn set_card_thread(conn: &Connection, list_id: i64, card: &str, root: &str) -> Result<bool, String> {
    let tx = write_tx(conn)?;
    let writable: bool = tx.query_row("SELECT can_write FROM task_lists WHERE id = ?1", [list_id], |r| r.get::<_, i64>(0)).optional().map_err(sql)?.unwrap_or(0) != 0;
    let content = visible_content(&tx, list_id, card)?;
    if !writable || content.get("thread").is_some() || !matches!(read_card(&Value::Object(content)), CardRead::Card(_)) {
        return Ok(false);
    }
    let mut patch = Map::new();
    patch.insert("thread".into(), Value::String(root.to_string()));
    queue_fields(&tx, list_id, "content", card, patch)?;
    tx.commit().map_err(sql)?;
    Ok(true)
}

/// Whether the user may change the board itself (columns, settings).
fn can_manage(conn: &Connection, list_id: i64) -> Result<Option<bool>, String> {
    Ok(room(conn, list_id)?.map(|r| r.levels.me >= r.levels.manage))
}

/// Change board fields (columns, title, notices): only managers.
pub fn set_board_fields(conn: &Connection, list_id: i64, patch: Map<String, Value>) -> Result<Result<(), TaskError>, String> {
    match can_manage(conn, list_id)? {
        None => return Ok(Err(TaskError::NotFound)),
        Some(false) => return Ok(Err(TaskError::ReadOnly)),
        Some(true) => {}
    }
    let after = apply_patch(&effective_board(conn, list_id)?, &patch);
    if serde_json::to_string(&after).map_or(true, |s| s.len() > board::MAX_LAYOUT_BYTES) {
        return Ok(Err(TaskError::Limit));
    }
    let tx = write_tx(conn)?;
    queue_fields(&tx, list_id, "board", "", patch)?;
    render_board(&tx, list_id, false)?;
    tx.commit().map_err(sql)?;
    Ok(Ok(()))
}

/// A board's columns as the layout editor saves them.
pub fn set_layout(conn: &Connection, list_id: i64, layout: &Board) -> Result<Result<(), TaskError>, String> {
    let mut p = Map::new();
    p.insert("columns".into(), serde_json::to_value(&layout.columns).map_err(|e| e.to_string())?);
    p.insert("format".into(), json!(board::FORMAT));
    set_board_fields(conn, list_id, p)
}

// ---------------------------------------------------------------------------
// What the writer sends
// ---------------------------------------------------------------------------

/// One thing to send to a board's room.
#[derive(Debug, Clone, PartialEq)]
pub enum Job {
    /// A state event; `entries` are confirmed by its echo.
    /// `base`: the content it was made on (the held one), kept to merge
    /// with a change that turns out to have come in between.
    /// `taken`: the entry as it was when this job was made, handed back to
    /// [`state_sent`] (a change joined to it meanwhile did not go out).
    State { entry: i64, event_type: &'static str, state_key: String, content: Value, sent_on: Option<String>, base: Value, taken: Taken },
    /// A notice (`m.room.message`) for the changes of `entries`.
    Notice { entries: Vec<i64>, content: Value },
}

/// An outbox entry's change as a job took it (its `patch_json` and
/// `exact_json`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Taken {
    pub patch: String,
    pub exact: Option<String>,
    pub base_event: Option<String>,
}

/// What can go out of a board's outbox now. A card or the board with a
/// change still waiting for its echo sends nothing more until it comes; a
/// change that clashes with one that came in between is dropped (and
/// reported in `conflicts`).
pub fn due_jobs(conn: &Connection, list_id: i64, now: i64) -> Result<(Vec<Job>, Vec<String>), String> {
    let mut jobs = Vec::new();
    let mut conflicts = Vec::new();
    type Row = (i64, String, String, Option<String>, Option<String>, String, Option<String>, i64);
    let rows: Vec<Row> = {
        let mut st = conn
            .prepare(
                "SELECT o.id, o.kind, o.card_id, o.base_event, o.base_json, o.patch_json, o.exact_json, o.retried FROM board_outbox o
                 WHERE o.list_id = ?1 AND o.kind != 'notice' AND o.sent_event IS NULL AND o.next_at <= ?2
                   AND NOT EXISTS (SELECT 1 FROM board_outbox f WHERE f.list_id = o.list_id AND f.kind = o.kind AND f.card_id = o.card_id
                                   AND f.sent_event IS NOT NULL)
                   AND o.id = (SELECT MIN(x.id) FROM board_outbox x WHERE x.list_id = o.list_id AND x.kind = o.kind AND x.card_id = o.card_id
                               AND x.sent_event IS NULL)
                 ORDER BY o.id LIMIT ?3",
            )
            .map_err(sql)?;
        st.query_map(params![list_id, now, SEND_BATCH], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?)))
            .map_err(sql)?
            .collect::<Result<_, _>>()
            .map_err(sql)?
    };
    for (id, kind, card, base_event, base_json, patch, exact, retried) in rows {
        let taken = Taken { patch: patch.clone(), exact: exact.clone(), base_event: base_event.clone() };
        let (ek, key) = match kind.as_str() {
            "board" => (BOARD_EVENT, String::new()),
            "content" => (CARD_EVENT, card.clone()),
            _ => (PLACE_EVENT, card.clone()),
        };
        let (held, cur) = held_of(conn, list_id, ek, &key)?;
        let cur = cur.clone();
        let patch: Map<String, Value> = serde_json::from_str(&patch).unwrap_or_default();
        let content = match exact.and_then(|e| serde_json::from_str::<Map<String, Value>>(&e).ok()) {
            Some(e) if retried == 0 => e,
            Some(e) => {
                // Sent again on top of the user's own echo: not when yet
                // another change came since (theirs wins).
                if held != base_event {
                    conn.execute("DELETE FROM board_outbox WHERE id = ?1", [id]).map_err(sql)?;
                    continue;
                }
                e
            }
            None if kind == "place" => patch,
            None => {
                let base: Map<String, Value> = base_json.and_then(|b| serde_json::from_str(&b).ok()).unwrap_or_default();
                if held != base_event && clashes(&base, &cur, &patch) {
                    conn.execute("DELETE FROM board_outbox WHERE id = ?1", [id]).map_err(sql)?;
                    forget_assignment(conn, list_id, &card)?;
                    conflicts.push(card.clone());
                    continue;
                }
                apply_patch(&cur, &patch)
            }
        };
        jobs.push(Job::State { entry: id, event_type: ek, state_key: key, content: Value::Object(content), sent_on: held, base: Value::Object(cur), taken });
    }
    if !conflicts.is_empty() {
        let mut seen = HashSet::new();
        for c in &conflicts {
            if seen.insert(c.clone()) {
                render_card(conn, list_id, c)?;
            }
        }
    }
    // Notices: all waiting go together once the first is due.
    let first: Option<i64> = conn.query_row("SELECT MIN(next_at) FROM board_outbox WHERE list_id = ?1 AND kind = 'notice'", [list_id], |r| r.get(0)).map_err(sql)?;
    if first.is_some_and(|f| f <= now) {
        let rows: Vec<(i64, String)> = {
            let mut st = conn.prepare("SELECT id, patch_json FROM board_outbox WHERE list_id = ?1 AND kind = 'notice' ORDER BY id").map_err(sql)?;
            st.query_map([list_id], |r| Ok((r.get(0)?, r.get(1)?))).map_err(sql)?.collect::<Result<_, _>>().map_err(sql)?
        };
        let changes: Vec<Change> = rows.iter().filter_map(|(_, p)| serde_json::from_str(p).ok()).collect();
        let entries = rows.iter().map(|(id, _)| *id).collect();
        match notice_content(&changes) {
            Some(content) => jobs.push(Job::Notice { entries, content }),
            None => notice_sent(conn, list_id, &entries, now)?,
        }
    }
    Ok((jobs, conflicts))
}

/// A state change went out: waiting for its echo (`base`: what it was made
/// on, `taken`: the entry as the job took it, [`Job::State`]).
///
/// The entry stays unsent while the event travels, so a change made then
/// (an assignment right after a card is made, a quick edit, a move) was
/// joined to it without going out: the entry is put back to what was sent,
/// and the rest becomes a change of its own on top of the sent event (it
/// goes out after the echo). An echo that came before this (sync is quicker than the
/// homeserver's answer at times) has confirmed the entry already.
pub fn state_sent(conn: &Connection, entry: i64, event_id: &str, sent_on: Option<&str>, base: &Value, taken: &Taken, now: i64) -> Result<(), String> {
    type Row = (i64, String, String, String, Option<String>, Option<String>);
    let row: Option<Row> = conn
        .query_row("SELECT list_id, kind, card_id, patch_json, exact_json, base_event FROM board_outbox WHERE id = ?1", [entry], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
        })
        .optional()
        .map_err(sql)?;
    // Gone meanwhile (the card deleted): nothing waits for this echo.
    let Some((list_id, kind, card, patch_now, exact_now, base_now)) = row else { return Ok(()) };
    let changed = patch_now != taken.patch || exact_now != taken.exact || base_now != taken.base_event;
    if changed && kind == "place" {
        // Moved again: the new place follows the one sent.
        conn.execute("UPDATE board_outbox SET patch_json = ?2, exact_json = ?3, base_event = ?4 WHERE id = ?1", params![entry, taken.patch, taken.exact, taken.base_event])
            .map_err(sql)?;
        let p: Value = serde_json::from_str(&patch_now).unwrap_or(Value::Null);
        queue(conn, (list_id, &card, &kind), (base_now, None), &p, None, now)?;
    } else if changed {
        let parse = |s: &str| serde_json::from_str::<Map<String, Value>>(s).unwrap_or_default();
        let base_map = base.as_object().cloned().unwrap_or_default();
        let sent = match &taken.exact {
            Some(e) => parse(e),
            None => apply_patch(&base_map, &parse(&taken.patch)),
        };
        let want = match &exact_now {
            Some(e) => parse(e),
            None => apply_patch(&sent, &parse(&patch_now)),
        };
        let mut rest = Map::new();
        for (k, v) in &want {
            if sent.get(k) != Some(v) {
                rest.insert(k.clone(), v.clone());
            }
        }
        for k in sent.keys() {
            if !want.contains_key(k) {
                rest.insert(k.clone(), Value::Null);
            }
        }
        conn.execute("UPDATE board_outbox SET patch_json = ?2, exact_json = ?3 WHERE id = ?1", params![entry, taken.patch, taken.exact]).map_err(sql)?;
        if !rest.is_empty() {
            queue(conn, (list_id, &card, &kind), (Some(event_id.to_string()), Some(Value::Object(sent).to_string())), &Value::Object(rest), None, now)?;
        }
    }
    let ek = match kind.as_str() {
        "board" => BOARD_EVENT,
        "content" => CARD_EVENT,
        _ => PLACE_EVENT,
    };
    let key = if kind == "board" { "" } else { card.as_str() };
    if held_of(conn, list_id, ek, key)?.0.as_deref() == Some(event_id) {
        conn.execute("DELETE FROM board_outbox WHERE id = ?1", [entry]).map_err(sql)?;
        return Ok(());
    }
    conn.execute(
        "UPDATE board_outbox SET sent_event = ?2, sent_on = ?3, sent_at = ?4, base_json = ?5, attempts = attempts + 1 WHERE id = ?1",
        params![entry, event_id, sent_on, now, base.to_string()],
    )
    .map_err(sql)?;
    Ok(())
}

pub fn notice_sent(conn: &Connection, list_id: i64, entries: &[i64], now: i64) -> Result<(), String> {
    for e in entries {
        conn.execute("DELETE FROM board_outbox WHERE id = ?1", [e]).map_err(sql)?;
    }
    conn.execute("UPDATE board_rooms SET notice_at = ?2 WHERE list_id = ?1", params![list_id, now]).map_err(sql)?;
    Ok(())
}

/// Sending failed. `retry_at`: try again then (network, rate limit), unless
/// the change is older than [`GIVE_UP_MS`]; `None`: refused for good (no
/// permission): dropped, and the card drawn as the room has it.
pub fn send_failed(conn: &Connection, list_id: i64, entries: &[i64], retry_at: Option<i64>, now: i64) -> Result<(), String> {
    let mut cards = HashSet::new();
    for e in entries {
        let row: Option<(String, String, i64)> =
            conn.query_row("SELECT kind, card_id, created_at FROM board_outbox WHERE id = ?1", [e], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional().map_err(sql)?;
        let Some((kind, card, created)) = row else { continue };
        match retry_at {
            Some(at) if now - created < GIVE_UP_MS => {
                conn.execute("UPDATE board_outbox SET attempts = attempts + 1, next_at = ?2 WHERE id = ?1", params![e, at]).map_err(sql)?;
            }
            _ => {
                conn.execute("DELETE FROM board_outbox WHERE id = ?1", [e]).map_err(sql)?;
                if kind != "notice" {
                    cards.insert((kind, card));
                }
            }
        }
    }
    for (kind, card) in cards {
        if kind == "content" {
            // Refused: an assignment in it was never made.
            forget_assignment(conn, list_id, &card)?;
        }
        if kind == "board" {
            render_board(conn, list_id, false)?;
        } else {
            render_card(conn, list_id, &card)?;
        }
    }
    Ok(())
}

/// Rate limited or unreachable: nothing more of the board's goes out before
/// `at` (a shared list's cards wait their turn instead of each trying).
pub fn hold_back(conn: &Connection, list_id: i64, at: i64) -> Result<(), String> {
    conn.execute("UPDATE board_outbox SET next_at = MAX(next_at, ?2) WHERE list_id = ?1 AND sent_event IS NULL AND kind != 'notice'", params![list_id, at]).map_err(sql)?;
    Ok(())
}

/// When the writer should look at a board next (the earliest waiting
/// change), and whether a sent change has waited too long for its echo.
pub fn next_due(conn: &Connection, list_id: i64, now: i64) -> Result<(Option<i64>, bool), String> {
    let next: Option<i64> = conn.query_row("SELECT MIN(next_at) FROM board_outbox WHERE list_id = ?1 AND sent_event IS NULL", [list_id], |r| r.get(0)).map_err(sql)?;
    let stale: i64 = conn
        .query_row("SELECT COUNT(*) FROM board_outbox WHERE list_id = ?1 AND sent_event IS NOT NULL AND sent_at < ?2", params![list_id, now - ECHO_WAIT_MS], |r| r.get(0))
        .map_err(sql)?;
    Ok((next, stale > 0))
}

// ---------------------------------------------------------------------------
// Notices
// ---------------------------------------------------------------------------

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn quoted(title: &str) -> String {
    let t = crate::calendar::ics::clip_chars(title.trim(), 120);
    if t.is_empty() { "a card".to_string() } else { format!("\u{201c}{t}\u{201d}") }
}

/// One change in words (plain, HTML).
fn line(c: &Change) -> (String, String) {
    let t = crate::calendar::ics::clip_chars(c.title.trim(), 120);
    let (plain_t, html_t) = (quoted(&t), if t.is_empty() { "a card".to_string() } else { format!("<b>{}</b>", html_escape(&t)) });
    let to = c.to_name.clone().unwrap_or_default();
    let from = c.from_name.clone().unwrap_or_default();
    let (p, h) = match c.action.as_str() {
        "created" if !to.is_empty() => (format!("added {plain_t} to {to}"), format!("added {html_t} to {}", html_escape(&to))),
        "created" => (format!("added {plain_t}"), format!("added {html_t}")),
        "moved" if !from.is_empty() => (format!("moved {plain_t} from {from} to {to}"), format!("moved {html_t} from {} to {}", html_escape(&from), html_escape(&to))),
        "moved" => (format!("moved {plain_t} to {to}"), format!("moved {html_t} to {}", html_escape(&to))),
        "done" => (format!("finished {plain_t}"), format!("finished {html_t}")),
        "deleted" => (format!("deleted {plain_t}"), format!("deleted {html_t}")),
        "archived" => (format!("archived {plain_t}"), format!("archived {html_t}")),
        "assigned" if !to.is_empty() => (format!("assigned {plain_t} to {to}"), format!("assigned {html_t} to {}", html_escape(&to))),
        "assigned" | "unassigned" => (format!("unassigned {plain_t}"), format!("unassigned {html_t}")),
        _ => (format!("edited {plain_t}"), format!("edited {html_t}")),
    };
    (p, h)
}

/// The notice for a group of changes (one card's several changes count
/// once, by its last), or `None` when none is left to tell.
pub fn notice_content(changes: &[Change]) -> Option<Value> {
    // Per card: the last change, except that a card made and changed in
    // the same group is told as made (or deleted, when it went again).
    let mut order: Vec<String> = Vec::new();
    let mut last: HashMap<String, Change> = HashMap::new();
    for c in changes {
        match last.get_mut(&c.card) {
            Some(prev) if prev.action == "created" && c.action != "deleted" => {
                prev.title = c.title.clone();
                if c.to_name.is_some() && (c.action == "moved" || c.action == "done") {
                    prev.to = c.to.clone();
                    prev.to_name = c.to_name.clone();
                }
            }
            Some(prev) if prev.action == "created" => {
                last.remove(&c.card);
                order.retain(|x| x != &c.card);
            }
            Some(prev) => {
                let from = (prev.action == "moved" || prev.action == "done").then(|| (prev.from.clone(), prev.from_name.clone()));
                *prev = c.clone();
                if let (Some((f, fname)), true) = (from, c.action == "moved" || c.action == "done") {
                    prev.from = f;
                    prev.from_name = fname;
                }
            }
            None => {
                order.push(c.card.clone());
                last.insert(c.card.clone(), c.clone());
            }
        }
    }
    let list: Vec<&Change> = order.iter().filter_map(|id| last.get(id)).filter(|c| c.action != "moved" || c.from != c.to).collect();
    if list.is_empty() {
        return None;
    }
    let lines: Vec<(String, String)> = list.iter().map(|c| line(c)).collect();
    let (body, html) = if lines.len() == 1 {
        let (p, h) = &lines[0];
        (upper_first(p), upper_first(h))
    } else {
        let plain = lines.iter().map(|(p, _)| format!("- {}", upper_first(p))).collect::<Vec<_>>().join("\n");
        let html = lines.iter().map(|(_, h)| format!("<li>{}</li>", upper_first(h))).collect::<String>();
        (format!("{} changes on the board:\n{plain}", lines.len()), format!("{} changes on the board:<ul>{html}</ul>", lines.len()))
    };
    let structured: Vec<Value> = list
        .iter()
        .map(|c| {
            let mut v = json!({ "card": c.card, "action": c.action });
            if let Some(f) = &c.from {
                v["from"] = json!(f);
            }
            if let Some(t) = &c.to {
                v["to"] = json!(t);
            }
            if c.action == "assigned" {
                v["assignees"] = json!(c.to_name.as_deref().unwrap_or("").split(", ").filter(|a| !a.is_empty()).collect::<Vec<_>>());
            }
            v
        })
        .collect();
    Some(json!({
        "msgtype": "m.notice",
        "body": body,
        "format": "org.matrix.custom.html",
        "formatted_body": html,
        CHANGE_KEY: structured,
    }))
}

fn upper_first(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

// ---------------------------------------------------------------------------
// Sharing a list
// ---------------------------------------------------------------------------

/// The base event of a shared list's card content in the outbox (a new card
/// has none), so how far the sharing has come can be told.
const SHARE_MARK: &str = "share";

/// A task of a list being shared, as its card.
#[derive(Debug, Clone, PartialEq)]
pub struct ShareCard {
    pub task_id: String,
    pub content: Map<String, Value>,
    pub column: String,
    pub order: String,
    pub archived: bool,
}

/// Why a list is not shared.
#[derive(Debug, Clone, PartialEq)]
pub enum ShareRefused {
    NotFound,
    /// A shared board already, or a list the user cannot change.
    NotShareable,
    /// At [`MAX_SHARED_BOARDS`].
    Boards,
    /// More cards than a board holds (how many there would be).
    TooMany(usize),
    /// Tasks over a card's limits: how many, and the first one's title.
    TooLong(usize, String),
}

fn created_ms(created_at: Option<&str>) -> Option<i64> {
    created_at.and_then(|c| chrono::DateTime::parse_from_rfc3339(c).ok()).map(|d| d.timestamp_millis()).filter(|t| *t > 0)
}

/// What sharing list `list_id` takes along: every open task, and the done
/// ones when `include_done` (archived, in the done column), as cards in the
/// columns and order the list's board shows (its own columns, or the default
/// ones), with fresh order keys. `user` is the Matrix ID the cards are made
/// by. Refused up front when the list is over a shared board's limits.
pub fn share_plan(conn: &Connection, list_id: i64, include_done: bool, user: &str) -> Result<Result<(Board, Vec<ShareCard>), ShareRefused>, String> {
    let Some(l) = store::list_target(conn, list_id)? else { return Ok(Err(ShareRefused::NotFound)) };
    if l.kind == "matrix" || !l.can_write {
        return Ok(Err(ShareRefused::NotShareable));
    }
    let google = l.kind == "google";
    let layout = Board::read(board::stored_layout(conn, list_id)?.flatten().as_deref());
    let facts = board::facts(conn, list_id, google)?;
    let mut cols = board::arrange(&layout, &facts, google);
    // A done task on a board without a done column: archived in the column
    // done ones would go to, else the first.
    let placed: HashSet<usize> = cols.iter().flatten().copied().collect();
    let fallback = layout.column_for(Held::Completed, None, google).unwrap_or(0);
    for i in (0..facts.len()).filter(|i| !placed.contains(i)) {
        cols[fallback].push(i);
    }
    let mut st = conn.prepare("SELECT title, notes, due, due_all_day, due_zone, priority, created_at, assignees FROM tasks WHERE id = ?1").map_err(sql)?;
    let marks = super::marks::Marks::of(&layout);
    let graph = super::links::Graph::load(conn, list_id)?;
    let mut cards = Vec::new();
    let (mut too_long, mut first_long) = (0usize, None::<String>);
    for (ci, col) in cols.iter().enumerate() {
        let taken: Vec<&board::Fact> = col.iter().map(|&i| &facts[i]).filter(|f| include_done || f.held != Held::Completed).collect();
        let keys = order::keys_between(None, None, taken.len()).unwrap_or_default();
        for (n, f) in taken.into_iter().enumerate() {
            type Row = (String, String, Option<String>, bool, Option<String>, i64, Option<String>, String);
            let (title, notes, due, all_day, zone, priority, created, assignees): Row =
                st.query_row([&f.id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get::<_, i64>(3)? != 0, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?))).map_err(sql)?;
            // A due date a card cannot carry is left off rather than refused.
            let due = due.map(|value| DueInput { value, all_day, zone }).filter(|d| read_due(&due_json(d)).is_some());
            let mut c = content_patch(&Patch { title: Some(title.clone()), notes: Some(notes), due: Some(due), priority: Some(priority.clamp(0, 9)), ..Patch::default() });
            c.retain(|_, v| !v.is_null());
            if !user.is_empty() {
                c.insert("created_by".into(), Value::String(user.to_string()));
            }
            if let Some(t) = created_ms(created.as_deref()) {
                c.insert("created_ts".into(), json!(t));
            }
            // A task assigned to the user: their card on the board.
            if !user.is_empty() && store::read_assignees(&assignees).iter().any(|a| a == store::ME) {
                c.insert("assignees".into(), json!([user]));
            }
            // Its number, labels and milestone go along (the board takes the
            // list's labels and milestones).
            let (number, labels, milestone): (Option<i64>, String, Option<String>) =
                conn.query_row("SELECT number, labels, milestone FROM tasks WHERE id = ?1", [&f.id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(sql)?;
            if let Some(n) = number.filter(|n| (1..=super::marks::MAX_NUMBER).contains(n)) {
                c.insert("number".into(), json!(n));
            }
            let labels: Vec<String> = store::read_assignees(&labels).into_iter().filter(|l| marks.label(l).is_some()).take(super::marks::MAX_CARD_LABELS).collect();
            if !labels.is_empty() {
                c.insert("labels".into(), json!(labels));
            }
            if let Some(m) = milestone.filter(|m| marks.milestone(m).is_some()) {
                c.insert("milestone".into(), json!(m));
            }
            // Links to other cards, by their numbers (`super::links`).
            let links = super::links::card_json(&super::links::as_card_links(&graph, &f.id));
            if !links.is_null() {
                c.insert("links".into(), links);
            }
            if !matches!(read_card(&Value::Object(c.clone())), CardRead::Card(_)) {
                too_long += 1;
                first_long.get_or_insert(title);
                continue;
            }
            let archived = f.archived || f.held == Held::Completed;
            cards.push(ShareCard { task_id: f.id.clone(), content: c, column: layout.columns[ci].id.clone(), order: keys.get(n).cloned().unwrap_or_default(), archived });
        }
    }
    if cards.len() + too_long > MAX_LIVE_CARDS as usize {
        return Ok(Err(ShareRefused::TooMany(cards.len() + too_long)));
    }
    if too_long > 0 {
        return Ok(Err(ShareRefused::TooLong(too_long, first_long.unwrap_or_default())));
    }
    Ok(Ok((layout, cards)))
}

/// What sharing a list of Rave's own would lose, as its tasks become cards
/// (the tasks themselves stay, the same ids, reminders and mail links).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ShareLoss {
    /// Subtasks whose link to their parent goes (a card has no parent):
    /// the subtask, its parent or both become cards.
    pub subtasks: usize,
    /// Repeating tasks: a card happens once.
    pub repeating: usize,
    /// Due dates a card cannot carry, left off.
    pub due: usize,
}

impl ShareLoss {
    pub fn is_empty(&self) -> bool {
        *self == ShareLoss::default()
    }

    /// As the share route's detail: `subtasks:2,repeating:1` (what is lost only).
    pub fn detail(&self) -> String {
        [("subtasks", self.subtasks), ("repeating", self.repeating), ("due", self.due)].iter().filter(|(_, n)| *n > 0).map(|(k, n)| format!("{k}:{n}")).collect::<Vec<_>>().join(",")
    }
}

/// What sharing list `list_id` with `cards` (from [`share_plan`]) loses.
/// Nothing for a CalDAV or Google list: it is copied and stays as it is.
pub fn share_loss(conn: &Connection, list_id: i64, cards: &[ShareCard]) -> Result<ShareLoss, String> {
    if store::list_kind(conn, list_id)?.as_deref() != Some("local") {
        return Ok(ShareLoss::default());
    }
    let shared: HashMap<&str, &ShareCard> = cards.iter().map(|c| (c.task_id.as_str(), c)).collect();
    type Row = (String, String, Option<String>, String, Option<String>);
    let rows: Vec<Row> = {
        let mut st = conn.prepare("SELECT id, uid, parent_uid, raw, due FROM tasks WHERE list_id = ?1").map_err(sql)?;
        st.query_map([list_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).map_err(sql)?.collect::<Result<_, _>>().map_err(sql)?
    };
    let by_uid: HashMap<&str, &str> = rows.iter().map(|(id, uid, ..)| (uid.as_str(), id.as_str())).collect();
    let mut loss = ShareLoss::default();
    for (id, _, parent, raw, due) in &rows {
        let card = shared.get(id.as_str());
        if let Some(p) = parent.as_deref().and_then(|p| by_uid.get(p)).filter(|p| *p != id)
            && (card.is_some() || shared.contains_key(p))
        {
            loss.subtasks += 1;
        }
        let Some(card) = card else { continue };
        if vtodo::repeats(raw) {
            loss.repeating += 1;
        }
        if due.is_some() && !card.content.contains_key("due") {
            loss.due += 1;
        }
    }
    Ok(loss)
}

/// A list's tasks whose parent is no longer in it (sharing took it): the
/// link goes, so none points at a task that is not there.
fn drop_orphan_links(conn: &Connection, list_id: i64) -> Result<(), String> {
    let orphans: Vec<String> = {
        let mut st = conn
            .prepare(
                "SELECT t.id FROM tasks t WHERE t.list_id = ?1 AND t.parent_uid IS NOT NULL
                   AND NOT EXISTS (SELECT 1 FROM tasks p WHERE p.list_id = t.list_id AND p.uid = t.parent_uid)",
            )
            .map_err(sql)?;
        st.query_map([list_id], |r| r.get(0)).map_err(sql)?.collect::<Result<_, _>>().map_err(sql)?
    };
    let zone = vtodo::zone_or_utc(crate::db::calendar::saved_time_zone(conn).as_deref());
    for id in orphans {
        let Some(s) = store::stored(conn, &id)? else { continue };
        let Ok(raw) = vtodo::apply(&s.raw, &Patch { parent_uid: Some(None), ..Patch::default() }, chrono::Utc::now()) else { continue };
        let Some(todo) = vtodo::parse(&raw, zone) else { continue };
        store::put_task(conn, &id, list_id, &store::RemoteRef::default(), &raw, &todo, "")?;
    }
    Ok(())
}

/// Share list `list_id` as the board of the room just made (`board`: the
/// board event it was made with). A list of Rave's own becomes the board,
/// the same list with the same tasks (their reminders and mail links stay
/// the user's); done tasks left out move to a list of Rave's own,
/// "<name> (done)". A CalDAV or Google list is copied: a new board list with
/// new tasks, the list itself unchanged. The cards go out through the
/// outbox (no change notices: the room is new). Returns the board's list.
pub fn share_list(conn: &Connection, list_id: i64, include_done: bool, room: (&str, &str, &str), name: &str, board: &Value) -> Result<Result<i64, ShareRefused>, String> {
    let (account, room_id, user) = room;
    // The same tasks on a board now (or a copy of them): no task events.
    let _quiet = super::hooks::acting(super::hooks::Actor::Quiet);
    let (_, cards) = match share_plan(conn, list_id, include_done, user)? {
        Ok(p) => p,
        Err(e) => return Ok(Err(e)),
    };
    let kind = store::list_kind(conn, list_id)?.unwrap_or_default();
    let tx = write_tx(conn)?;
    let target = if kind == "local" {
        // The worker may have found the new room first and made a list of
        // its own for it: this one is the board.
        if let Some(other) = list_for_room(&tx, account, room_id)?.filter(|o| *o != list_id) {
            tx.execute("DELETE FROM task_lists WHERE id = ?1", [other]).map_err(sql)?;
        }
        if count(&tx)? >= MAX_SHARED_BOARDS {
            return Ok(Err(ShareRefused::Boards));
        }
        let (old_name, color): (String, String) = tx.query_row("SELECT name, color FROM task_lists WHERE id = ?1", [list_id], |r| Ok((r.get(0)?, r.get(1)?))).map_err(sql)?;
        let pos: i64 = tx.query_row("SELECT COALESCE(MAX(position), 0) + 1 FROM task_lists WHERE kind = 'matrix'", [], |r| r.get(0)).map_err(sql)?;
        tx.execute(
            "UPDATE task_lists SET kind = 'matrix', source_id = NULL, remote_id = ?2, name = ?3, position = ?4, view_mode = 'board', can_write = 0, detached = 0,
                 sync_token = NULL, ctag = NULL WHERE id = ?1",
            params![list_id, room_id, name, pos],
        )
        .map_err(sql)?;
        tx.execute("INSERT INTO board_rooms (list_id, account, room_id, user_id) VALUES (?1, ?2, ?3, ?4)", params![list_id, account, room_id, user]).map_err(sql)?;
        let shared: HashSet<&str> = cards.iter().map(|c| c.task_id.as_str()).collect();
        let left: Vec<String> = {
            let mut st = tx.prepare("SELECT id FROM tasks WHERE list_id = ?1").map_err(sql)?;
            st.query_map([list_id], |r| r.get::<_, String>(0)).map_err(sql)?.collect::<Result<Vec<_>, _>>().map_err(sql)?.into_iter().filter(|t| !shared.contains(t.as_str())).collect()
        };
        if !left.is_empty() {
            // Room for it: the shared list is no longer one of Rave's own.
            let done_name = crate::calendar::ics::clip_chars(&format!("{old_name} (done)"), store::MAX_LIST_NAME_CHARS);
            let Some(into) = store::create_local_list(&tx, &done_name, &color)? else { return Err("no room for the done tasks".to_string()) };
            for t in &left {
                tx.execute("UPDATE tasks SET list_id = ?2 WHERE id = ?1", params![t, into]).map_err(sql)?;
            }
            // A subtask left behind whose parent became a card: on its own now.
            drop_orphan_links(&tx, into)?;
        }
        list_id
    } else if let Some(id) = list_for_room(&tx, account, room_id)? {
        id
    } else if count(&tx)? >= MAX_SHARED_BOARDS {
        return Ok(Err(ShareRefused::Boards));
    } else {
        insert_list(&tx, account, room_id, user, name)?
    };
    tx.execute("UPDATE board_rooms SET board_json = ?2 WHERE list_id = ?1 AND board_event IS NULL", params![target, board.to_string()]).map_err(sql)?;
    let now = now_ms();
    for c in &cards {
        let card = loop {
            let id = new_card_id();
            let taken: bool = tx.query_row("SELECT COUNT(*) FROM board_cards WHERE list_id = ?1 AND card_id = ?2", params![target, id], |x| x.get::<_, i64>(0)).map_err(sql)? > 0;
            if !taken {
                break id;
            }
        };
        let task = (kind == "local").then_some(c.task_id.as_str());
        tx.execute("INSERT INTO board_cards (list_id, card_id, task_id, updated_ts) VALUES (?1, ?2, ?3, ?4)", params![target, card, task, now]).map_err(sql)?;
        queue(&tx, (target, &card, "content"), (Some(SHARE_MARK.to_string()), Some("{}".into())), &Value::Object(Map::new()), Some(&Value::Object(c.content.clone())), now)?;
        queue_place(&tx, target, &card, &Place { column: c.column.clone(), order: c.order.clone(), archived: c.archived, extra: Map::new() })?;
    }
    render_board(&tx, target, true)?;
    tx.commit().map_err(sql)?;
    Ok(Ok(target))
}

/// How far sharing a list as this board has come, while its cards are
/// still going out.
fn share_progress(conn: &Connection, list_id: i64) -> Result<Option<ShareProgress>, String> {
    let waiting: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM board_outbox WHERE list_id = ?1 AND kind = 'content' AND base_event = ?2 AND sent_event IS NULL",
            params![list_id, SHARE_MARK],
            |r| r.get(0),
        )
        .map_err(sql)?;
    if waiting == 0 {
        return Ok(None);
    }
    let total: i64 = conn.query_row("SELECT COUNT(*) FROM board_cards WHERE list_id = ?1", [list_id], |r| r.get(0)).map_err(sql)?;
    Ok(Some(ShareProgress { sent: (total - waiting).max(0), total: total.max(waiting) }))
}

// ---------------------------------------------------------------------------
// Leaving
// ---------------------------------------------------------------------------

/// The user left the board (or was removed, or the room went): its cards
/// carry on as a list of Rave's own with the same board layout; the shared
/// list goes. Returns the new list's id (`None`: there was nothing to keep,
/// or no room to keep it).
pub fn detach(conn: &Connection, list_id: i64) -> Result<Option<i64>, String> {
    let Some(r) = room(conn, list_id)? else { return Ok(None) };
    let (board_json, view): (Option<String>, String) = conn.query_row("SELECT board, view_mode FROM task_lists WHERE id = ?1", [list_id], |x| Ok((x.get(0)?, x.get(1)?))).map_err(sql)?;
    let tx = write_tx(conn)?;
    let kept = match store::detach_list(&tx, list_id, &r.user_id)? {
        store::Detach::Into(id) => {
            // The layout without the shared board's settings.
            let layout = Board::read(board_json.as_deref());
            // Labels and milestones stay with the cards (`super::marks`).
            let extra: Map<String, Value> = layout.extra.iter().filter(|(k, _)| matches!(k.as_str(), "labels" | "milestones")).map(|(k, v)| (k.clone(), v.clone())).collect();
            let plain = Board { format: board::FORMAT, columns: layout.columns, extra };
            let json = serde_json::to_string(&plain).map_err(|e| e.to_string())?;
            tx.execute("UPDATE task_lists SET board = COALESCE(board, ?2), view_mode = ?3 WHERE id = ?1", params![id, json, view]).map_err(sql)?;
            // A list of Rave's own knows only the user: their cards stay theirs.
            tx.execute(
                "UPDATE tasks SET assignees = CASE WHEN EXISTS (SELECT 1 FROM json_each(tasks.assignees) WHERE value IN (?2, ?3)) THEN ?4 ELSE '[]' END
                 WHERE list_id = ?1 AND assignees != '[]'",
                params![id, r.user_id, store::ME, json!([store::ME]).to_string()],
            )
            .map_err(sql)?;
            super::marks::keep_from_board(&tx, id)?;
            Some(id)
        }
        _ => None,
    };
    tx.execute("DELETE FROM task_lists WHERE id = ?1", [list_id]).map_err(sql)?;
    tx.commit().map_err(sql)?;
    Ok(kept)
}

/// The shared boards' rooms to subscribe to and look after, by account.
pub fn room_ids(conn: &Connection, account: &str) -> Result<Vec<(i64, String)>, String> {
    let mut st = conn.prepare("SELECT list_id, room_id FROM board_rooms WHERE account = ?1").map_err(sql)?;
    st.query_map([account], |r| Ok((r.get(0)?, r.get(1)?))).map_err(sql)?.collect::<Result<_, _>>().map_err(sql)
}

/// Task ids with changes not confirmed yet (the board's clock).
pub fn pending_tasks(conn: &Connection, list_id: i64) -> Result<HashSet<String>, String> {
    let mut st = conn
        .prepare(
            "SELECT DISTINCT c.task_id FROM board_outbox o JOIN board_cards c ON c.list_id = o.list_id AND c.card_id = o.card_id
             WHERE o.list_id = ?1 AND o.kind IN ('content', 'place') AND c.task_id IS NOT NULL",
        )
        .map_err(sql)?;
    st.query_map([list_id], |r| r.get(0)).map_err(sql)?.collect::<Result<_, _>>().map_err(sql)
}

// ---------------------------------------------------------------------------
// Waking the writer
// ---------------------------------------------------------------------------

type Waker = Box<dyn Fn(&str) + Send + Sync>;
static WAKER: std::sync::OnceLock<Waker> = std::sync::OnceLock::new();

/// Set how a change wakes the user's writer (`crate::matrix::boards`).
pub fn set_waker(f: Waker) {
    let _ = WAKER.set(f);
}

/// A change was queued for one of the user's boards.
pub fn wake(user: &str) {
    if let Some(w) = WAKER.get() {
        w(user);
    }
}

#[cfg(test)]
#[path = "shared_tests.rs"]
mod tests;
