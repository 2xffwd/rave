//! Outgoing webhooks (V115): the user's hooks, the delivery queue and the
//! delivery log. The logic is in `crate::webhooks`; this is storage only.

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

/// Delivery log rows are kept this long (seconds)…
pub const LOG_KEEP_SECS: i64 = 30 * 24 * 3600;
/// …and at most this many per hook.
pub const LOG_MAX_PER_HOOK: i64 = 500;
/// Queued events per hook; beyond that the oldest are dropped.
pub const QUEUE_MAX_PER_HOOK: i64 = 1000;
/// Delivered, failed and dropped events are kept this long (dedupe, redeliver).
pub const DONE_KEEP_SECS: i64 = 7 * 24 * 3600;
/// Events not delivered within this time are given up.
pub const EVENT_MAX_AGE_SECS: i64 = 24 * 3600;

fn sql(e: rusqlite::Error) -> String {
    e.to_string()
}

/// A hook as stored.
#[derive(Debug, Clone, PartialEq)]
pub struct Hook {
    pub id: String,
    pub name: String,
    pub url_sealed: Vec<u8>,
    pub url_display: String,
    pub secret_sealed: Vec<u8>,
    pub prev_secret_sealed: Option<Vec<u8>>,
    pub prev_secret_until: Option<i64>,
    pub scopes: String,
    pub events: String,
    pub options: String,
    pub token_id: Option<String>,
    pub enabled: bool,
    pub disabled_reason: Option<String>,
    pub fail_streak: i64,
    pub first_fail_at: Option<i64>,
    pub last_success_at: Option<i64>,
    pub last_error: Option<String>,
    pub last_attempt_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl Hook {
    pub fn has_event(&self, event: &str) -> bool {
        self.events.split_whitespace().any(|e| e == event)
    }
}

const HOOK_COLS: &str = "id, name, url_sealed, url_display, secret_sealed, prev_secret_sealed, prev_secret_until, scopes, events, \
options, token_id, enabled, disabled_reason, fail_streak, first_fail_at, last_success_at, last_error, last_attempt_at, created_at, updated_at";

fn hook_row(r: &rusqlite::Row) -> rusqlite::Result<Hook> {
    Ok(Hook {
        id: r.get(0)?,
        name: r.get(1)?,
        url_sealed: r.get(2)?,
        url_display: r.get(3)?,
        secret_sealed: r.get(4)?,
        prev_secret_sealed: r.get(5)?,
        prev_secret_until: r.get(6)?,
        scopes: r.get(7)?,
        events: r.get(8)?,
        options: r.get(9)?,
        token_id: r.get(10)?,
        enabled: r.get::<_, i64>(11)? != 0,
        disabled_reason: r.get(12)?,
        fail_streak: r.get(13)?,
        first_fail_at: r.get(14)?,
        last_success_at: r.get(15)?,
        last_error: r.get(16)?,
        last_attempt_at: r.get(17)?,
        created_at: r.get(18)?,
        updated_at: r.get(19)?,
    })
}

pub fn list(conn: &Connection) -> Result<Vec<Hook>, String> {
    let mut st = conn.prepare(&format!("SELECT {HOOK_COLS} FROM webhooks ORDER BY created_at, id")).map_err(sql)?;
    let rows = st.query_map([], hook_row).map_err(sql)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(sql)
}

pub fn get(conn: &Connection, id: &str) -> Result<Option<Hook>, String> {
    conn.query_row(&format!("SELECT {HOOK_COLS} FROM webhooks WHERE id = ?1"), [id], hook_row).optional().map_err(sql)
}

/// Whether the user has an enabled hook for `event` (cheap; also when the
/// table is missing, as in an old copy being opened: false).
pub fn has_enabled_for(conn: &Connection, event: &str) -> bool {
    enabled_for(conn, event).map(|v| !v.is_empty()).unwrap_or(false)
}

/// Enabled hooks that take `event`.
pub fn enabled_for(conn: &Connection, event: &str) -> Result<Vec<Hook>, String> {
    Ok(list(conn)?.into_iter().filter(|h| h.enabled && h.has_event(event)).collect())
}

/// The INBOX's UIDVALIDITY and highest cached UID now: a hook's mail baseline.
pub fn inbox_baseline(conn: &Connection) -> Result<(u32, u32), String> {
    let validity = crate::db::folders::get_folder(conn, "INBOX")?.map_or(0, |f| f.uid_validity);
    let uid = crate::db::messages::max_uid(conn, "INBOX")?;
    Ok((validity, uid))
}

/// A hook's mail baseline (UIDVALIDITY, UID): only newer inbox mail gives events.
pub fn mail_baseline(conn: &Connection, hook_id: &str) -> Result<(u32, u32), String> {
    conn.query_row("SELECT mail_uid_validity, mail_after_uid FROM webhooks WHERE id = ?1", params![hook_id], |r| {
        Ok((r.get::<_, i64>(0)? as u32, r.get::<_, i64>(1)? as u32))
    })
    .optional()
    .map_err(sql)
    .map(Option::unwrap_or_default)
}

pub fn set_mail_baseline(conn: &Connection, hook_id: &str, baseline: (u32, u32)) -> Result<(), String> {
    conn.execute(
        "UPDATE webhooks SET mail_uid_validity = ?2, mail_after_uid = ?3 WHERE id = ?1",
        params![hook_id, i64::from(baseline.0), i64::from(baseline.1)],
    )
    .map_err(sql)?;
    Ok(())
}

/// When a hook began to cover folders beyond the inbox (V139; Unix seconds,
/// 0: not known): mail that arrived there before gives no event.
pub fn mail_since(conn: &Connection, hook_id: &str) -> Result<i64, String> {
    conn.query_row("SELECT mail_since FROM webhooks WHERE id = ?1", params![hook_id], |r| r.get::<_, i64>(0))
        .optional()
        .map_err(sql)
        .map(Option::unwrap_or_default)
}

pub fn set_mail_since(conn: &Connection, hook_id: &str, at: i64) -> Result<(), String> {
    conn.execute("UPDATE webhooks SET mail_since = ?2 WHERE id = ?1", params![hook_id, at]).map_err(sql)?;
    Ok(())
}

/// Whether an enabled `message.received` hook covers folders beyond the
/// inbox (false when the table is missing).
pub fn any_beyond_inbox(conn: &Connection) -> bool {
    enabled_for(conn, crate::webhooks::EVENT_MAIL)
        .map(|hooks| hooks.iter().any(|h| crate::webhooks::HookOptions::parse(&h.options).beyond_inbox()))
        .unwrap_or(false)
}

/// Insert a new hook, unless the user has `max` already. Returns whether it was added.
pub fn insert(conn: &Connection, h: &Hook, max: i64) -> Result<bool, String> {
    let n: i64 = conn.query_row("SELECT COUNT(*) FROM webhooks", [], |r| r.get(0)).map_err(sql)?;
    if n >= max {
        return Ok(false);
    }
    conn.execute(
        &format!("INSERT INTO webhooks ({HOOK_COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20)"),
        params![
            h.id,
            h.name,
            h.url_sealed,
            h.url_display,
            h.secret_sealed,
            h.prev_secret_sealed,
            h.prev_secret_until,
            h.scopes,
            h.events,
            h.options,
            h.token_id,
            h.enabled as i64,
            h.disabled_reason,
            h.fail_streak,
            h.first_fail_at,
            h.last_success_at,
            h.last_error,
            h.last_attempt_at,
            h.created_at,
            h.updated_at
        ],
    )
    .map_err(sql)?;
    Ok(true)
}

/// Store every field a user or the dispatcher can change.
pub fn save(conn: &Connection, h: &Hook) -> Result<bool, String> {
    let n = conn
        .execute(
            "UPDATE webhooks SET name = ?2, url_sealed = ?3, url_display = ?4, secret_sealed = ?5, prev_secret_sealed = ?6,
             prev_secret_until = ?7, scopes = ?8, events = ?9, options = ?10, token_id = ?11, enabled = ?12,
             disabled_reason = ?13, fail_streak = ?14, first_fail_at = ?15, last_success_at = ?16, last_error = ?17,
             last_attempt_at = ?18, updated_at = ?19
             WHERE id = ?1",
            params![
                h.id,
                h.name,
                h.url_sealed,
                h.url_display,
                h.secret_sealed,
                h.prev_secret_sealed,
                h.prev_secret_until,
                h.scopes,
                h.events,
                h.options,
                h.token_id,
                h.enabled as i64,
                h.disabled_reason,
                h.fail_streak,
                h.first_fail_at,
                h.last_success_at,
                h.last_error,
                h.last_attempt_at,
                h.updated_at
            ],
        )
        .map_err(sql)?;
    Ok(n > 0)
}

/// Delete a hook with its queue and log.
pub fn delete(conn: &Connection, id: &str) -> Result<bool, String> {
    crate::db::write_atomic(conn, |conn| delete_in(conn, id))
}

fn delete_in(conn: &Connection, id: &str) -> Result<bool, String> {
    let n = conn.execute("DELETE FROM webhooks WHERE id = ?1", [id]).map_err(sql)?;
    conn.execute("DELETE FROM webhook_events WHERE hook_id = ?1", [id]).map_err(sql)?;
    conn.execute("DELETE FROM webhook_attempts WHERE hook_id = ?1", [id]).map_err(sql)?;
    Ok(n > 0)
}

/// Turn every enabled hook off with `reason` and drop their queued events
/// (password change, account reset). Returns how many were turned off.
pub fn pause_all(conn: &Connection, reason: &str, now: i64) -> Result<usize, String> {
    let n = conn
        .execute("UPDATE webhooks SET enabled = 0, disabled_reason = ?1, updated_at = ?2 WHERE enabled = 1", params![reason, now])
        .map_err(sql)?;
    conn.execute("UPDATE webhook_events SET state = 'dropped', finished_at = ?1 WHERE state = 'queued'", [now]).map_err(sql)?;
    Ok(n)
}

/// One queued delivery.
#[derive(Debug, Clone, PartialEq)]
pub struct QueuedEvent {
    pub id: i64,
    pub hook_id: String,
    pub event_id: String,
    pub delivery_id: String,
    pub event_type: String,
    pub body: Vec<u8>,
    pub attempts: i64,
    pub client_errors: i64,
    pub next_attempt_at: i64,
    pub created_at: i64,
}

pub struct NewEvent<'a> {
    pub hook_id: &'a str,
    pub event_id: &'a str,
    pub delivery_id: &'a str,
    pub event_type: &'a str,
    pub dedupe_key: &'a str,
    pub body: &'a [u8],
    pub now: i64,
}

/// Queue an event for a hook. Returns false when the same `dedupe_key` was
/// queued for this hook before (kept [`DONE_KEEP_SECS`]). Past
/// [`QUEUE_MAX_PER_HOOK`] the oldest queued events are dropped.
pub fn enqueue(conn: &Connection, e: &NewEvent) -> Result<bool, String> {
    let n = conn
        .execute(
            "INSERT OR IGNORE INTO webhook_events (hook_id, event_id, delivery_id, event_type, dedupe_key, body, state, attempts, next_attempt_at, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'queued', 0, ?7, ?7)",
            params![e.hook_id, e.event_id, e.delivery_id, e.event_type, e.dedupe_key, e.body, e.now],
        )
        .map_err(sql)?;
    if n == 0 {
        return Ok(false);
    }
    let dropped = conn
        .execute(
            "UPDATE webhook_events SET state = 'dropped', finished_at = ?2
             WHERE hook_id = ?1 AND state = 'queued' AND id NOT IN
               (SELECT id FROM webhook_events WHERE hook_id = ?1 AND state = 'queued' ORDER BY id DESC LIMIT ?3)",
            params![e.hook_id, e.now, QUEUE_MAX_PER_HOOK],
        )
        .map_err(sql)?;
    if dropped > 0 {
        tracing::warn!(hook = %e.hook_id, dropped, "Webhook queue full: oldest events dropped");
    }
    Ok(true)
}

fn event_row(r: &rusqlite::Row) -> rusqlite::Result<QueuedEvent> {
    Ok(QueuedEvent {
        id: r.get(0)?,
        hook_id: r.get(1)?,
        event_id: r.get(2)?,
        delivery_id: r.get(3)?,
        event_type: r.get(4)?,
        body: r.get(5)?,
        attempts: r.get(6)?,
        client_errors: r.get(7)?,
        next_attempt_at: r.get::<_, Option<i64>>(8)?.unwrap_or(0),
        created_at: r.get(9)?,
    })
}

/// The oldest queued event of each enabled hook (one request in flight per
/// hook, in queue order). Events past [`EVENT_MAX_AGE_SECS`] are given up first.
pub fn heads(conn: &Connection, now: i64) -> Result<Vec<QueuedEvent>, String> {
    conn.execute(
        "UPDATE webhook_events SET state = 'failed', finished_at = ?1 WHERE state = 'queued' AND created_at < ?2",
        params![now, now - EVENT_MAX_AGE_SECS],
    )
    .map_err(sql)?;
    let mut st = conn
        .prepare(
            "SELECT e.id, e.hook_id, e.event_id, e.delivery_id, e.event_type, e.body, e.attempts, e.client_errors, e.next_attempt_at, e.created_at
             FROM webhook_events e JOIN webhooks w ON w.id = e.hook_id
             WHERE w.enabled = 1 AND e.state = 'queued'
               AND e.id = (SELECT MIN(id) FROM webhook_events WHERE hook_id = e.hook_id AND state = 'queued')
             ORDER BY e.next_attempt_at",
        )
        .map_err(sql)?;
    let rows = st.query_map([], event_row).map_err(sql)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(sql)
}

/// Whether any enabled hook has queued events.
pub fn has_queued(conn: &Connection) -> bool {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM webhook_events e JOIN webhooks w ON w.id = e.hook_id WHERE w.enabled = 1 AND e.state = 'queued')",
        [],
        |r| r.get::<_, i64>(0),
    )
    .map(|n| n != 0)
    .unwrap_or(false)
}

/// The event went out (2xx).
pub fn mark_delivered(conn: &Connection, id: i64, attempts: i64, now: i64) -> Result<(), String> {
    conn.execute(
        "UPDATE webhook_events SET state = 'delivered', attempts = ?2, finished_at = ?3, next_attempt_at = NULL WHERE id = ?1",
        params![id, attempts, now],
    )
    .map_err(sql)?;
    Ok(())
}

/// The event is given up.
pub fn mark_failed(conn: &Connection, id: i64, attempts: i64, now: i64) -> Result<(), String> {
    conn.execute(
        "UPDATE webhook_events SET state = 'failed', attempts = ?2, finished_at = ?3, next_attempt_at = NULL WHERE id = ?1",
        params![id, attempts, now],
    )
    .map_err(sql)?;
    Ok(())
}

/// Try again at `next_at`.
pub fn retry_at(conn: &Connection, id: i64, attempts: i64, client_errors: i64, next_at: i64) -> Result<(), String> {
    conn.execute(
        "UPDATE webhook_events SET attempts = ?2, client_errors = ?3, next_attempt_at = ?4 WHERE id = ?1",
        params![id, attempts, client_errors, next_at],
    )
    .map_err(sql)?;
    Ok(())
}

/// Queue an event again (same body and `id`, attempts from 1). Returns
/// false when it is not there any more.
pub fn redeliver(conn: &Connection, hook_id: &str, event_id: &str, now: i64) -> Result<bool, String> {
    let n = conn
        .execute(
            "UPDATE webhook_events SET state = 'queued', attempts = 0, client_errors = 0, next_attempt_at = ?3, created_at = ?3, finished_at = NULL
             WHERE hook_id = ?1 AND event_id = ?2",
            params![hook_id, event_id, now],
        )
        .map_err(sql)?;
    Ok(n > 0)
}

/// Drop finished events past [`DONE_KEEP_SECS`].
pub fn prune_events(conn: &Connection, now: i64) -> Result<(), String> {
    conn.execute(
        "DELETE FROM webhook_events WHERE state IN ('delivered', 'failed', 'dropped') AND COALESCE(finished_at, created_at) < ?1",
        [now - DONE_KEEP_SECS],
    )
    .map_err(sql)?;
    Ok(())
}

/// One delivery attempt, as the log shows it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Attempt {
    pub event_id: String,
    pub event_type: String,
    pub at: i64,
    pub attempt: i64,
    pub status: Option<i64>,
    pub error: Option<String>,
    pub duration_ms: i64,
}

/// Log an attempt, and prune the hook's log.
pub fn record_attempt(conn: &Connection, hook_id: &str, a: &Attempt) -> Result<(), String> {
    conn.execute(
        "INSERT INTO webhook_attempts (hook_id, event_id, event_type, at, attempt, status, error, duration_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![hook_id, a.event_id, a.event_type, a.at, a.attempt, a.status, a.error, a.duration_ms],
    )
    .map_err(sql)?;
    conn.execute(
        "DELETE FROM webhook_attempts WHERE hook_id = ?1 AND (at < ?2 OR id NOT IN
           (SELECT id FROM webhook_attempts WHERE hook_id = ?1 ORDER BY id DESC LIMIT ?3))",
        params![hook_id, a.at - LOG_KEEP_SECS, LOG_MAX_PER_HOOK],
    )
    .map_err(sql)?;
    Ok(())
}

/// The newest attempts of a hook.
pub fn attempts(conn: &Connection, hook_id: &str, limit: i64) -> Result<Vec<Attempt>, String> {
    let mut st = conn
        .prepare(
            "SELECT event_id, event_type, at, attempt, status, error, duration_ms FROM webhook_attempts
             WHERE hook_id = ?1 ORDER BY id DESC LIMIT ?2",
        )
        .map_err(sql)?;
    let rows = st
        .query_map(params![hook_id, limit], |r| {
            Ok(Attempt {
                event_id: r.get(0)?,
                event_type: r.get(1)?,
                at: r.get(2)?,
                attempt: r.get(3)?,
                status: r.get(4)?,
                error: r.get(5)?,
                duration_ms: r.get(6)?,
            })
        })
        .map_err(sql)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(sql)
}

/// An event in the queue, as the log shows it (never its body).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EventState {
    pub event_id: String,
    pub event_type: String,
    pub state: String,
    pub attempts: i64,
    pub created_at: i64,
    pub next_attempt_at: Option<i64>,
}

pub fn recent_events(conn: &Connection, hook_id: &str, limit: i64) -> Result<Vec<EventState>, String> {
    let mut st = conn
        .prepare(
            "SELECT event_id, event_type, state, attempts, created_at, next_attempt_at FROM webhook_events
             WHERE hook_id = ?1 ORDER BY id DESC LIMIT ?2",
        )
        .map_err(sql)?;
    let rows = st
        .query_map(params![hook_id, limit], |r| {
            Ok(EventState {
                event_id: r.get(0)?,
                event_type: r.get(1)?,
                state: r.get(2)?,
                attempts: r.get(3)?,
                created_at: r.get(4)?,
                next_attempt_at: r.get(5)?,
            })
        })
        .map_err(sql)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(sql)
}

pub fn queued_count(conn: &Connection, hook_id: &str) -> Result<i64, String> {
    conn.query_row("SELECT COUNT(*) FROM webhook_events WHERE hook_id = ?1 AND state = 'queued'", [hook_id], |r| r.get(0))
        .map_err(sql)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(include_str!("../../migrations/V115__webhooks.sql")).unwrap();
        conn
    }

    fn hook(id: &str, events: &str) -> Hook {
        Hook {
            id: id.into(),
            name: "Home".into(),
            url_sealed: vec![1],
            url_display: "https://hooks.example.com".into(),
            secret_sealed: vec![2],
            prev_secret_sealed: None,
            prev_secret_until: None,
            scopes: "mail.read".into(),
            events: events.into(),
            options: "{}".into(),
            token_id: None,
            enabled: true,
            disabled_reason: None,
            fail_streak: 0,
            first_fail_at: None,
            last_success_at: None,
            last_error: None,
            last_attempt_at: None,
            created_at: 1,
            updated_at: 1,
        }
    }

    fn ev<'a>(hook: &'a str, dedupe: &'a str, id: &'a str, now: i64) -> NewEvent<'a> {
        NewEvent { hook_id: hook, event_id: id, delivery_id: id, event_type: "message.received", dedupe_key: dedupe, body: b"{}", now }
    }

    #[test]
    fn hook_limit_and_lookup() {
        let c = db();
        assert!(insert(&c, &hook("wh_a", "message.received"), 2).unwrap());
        assert!(insert(&c, &hook("wh_b", "chat.message.received"), 2).unwrap());
        assert!(!insert(&c, &hook("wh_c", "message.received"), 2).unwrap(), "limit");
        assert!(has_enabled_for(&c, "message.received"));
        assert_eq!(enabled_for(&c, "chat.message.received").unwrap().len(), 1);
        let mut h = get(&c, "wh_a").unwrap().unwrap();
        h.enabled = false;
        save(&c, &h).unwrap();
        assert!(!has_enabled_for(&c, "message.received"));
    }

    #[test]
    fn dedupe_and_queue_order() {
        let c = db();
        insert(&c, &hook("wh_a", "message.received"), 5).unwrap();
        assert!(enqueue(&c, &ev("wh_a", "mail:INBOX:1:5", "e1", 100)).unwrap());
        assert!(!enqueue(&c, &ev("wh_a", "mail:INBOX:1:5", "e2", 101)).unwrap(), "same message twice");
        assert!(enqueue(&c, &ev("wh_a", "mail:INBOX:1:6", "e3", 102)).unwrap());
        let heads = heads(&c, 200).unwrap();
        assert_eq!(heads.len(), 1, "one per hook");
        assert_eq!(heads[0].event_id, "e1", "oldest first");
        mark_delivered(&c, heads[0].id, 1, 200).unwrap();
        assert_eq!(super::heads(&c, 200).unwrap()[0].event_id, "e3");
        // Redeliver keeps the id.
        assert!(redeliver(&c, "wh_a", "e1", 300).unwrap());
        assert_eq!(super::heads(&c, 300).unwrap()[0].event_id, "e1");
    }

    #[test]
    fn old_events_are_given_up_and_disabled_hooks_wait() {
        let c = db();
        insert(&c, &hook("wh_a", "message.received"), 5).unwrap();
        enqueue(&c, &ev("wh_a", "k1", "e1", 0)).unwrap();
        assert!(heads(&c, EVENT_MAX_AGE_SECS + 10).unwrap().is_empty());
        enqueue(&c, &ev("wh_a", "k2", "e2", 100)).unwrap();
        pause_all(&c, "password_changed", 101).unwrap();
        assert!(heads(&c, 102).unwrap().is_empty());
        assert!(!has_queued(&c));
        assert_eq!(get(&c, "wh_a").unwrap().unwrap().disabled_reason.as_deref(), Some("password_changed"));
    }

    #[test]
    fn queue_cap_drops_oldest() {
        let c = db();
        insert(&c, &hook("wh_a", "message.received"), 5).unwrap();
        for i in 0..(QUEUE_MAX_PER_HOOK + 3) {
            let (k, id) = (format!("k{i}"), format!("e{i}"));
            enqueue(&c, &ev("wh_a", &k, &id, 10)).unwrap();
        }
        assert_eq!(queued_count(&c, "wh_a").unwrap(), QUEUE_MAX_PER_HOOK);
        assert_eq!(heads(&c, 10).unwrap()[0].event_id, "e3");
    }

    #[test]
    fn log_is_pruned_per_hook() {
        let c = db();
        for i in 0..(LOG_MAX_PER_HOOK + 5) {
            let a = Attempt { event_id: format!("e{i}"), event_type: "webhook.test".into(), at: 1000, attempt: 1, status: Some(200), error: None, duration_ms: 3 };
            record_attempt(&c, "wh_a", &a).unwrap();
        }
        assert_eq!(attempts(&c, "wh_a", 1000).unwrap().len() as i64, LOG_MAX_PER_HOOK);
        assert_eq!(attempts(&c, "wh_a", 1).unwrap()[0].event_id, format!("e{}", LOG_MAX_PER_HOOK + 4));
    }

    #[test]
    fn delete_takes_queue_and_log() {
        let c = db();
        insert(&c, &hook("wh_a", "message.received"), 5).unwrap();
        enqueue(&c, &ev("wh_a", "k", "e", 1)).unwrap();
        record_attempt(&c, "wh_a", &Attempt { event_id: "e".into(), event_type: "x".into(), at: 1, attempt: 1, status: None, error: Some("timeout".into()), duration_ms: 1 }).unwrap();
        assert!(delete(&c, "wh_a").unwrap());
        assert_eq!(queued_count(&c, "wh_a").unwrap(), 0);
        assert!(attempts(&c, "wh_a", 10).unwrap().is_empty());
    }
}
