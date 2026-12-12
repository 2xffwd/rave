//! Comments on tasks and cards (docs/tasks.md "Comments"; design:
//! docs/design/task-boards.md §4.4, §4.8, §13c 3c). This module is the part
//! without Matrix; `crate::matrix::board_comments` talks to the room.
//!
//! - **A card on a shared board** keeps its comments in the board's room as
//!   an ordinary Matrix thread, end-to-end encrypted like any message there
//!   (the card's state is not). The thread's root is a small `m.notice`,
//!   "Comments on “title”", that Rave sends at the card's first comment
//!   ([`root_content`]); it carries the card's id under [`ROOT_KEY`], and the
//!   card's content gets its event id as `thread` (§4.4), so every member's
//!   Rave finds it. Comments are `m.thread` replies to it, so Element and
//!   other clients show the card's discussion as a thread under the notice,
//!   and replies written there show on the card. Two members starting a
//!   card's thread at the same moment make two roots; Rave keeps both as the
//!   card's ([`board_threads`]) and shows their comments together.
//! - **A task of any other list** keeps its comments in Rave only
//!   (`task_comments`), text only.
//! - **Notifications** ([`comment_reason`], [`newly_assigned`]): a card
//!   assigned to the user, a comment on a card assigned to them or made by
//!   them, an @mention of them; never for their own changes, once per event
//!   ([`first_notice`]), per board off, only these, or everything
//!   ([`Level`]; everyone else's changes come bundled, `super::digest`).
//! - **History** ([`history`]): who changed, moved or assigned a card and
//!   when, from the chain of its state events (each names the one it
//!   replaced).

// The room side lives in `crate::matrix::board_comments` (feature `matrix`).
#![cfg_attr(not(feature = "matrix"), allow(dead_code))]

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use serde_json::{json, Value};

use super::board::Board;
use super::shared::{self, CardRead};
use super::store::{sql, write_tx};
use super::TaskError;

/// In a thread root notice: `{"card": "<card id>"}`.
pub const ROOT_KEY: &str = "se.sensnology.rave.card.thread";
/// In a comment an MCP agent wrote through Rave: `"agent"`.
pub const VIA_KEY: &str = "se.sensnology.rave.via";
/// The longest comment Rave writes (characters).
pub const MAX_COMMENT_CHARS: usize = 4_000;
/// Comments kept on one task of a list that is not shared.
pub const MAX_LOCAL_COMMENTS: i64 = 1_000;
/// Events notified about are remembered this long (ms).
const NOTIFIED_KEEP_MS: i64 = 3 * 24 * 3600 * 1000;

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// A comment's text as typed: trimmed, not empty, not too long.
pub fn clean_body(body: &str) -> Result<String, TaskError> {
    let b = body.trim();
    if b.is_empty() {
        return Err(TaskError::Invalid("A comment needs text".into()));
    }
    if b.chars().count() > MAX_COMMENT_CHARS {
        return Err(TaskError::Invalid(format!("A comment holds at most {MAX_COMMENT_CHARS} characters")));
    }
    if b.chars().any(|c| c.is_control() && c != '\n' && c != '\t') {
        return Err(TaskError::Invalid("A comment cannot hold control characters".into()));
    }
    Ok(b.to_string())
}

// ---------------------------------------------------------------------------
// Comments of lists that are not shared
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LocalComment {
    pub id: String,
    pub body: String,
    /// `agent` when an MCP agent wrote it.
    pub via: Option<String>,
    /// ms
    pub ts: i64,
}

/// A task's comments, oldest first.
pub fn local_comments(conn: &Connection, task_id: &str) -> Result<Vec<LocalComment>, String> {
    let mut st = conn.prepare("SELECT id, body, via, created_at FROM task_comments WHERE task_id = ?1 ORDER BY created_at, rowid").map_err(sql)?;
    let rows = st.query_map([task_id], |r| Ok(LocalComment { id: r.get(0)?, body: r.get(1)?, via: r.get(2)?, ts: r.get(3)? })).map_err(sql)?;
    rows.collect::<Result<_, _>>().map_err(sql)
}

/// Add a comment to a task of a list that is not shared.
pub fn add_local(conn: &Connection, task_id: &str, body: &str, via: Option<&str>) -> Result<Result<LocalComment, TaskError>, String> {
    let body = match clean_body(body) {
        Ok(b) => b,
        Err(e) => return Ok(Err(e)),
    };
    let tx = write_tx(conn)?;
    let exists: bool = tx.query_row("SELECT COUNT(*) FROM tasks WHERE id = ?1", [task_id], |r| r.get::<_, i64>(0)).map_err(sql)? > 0;
    if !exists {
        return Ok(Err(TaskError::NotFound));
    }
    let n: i64 = tx.query_row("SELECT COUNT(*) FROM task_comments WHERE task_id = ?1", [task_id], |r| r.get(0)).map_err(sql)?;
    if n >= MAX_LOCAL_COMMENTS {
        return Ok(Err(TaskError::Limit));
    }
    let c = LocalComment { id: uuid::Uuid::new_v4().to_string(), body, via: via.map(str::to_string), ts: now_ms() };
    tx.execute("INSERT INTO task_comments (id, task_id, body, via, created_at) VALUES (?1, ?2, ?3, ?4, ?5)", params![c.id, task_id, c.body, c.via, c.ts])
        .map_err(sql)?;
    tx.commit().map_err(sql)?;
    Ok(Ok(c))
}

/// A task moved to another list (a new id there): its comments go along
/// (they would go with the old task else). Nothing when the new task is not
/// stored here.
pub fn move_local(conn: &Connection, from: &str, to: &str) -> Result<usize, String> {
    conn.execute("UPDATE task_comments SET task_id = ?2 WHERE task_id = ?1 AND EXISTS (SELECT 1 FROM tasks WHERE id = ?2)", params![from, to]).map_err(sql)
}

/// Delete one of a task's comments; `false`: there was none.
pub fn delete_local(conn: &Connection, task_id: &str, id: &str) -> Result<bool, String> {
    Ok(conn.execute("DELETE FROM task_comments WHERE task_id = ?1 AND id = ?2", params![task_id, id]).map_err(sql)? > 0)
}

// ---------------------------------------------------------------------------
// Card threads
// ---------------------------------------------------------------------------

/// A card on a shared board as its comments need it.
#[derive(Debug, Clone, PartialEq)]
pub struct CardAt {
    pub list_id: i64,
    pub card: String,
    pub account: String,
    pub room_id: String,
    /// The user's Matrix ID on the board.
    pub me: String,
    pub title: String,
}

/// The card a task is on a shared board, or `None` (any other list).
pub fn card_at(conn: &Connection, task_id: &str) -> Result<Option<CardAt>, String> {
    let Some((account, room_id, card, me)) = shared::card_ref(conn, task_id)? else { return Ok(None) };
    let (list_id, title): (i64, String) =
        conn.query_row("SELECT t.list_id, t.title FROM tasks t WHERE t.id = ?1", [task_id], |r| Ok((r.get(0)?, r.get(1)?))).map_err(sql)?;
    Ok(Some(CardAt { list_id, card, account, room_id, me, title }))
}

/// Thread roots of a card kept besides the one its content names (two
/// members starting its thread at once; more is someone sending notices).
pub const MAX_EXTRA_ROOTS: usize = 2;

/// Remember a thread root of a card (the user's own, or one checked by
/// [`accept_root`]); a card keeps the root its content names and at most
/// [`MAX_EXTRA_ROOTS`] others, the first seen.
pub fn note_root(conn: &Connection, list_id: i64, root: &str, card: &str) -> Result<(), String> {
    conn.execute("INSERT OR IGNORE INTO board_threads (list_id, root_event, card_id) VALUES (?1, ?2, ?3)", params![list_id, root, card]).map_err(sql)?;
    prune_roots(conn, list_id, card)
}

/// Drop a card's noted roots beyond the one its content names and the
/// first [`MAX_EXTRA_ROOTS`] others.
fn prune_roots(conn: &Connection, list_id: i64, card: &str) -> Result<(), String> {
    let named = shared::card_thread(conn, list_id, card)?.unwrap_or_default();
    let keep = "SELECT rowid FROM board_threads WHERE list_id = ?1 AND card_id = ?2 AND root_event != ?3 ORDER BY rowid LIMIT ?4";
    // The replies counted under a root dropped leave the card's count too.
    conn.execute(
        &format!(
            "DELETE FROM board_comment_index WHERE list_id = ?1 AND root_event IN
                 (SELECT root_event FROM board_threads WHERE list_id = ?1 AND card_id = ?2 AND root_event != ?3 AND rowid NOT IN ({keep}))"
        ),
        params![list_id, card, named, MAX_EXTRA_ROOTS as i64],
    )
    .map_err(sql)?;
    conn.execute(
        &format!("DELETE FROM board_threads WHERE list_id = ?1 AND card_id = ?2 AND root_event != ?3 AND rowid NOT IN ({keep})"),
        params![list_id, card, named, MAX_EXTRA_ROOTS as i64],
    )
    .map_err(sql)?;
    Ok(())
}

/// A root notice another member sent: noted only when it names a card the
/// board has, is not itself in a thread, and its sender may change cards
/// (`sender_level`, their power level in the room). Returns whether it was.
pub fn accept_root(conn: &Connection, list_id: i64, root: &str, card: &str, sender_level: i64, in_thread: bool) -> Result<bool, String> {
    if in_thread {
        return Ok(false);
    }
    let Some(r) = shared::room(conn, list_id)? else { return Ok(false) };
    if sender_level < r.levels.card {
        return Ok(false);
    }
    let live: bool = conn
        .query_row("SELECT COUNT(*) FROM board_cards WHERE list_id = ?1 AND card_id = ?2 AND task_id IS NOT NULL", params![list_id, card], |r| r.get::<_, i64>(0))
        .map_err(sql)?
        > 0;
    if !live {
        return Ok(false);
    }
    note_root(conn, list_id, root, card)?;
    Ok(roots(conn, list_id, card)?.iter().any(|x| x == root))
}

/// Every thread root of a card: the one its content names first, then at
/// most [`MAX_EXTRA_ROOTS`] others seen.
pub fn roots(conn: &Connection, list_id: i64, card: &str) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = shared::card_thread(conn, list_id, card)?.into_iter().collect();
    let named = out.len();
    let mut st = conn.prepare("SELECT root_event FROM board_threads WHERE list_id = ?1 AND card_id = ?2 ORDER BY rowid").map_err(sql)?;
    for r in st.query_map(params![list_id, card], |r| r.get::<_, String>(0)).map_err(sql)? {
        let r = r.map_err(sql)?;
        if out.len() >= named + MAX_EXTRA_ROOTS {
            break;
        }
        if !out.contains(&r) {
            out.push(r);
        }
    }
    Ok(out)
}

/// The card whose thread `root` starts, by what Rave has seen.
pub fn card_of_root(conn: &Connection, list_id: i64, root: &str) -> Result<Option<String>, String> {
    if let Some(c) = conn
        .query_row("SELECT card_id FROM board_threads WHERE list_id = ?1 AND root_event = ?2", params![list_id, root], |r| r.get::<_, String>(0))
        .optional()
        .map_err(sql)?
    {
        return Ok(Some(c));
    }
    // A card's `thread` key, as the room has it.
    conn.query_row(
        "SELECT card_id FROM board_cards WHERE list_id = ?1 AND json_extract(content_json, '$.thread') = ?2 LIMIT 1",
        params![list_id, root],
        |r| r.get::<_, String>(0),
    )
    .optional()
    .map_err(sql)
}

/// A board's card as notifications need it: the task it is drawn as, its
/// title, its assignees and who made it (from its content as the room has
/// it).
#[derive(Debug, Clone, PartialEq)]
pub struct CardPeople {
    pub task_id: String,
    pub title: String,
    pub assignees: Vec<String>,
    pub created_by: Option<String>,
}

pub fn card_people(conn: &Connection, list_id: i64, card: &str) -> Result<Option<CardPeople>, String> {
    let row: Option<(Option<String>, String)> = conn
        .query_row("SELECT task_id, content_json FROM board_cards WHERE list_id = ?1 AND card_id = ?2", params![list_id, card], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()
        .map_err(sql)?;
    let Some((Some(task_id), content)) = row else { return Ok(None) };
    let content: Value = serde_json::from_str(&content).unwrap_or(Value::Null);
    match shared::read_card(&content) {
        CardRead::Card(f) => Ok(Some(CardPeople { task_id, title: f.title, assignees: f.assignees, created_by: f.created_by })),
        _ => Ok(None),
    }
}

fn clip(s: &str, max: usize) -> String {
    crate::calendar::ics::clip_chars(s.trim(), max)
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// A card's thread root: an `m.notice` (the default push rules mute
/// notices) that names the card, under which the comments are a thread.
pub fn root_content(card: &str, title: &str) -> Value {
    let t = clip(title, 120);
    let (plain, html) =
        if t.is_empty() { ("Comments on a card".to_string(), "Comments on a card".to_string()) } else { (format!("Comments on \u{201c}{t}\u{201d}"), format!("Comments on <b>{}</b>", html_escape(&t))) };
    json!({
        "msgtype": "m.notice",
        "body": plain,
        "format": "org.matrix.custom.html",
        "formatted_body": html,
        ROOT_KEY: { "card": card },
    })
}

/// The card a root notice names (another member's message: checked).
pub fn root_card(content: &Value) -> Option<String> {
    let card = content.get(ROOT_KEY)?.get("card")?.as_str()?;
    shared::is_card_id(card).then(|| card.to_string())
}

/// The thread a message is in (`m.relates_to` with `rel_type` `m.thread`).
pub fn thread_of(content: &Value) -> Option<String> {
    let rel = content.get("m.relates_to")?;
    (rel.get("rel_type")?.as_str()? == "m.thread").then(|| rel.get("event_id").and_then(Value::as_str).map(str::to_string)).flatten()
}

/// The users a message mentions (`m.mentions.user_ids`).
pub fn mentions(content: &Value) -> Vec<String> {
    content["m.mentions"]["user_ids"].as_array().map(|a| a.iter().filter_map(Value::as_str).filter(|u| shared::is_user_id(u)).map(str::to_string).collect()).unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Rate limits (live comments and notifications)
// ---------------------------------------------------------------------------

/// What [`Debounce::admit`] says about an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gate {
    /// Go now.
    Now,
    /// Go once after this many ms (for every event until then).
    Later(i64),
    /// One is already waiting.
    Skip,
}

/// Keys kept by [`Debounce`] and [`Cooldown`] before old ones are dropped.
const MAX_KEYS: usize = 4_096;

/// At most one event per key per `gap_ms`: the first at once, those in the
/// gap after it as one at its end.
#[derive(Debug, Default)]
pub struct Debounce {
    gap_ms: i64,
    keys: std::collections::HashMap<String, (i64, bool)>,
}

impl Debounce {
    pub fn new(gap_ms: i64) -> Debounce {
        Debounce { gap_ms, keys: Default::default() }
    }

    pub fn admit(&mut self, key: &str, now: i64) -> Gate {
        if self.keys.len() >= MAX_KEYS {
            let gap = self.gap_ms;
            self.keys.retain(|_, (at, waiting)| *waiting || now - *at < gap);
        }
        match self.keys.get_mut(key) {
            Some((at, waiting)) if now - *at < self.gap_ms => {
                if *waiting {
                    Gate::Skip
                } else {
                    *waiting = true;
                    Gate::Later(*at + self.gap_ms - now)
                }
            }
            _ => {
                self.keys.insert(key.to_string(), (now, false));
                Gate::Now
            }
        }
    }

    /// The event waiting ([`Gate::Later`]) went.
    pub fn fired(&mut self, key: &str, now: i64) {
        self.keys.insert(key.to_string(), (now, false));
    }
}

/// At most one event per key per `gap_ms`; the rest are dropped.
#[derive(Debug, Default)]
pub struct Cooldown {
    gap_ms: i64,
    keys: std::collections::HashMap<String, i64>,
}

impl Cooldown {
    pub fn new(gap_ms: i64) -> Cooldown {
        Cooldown { gap_ms, keys: Default::default() }
    }

    pub fn allow(&mut self, key: &str, now: i64) -> bool {
        if self.keys.len() >= MAX_KEYS {
            let gap = self.gap_ms;
            self.keys.retain(|_, at| now - *at < gap);
        }
        match self.keys.get(key) {
            Some(at) if now - *at < self.gap_ms => false,
            _ => {
                self.keys.insert(key.to_string(), now);
                true
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Counts
// ---------------------------------------------------------------------------

/// Note a comment on a card of a shared board (the board worker, a comment
/// sent): its event, card and time (ms) only, for the counts.
#[cfg(test)]
pub fn index_comment(conn: &Connection, list_id: i64, card: &str, event_id: &str, ts: i64) -> Result<(), String> {
    index_reply(conn, list_id, card, None, event_id, ts)
}

/// [`index_comment`] with the thread root it came under, so it leaves the
/// count if that root is dropped ([`prune_roots`]).
pub fn index_reply(conn: &Connection, list_id: i64, card: &str, root: Option<&str>, event_id: &str, ts: i64) -> Result<(), String> {
    conn.execute(
        "INSERT OR IGNORE INTO board_comment_index (list_id, event_id, card_id, ts, root_event) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![list_id, event_id, card, ts, root],
    )
    .map_err(sql)?;
    Ok(())
}

/// A redacted comment leaves the counts; `true` when it was in them.
pub fn unindex_comment(conn: &Connection, list_id: i64, event_id: &str) -> Result<bool, String> {
    Ok(conn.execute("DELETE FROM board_comment_index WHERE list_id = ?1 AND event_id = ?2", params![list_id, event_id]).map_err(sql)? > 0)
}

/// A card's comments as just read from the room (event id, time in ms;
/// deleted ones left out) replace what was noted of them.
pub fn reindex_card(conn: &Connection, list_id: i64, card: &str, seen: &[(String, i64)]) -> Result<(), String> {
    let tx = write_tx(conn)?;
    tx.execute("DELETE FROM board_comment_index WHERE list_id = ?1 AND card_id = ?2", params![list_id, card]).map_err(sql)?;
    {
        let mut st = tx.prepare("INSERT OR IGNORE INTO board_comment_index (list_id, event_id, card_id, ts) VALUES (?1, ?2, ?3, ?4)").map_err(sql)?;
        for (event, ts) in seen {
            st.execute(params![list_id, event, card, ts]).map_err(sql)?;
        }
    }
    tx.commit().map_err(sql)
}

/// The comments of a card read from the room (as the thread read gives
/// them) that count: event id and time, deleted ones left out.
pub fn counted(read: &[Value]) -> Vec<(String, i64)> {
    read.iter()
        .filter(|c| c["kind"] != "redacted")
        .filter_map(|c| Some((c["event_id"].as_str()?.to_string(), c["ts"].as_i64()?)))
        .collect()
}

fn rfc3339(ms: i64) -> Option<String> {
    chrono::DateTime::from_timestamp_millis(ms).map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
}

/// Fill in the tasks' `comment_count` and `last_comment_at` from what Rave
/// holds (two grouped queries per list): a shared board's cards from the
/// comments noted of their threads, any other task from its own comments.
pub fn attach(conn: &Connection, tasks: &mut [super::store::TaskView]) -> Result<(), String> {
    use std::collections::{HashMap, HashSet};
    let lists: HashSet<i64> = tasks.iter().map(|t| t.list_id).collect();
    let mut local = conn
        .prepare_cached(
            "SELECT c.task_id, COUNT(*), MAX(c.created_at) FROM task_comments c JOIN tasks t ON t.id = c.task_id
             WHERE t.list_id = ?1 AND NOT EXISTS (SELECT 1 FROM board_cards b JOIN task_lists l ON l.id = b.list_id WHERE b.task_id = c.task_id AND l.kind = 'matrix')
             GROUP BY c.task_id",
        )
        .map_err(sql)?;
    let mut board = conn
        .prepare_cached(
            "SELECT b.task_id, COUNT(*), MAX(i.ts) FROM board_comment_index i JOIN board_cards b ON b.list_id = i.list_id AND b.card_id = i.card_id
             WHERE i.list_id = ?1 AND b.task_id IS NOT NULL GROUP BY b.task_id",
        )
        .map_err(sql)?;
    let mut found: HashMap<String, (i64, i64)> = HashMap::new();
    for list in lists {
        for st in [&mut local, &mut board] {
            for r in st.query_map([list], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?))).map_err(sql)? {
                let (task, n, last) = r.map_err(sql)?;
                let e = found.entry(task).or_insert((0, 0));
                e.0 += n;
                e.1 = e.1.max(last);
            }
        }
    }
    for t in tasks.iter_mut() {
        if let Some(&(n, last)) = found.get(&t.id) {
            t.comment_count = n;
            t.last_comment_at = rfc3339(last);
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Notifications
// ---------------------------------------------------------------------------

/// Why the user is told about a board event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// A card was assigned to them.
    Assigned,
    /// A comment on a card assigned to them or made by them.
    Comment,
    /// A comment mentions them.
    Mention,
}

impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Reason::Assigned => "assigned",
            Reason::Comment => "comment",
            Reason::Mention => "mention",
        }
    }
}

/// Whether a comment from `sender` concerns the user `me`: a mention of
/// them first (one notification, also on their own card), else their card.
pub fn comment_reason(me: &str, sender: &str, mentioned: &[String], assignees: &[String], created_by: Option<&str>) -> Option<Reason> {
    if me.is_empty() || sender == me {
        return None;
    }
    if mentioned.iter().any(|m| m == me) {
        return Some(Reason::Mention);
    }
    (assignees.iter().any(|a| a == me) || created_by == Some(me)).then_some(Reason::Comment)
}

/// Whether someone else's change assigned the card to the user.
pub fn newly_assigned(me: &str, sender: &str, before: &[String], after: &[String]) -> bool {
    !me.is_empty() && sender != me && after.iter().any(|a| a == me) && !before.iter().any(|a| a == me)
}

/// How much of a shared board the user is told about (V137).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    /// Nothing.
    Off,
    /// What concerns them ([`Reason`]): the default.
    #[default]
    Me,
    /// That, and everyone else's changes, bundled (`crate::tasks::digest`).
    All,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Off => "off",
            Level::Me => "me",
            Level::All => "all",
        }
    }

    pub fn parse(s: &str) -> Option<Level> {
        match s {
            "off" => Some(Level::Off),
            "me" => Some(Level::Me),
            "all" => Some(Level::All),
            _ => None,
        }
    }
}

/// The board's notification level for the user (default [`Level::Me`]).
pub fn notify_level(conn: &Connection, list_id: i64) -> Result<Level, String> {
    let stored: Option<String> = conn.query_row("SELECT level FROM board_notify WHERE list_id = ?1", [list_id], |r| r.get(0)).optional().map_err(sql)?;
    Ok(stored.as_deref().and_then(Level::parse).unwrap_or_default())
}

pub fn set_notify_level(conn: &Connection, list_id: i64, level: Level) -> Result<(), String> {
    conn.execute(
        "INSERT INTO board_notify (list_id, enabled, level) VALUES (?1, ?2, ?3)
         ON CONFLICT(list_id) DO UPDATE SET enabled = excluded.enabled, level = excluded.level",
        params![list_id, (level != Level::Off) as i64, level.as_str()],
    )
    .map_err(sql)?;
    Ok(())
}

/// Whether the board's notifications reach the user (any level but off).
pub fn notify_enabled(conn: &Connection, list_id: i64) -> Result<bool, String> {
    Ok(notify_level(conn, list_id)? != Level::Off)
}

/// Note an event as notified; `false` when it was already (the sync can
/// bring an event again after a restart).
pub fn first_notice(conn: &Connection, event_id: &str, now: i64) -> Result<bool, String> {
    conn.execute("DELETE FROM board_notified WHERE at < ?1", [now - NOTIFIED_KEEP_MS]).map_err(sql)?;
    Ok(conn.execute("INSERT OR IGNORE INTO board_notified (event_id, at) VALUES (?1, ?2)", params![event_id, now]).map_err(sql)? > 0)
}

// ---------------------------------------------------------------------------
// History
// ---------------------------------------------------------------------------

/// One state event of a card (its content or its place), as read back
/// through the chain of events each one replaced.
#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    pub event_id: String,
    pub sender: String,
    pub ts: i64,
    pub content: Value,
}

fn column_name(b: &Board, id: &str) -> Option<String> {
    b.columns.iter().find(|c| c.id == id).map(|c| c.name.clone()).filter(|n| !n.trim().is_empty())
}

fn strs(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default()
}

fn entry(s: &Step, action: &str) -> Value {
    json!({ "event_id": s.event_id, "sender": s.sender, "ts": s.ts, "action": action })
}

/// What happened to a card, oldest first, from its content and place
/// events (each chain oldest first; `content_complete`: that chain reaches
/// the card's first event). Only fields Rave shows; the thread root being set
/// and the agent mark are not changes of their own.
pub fn history(content: &[Step], content_complete: bool, place: &[Step], board: &Board) -> Vec<Value> {
    let mut out = Vec::new();
    for (i, s) in content.iter().enumerate() {
        let after = s.content.as_object().cloned().unwrap_or_default();
        let Some(prev) = (if i == 0 { None } else { content[i - 1].content.as_object().cloned() }) else {
            if content_complete && !after.is_empty() {
                out.push(entry(s, "created"));
            }
            continue;
        };
        let live = |m: &serde_json::Map<String, Value>| matches!(shared::read_card(&Value::Object(m.clone())), CardRead::Card(_));
        match (live(&prev), live(&after)) {
            (true, false) => {
                out.push(entry(s, "deleted"));
                continue;
            }
            (false, true) => {
                out.push(entry(s, "created"));
                continue;
            }
            (false, false) => continue,
            _ => {}
        }
        let changed = |k: &str| prev.get(k).unwrap_or(&Value::Null) != after.get(k).unwrap_or(&Value::Null);
        if changed("title") {
            let mut e = entry(s, "title");
            e["to"] = after.get("title").cloned().unwrap_or(Value::Null);
            out.push(e);
        }
        if changed("notes") {
            out.push(entry(s, "notes"));
        }
        if changed("due") {
            let mut e = entry(s, "due");
            e["to"] = after.get("due").cloned().unwrap_or(Value::Null);
            out.push(e);
        }
        if changed("priority") {
            let mut e = entry(s, "priority");
            e["to"] = after.get("priority").cloned().unwrap_or(Value::Null);
            out.push(e);
        }
        if changed("labels") {
            out.push(entry(s, "labels"));
        }
        if changed("assignees") {
            let (b, a) = (strs(prev.get("assignees")), strs(after.get("assignees")));
            let mut e = entry(s, "assigned");
            e["added"] = json!(a.iter().filter(|x| !b.contains(x)).collect::<Vec<_>>());
            e["removed"] = json!(b.iter().filter(|x| !a.contains(x)).collect::<Vec<_>>());
            out.push(e);
        }
    }
    for i in 1..place.len() {
        let (p, s) = (shared::Place::read(&place[i - 1].content), &place[i]);
        let a = shared::Place::read(&s.content);
        if a.column != p.column && !a.column.is_empty() {
            let mut e = entry(s, "moved");
            e["from"] = json!(p.column);
            e["to"] = json!(a.column);
            e["from_name"] = json!(column_name(board, &p.column));
            e["to_name"] = json!(column_name(board, &a.column));
            out.push(e);
        }
        if a.archived != p.archived {
            out.push(entry(s, if a.archived { "archived" } else { "restored" }));
        }
    }
    out.sort_by_key(|e| e["ts"].as_i64().unwrap_or(0));
    out
}

#[cfg(test)]
#[path = "comments_tests.rs"]
mod tests;
