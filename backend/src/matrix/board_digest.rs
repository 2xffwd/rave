//! *Everything* on a shared board, live (feature `matrix`; the part without
//! Matrix: [`crate::tasks::digest`]). The board worker passes other
//! members' and agents' changes ([`note`]); after the wait the bundle goes
//! out ([`send`]) as a `TaskNotify` (`reason` `board`) for the open Rave
//! and a push, unless the board's level was lowered meanwhile.

use serde_json::{json, Value};

use super::board_comments::Live;
use crate::db;
use crate::realtime::events::MailEvent;
use crate::tasks::comments::{self, Level};
use crate::tasks::digest::{self, Bundle, Change, Digests, Item};

static DIGESTS: std::sync::LazyLock<std::sync::Mutex<Digests>> = std::sync::LazyLock::new(Default::default);

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// A change by someone else (or the user's agent) on a board at
/// [`Level::All`]: once per event, into the board's waiting bundle. The
/// card is named as Rave holds it now, else by `label` (a deleted card:
/// as it was).
pub async fn note(l: &Live<'_>, event: &str, by: &str, agent: bool, change: Change, card: &str, label: String) {
    let (list, ev, card2) = (l.list, format!("digest:{event}"), card.to_string());
    let found = db::pool::with_user_db(l.pool, l.user, move |conn| {
        if comments::notify_level(conn, list)? != Level::All || !comments::first_notice(conn, &ev, now_ms())? {
            return Ok(None);
        }
        let (task, content): (Option<String>, String) = conn
            .query_row("SELECT task_id, content_json FROM board_cards WHERE list_id = ?1 AND card_id = ?2", rusqlite::params![list, card2], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap_or_default();
        let held = digest::card_label(&serde_json::from_str(&content).unwrap_or(Value::Null));
        Ok(Some((task, held)))
    })
    .await;
    let Ok(Some((task, held))) = found else { return };
    let label = if held.is_empty() { label } else { held };
    let name = super::board_comments::display_name(l.room, by).await;
    let item = Item { by: by.to_string(), name, agent, change, card: card.to_string(), label, task };
    let key = format!("{}:{}", l.user, l.list);
    let Some(wait) = DIGESTS.lock().unwrap_or_else(|e| e.into_inner()).add(&key, item, now_ms()) else { return };
    let (pool, bus, user, list) = (l.pool.clone(), l.bus.clone(), l.user.to_string(), l.list);
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(wait.max(0) as u64)).await;
        let Some(bundle) = DIGESTS.lock().unwrap_or_else(|e| e.into_inner()).take(&key, now_ms()) else { return };
        send(&pool, &bus, &user, list, bundle).await;
    });
}

async fn send(pool: &db::pool::DbPoolManager, bus: &crate::realtime::events::EventBus, user: &str, list: i64, bundle: Bundle) {
    let board = db::pool::with_user_db(pool, user, move |conn| {
        if comments::notify_level(conn, list)? != Level::All {
            return Ok(None);
        }
        conn.query_row("SELECT name FROM task_lists WHERE id = ?1", [list], |r| r.get::<_, String>(0)).map(Some).map_err(|e| e.to_string())
    })
    .await;
    let Ok(Some(board)) = board else { return };
    if bundle.actors.is_empty() {
        return;
    }
    let text = bundle.text();
    tracing::info!(user = %&user[..user.len().min(8)], list, "Boards: the user told of the board's changes");
    let summary: Value = json!(bundle.actors);
    bus.publish(
        user,
        MailEvent::TaskNotify {
            list_id: list,
            task_id: bundle.task.clone().unwrap_or_default(),
            reason: "board".to_string(),
            by: String::new(),
            title: board.clone(),
            preview: Some(text.clone()),
            summary: Some(summary),
        },
    )
    .await;
    if let Some(push) = crate::web_push::global() {
        let head = format!("Changes on \u{201c}{}\u{201d}", crate::calendar::ics::clip_chars(board.trim(), 80));
        let r = match &bundle.task {
            Some(task) => push.push_task(user, list, task, &head, &text).await,
            None => push.push_board(user, list, &head, &text).await,
        };
        if let Err(e) = r {
            tracing::warn!(error = %e, "Boards: board push failed");
        }
    }
}

/// The card's label for a bundle: from the content just received, else
/// (a place event, a deleted card) from what Rave held.
pub fn label_of(after: &Value, before: &Value) -> String {
    let l = digest::card_label(after);
    if l.is_empty() {
        digest::card_label(before)
    } else {
        l
    }
}
