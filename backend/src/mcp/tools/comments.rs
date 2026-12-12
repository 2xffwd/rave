//! Comments on tasks in the task tools (docs/tasks.md "Comments",
//! docs/mcp.md): `list_task_comments` (tasks.read) reads a task's comments,
//! on a shared board the card's thread in the board's room, as untrusted
//! data (other people wrote them; the summary never quotes them);
//! `add_task_comment` (tasks.write) adds one as the user, marked as an
//! agent's on a shared board, through the web's own route;
//! `list_board_activity` (tasks.read) reads a shared board's activity log
//! (every card's history and comments, newest first), as untrusted data too.

use axum::response::IntoResponse;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use super::{answer, untrusted, ToolCtx, ToolError};
use crate::mcp::ToolOutput;
use crate::routes::task_comments::{self, CommentBody};

/// Comments one call returns at most (the newest).
pub const MAX_COMMENTS: usize = 200;

#[derive(Deserialize)]
pub(super) struct ListArgs {
    task_id: String,
    limit: Option<usize>,
}

fn time(ms: i64) -> Value {
    chrono::DateTime::from_timestamp_millis(ms).map(|t| json!(t.to_rfc3339())).unwrap_or(Value::Null)
}

/// A comment as agents see it: who, when, the text, an attached file's
/// name, type and size (not its contents).
fn row(c: &Value, shared: bool) -> Value {
    let media = &c["media"];
    let attachment = (c["kind"] == "media").then(|| json!({ "filename": c["filename"], "mimetype": media["mimetype"], "size": media["size"] }));
    let text = match c["kind"].as_str() {
        Some("media") => c["body"].clone(),
        Some("utd") => json!("(could not be decrypted)"),
        Some("redacted") => json!("(deleted)"),
        _ => c["body"].clone(),
    };
    json!({
        "id": c["event_id"],
        "author": if shared { c["sender"].clone() } else { json!("me") },
        "author_name": if shared { c["sender_name"].clone() } else { Value::Null },
        "own": c["own"],
        "time": time(c["ts"].as_i64().unwrap_or(0)),
        "text": text,
        "attachment": attachment,
        "mentions": c["mentions"].as_array().cloned().unwrap_or_default(),
        "via_agent": c["via"] == "agent",
    })
}

pub(super) async fn list_task_comments(ctx: &ToolCtx, a: ListArgs) -> Result<ToolOutput, ToolError> {
    let limit = a.limit.unwrap_or(50).clamp(1, MAX_COMMENTS);
    let r = task_comments::list_for(&ctx.services.db_pool_manager, &ctx.session.user_hash, &a.task_id).await.map(|v| Json(v).into_response());
    let v = answer(r).await?;
    let shared = v["shared"] == true;
    let all = v["comments"].as_array().cloned().unwrap_or_default();
    let total = all.len();
    let rows: Vec<Value> = all[total.saturating_sub(limit)..].iter().map(|c| row(c, shared)).collect();
    let n = rows.len();
    let summary = if total > n { format!("The newest {n} of {total} comments on the task, oldest first.") } else { format!("{n} comments on the task, oldest first.") };
    let data = json!({ "task_id": a.task_id, "shared": shared, "comments": rows });
    Ok(ToolOutput { text: untrusted(&summary, &data), count: Some(n as i64), detail: Some(json!({ "task_id": a.task_id })) })
}

#[derive(Deserialize)]
pub(super) struct AddArgs {
    task_id: String,
    text: String,
    #[serde(default)]
    mentions: Vec<String>,
}

pub(super) async fn add_task_comment(ctx: &ToolCtx, a: AddArgs) -> Result<ToolOutput, ToolError> {
    let body = CommentBody { body: a.text, formatted: None, plain: false, mentions: a.mentions };
    let r = task_comments::add_for(&ctx.services.db_pool_manager, &ctx.session.user_hash, &a.task_id, body, true).await.map(|v| Json(v).into_response());
    let v = answer(r).await?;
    let id = v["event_id"].as_str().or_else(|| v["comment"]["event_id"].as_str()).unwrap_or_default().to_string();
    Ok(ToolOutput {
        text: format!("Comment added to the task (comment id {id})."),
        count: Some(1),
        detail: Some(json!({ "task_id": a.task_id, "comment_id": id })),
    })
}

/// Activity entries one call returns at most.
pub const MAX_ACTIVITY: usize = 100;

#[derive(Deserialize)]
pub(super) struct ActivityArgs {
    list_id: i64,
    limit: Option<usize>,
    #[serde(default)]
    kinds: Vec<String>,
    person: Option<String>,
    cursor: Option<String>,
}

/// An activity entry as agents see it.
fn activity_row(e: &Value) -> Value {
    let mut r = json!({
        "time": time(e["ts"].as_i64().unwrap_or(0)),
        "author": e["sender"],
        "author_name": e["sender_name"],
        "own": e["own"],
        "via_agent": e["via"] == "agent",
        "kind": e["kind"],
        "action": e["action"],
        "card_title": e["title"],
        "task_id": e["task_id"],
    });
    for k in ["to", "from", "from_name", "to_name", "added", "removed", "body"] {
        if !e[k].is_null() {
            r[if k == "body" { "text" } else { k }] = e[k].clone();
        }
    }
    if e["utd"] == true {
        r["text"] = json!("(could not be decrypted)");
    }
    r
}

pub(super) async fn list_board_activity(ctx: &ToolCtx, a: ActivityArgs) -> Result<ToolOutput, ToolError> {
    let limit = a.limit.unwrap_or(50).clamp(1, MAX_ACTIVITY);
    let q = task_comments::ActivityQuery { from: a.cursor, limit: Some(limit), kinds: Some(a.kinds.join(",")), sender: a.person };
    let r = task_comments::activity_for(&ctx.services.db_pool_manager, &ctx.session.user_hash, a.list_id, q).await.map(|v| Json(v).into_response());
    let v = answer(r).await?;
    let rows: Vec<Value> = v["entries"].as_array().map(|a| a.iter().map(activity_row).collect()).unwrap_or_default();
    let n = rows.len();
    let more = !v["next"].is_null();
    let summary = if more {
        format!("{n} entries of the board's activity, newest first; pass cursor for older ones.")
    } else {
        format!("{n} entries of the board's activity, newest first, back to its start.")
    };
    let data = json!({ "list_id": a.list_id, "entries": rows, "cursor": v["next"] });
    Ok(ToolOutput { text: untrusted(&summary, &data), count: Some(n as i64), detail: Some(json!({ "list_id": a.list_id })) })
}
