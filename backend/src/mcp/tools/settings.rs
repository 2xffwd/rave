//! Settings tools (`settings.read`): the vacation reply, filters and tags,
//! read through the settings routes. Agents change only filters, and only
//! their own (`filters.write`, see `super::filters`).
//! They are the user's own configuration, but free text the user typed (and
//! filter values copied from mail), so they are wrapped as data with the
//! neutral header of [`user_configured`].

use std::collections::HashMap;

use axum::Extension;
use serde_json::{Value, json};

use super::{ToolCtx, ToolError, ToolOutput, answer, cut, user_configured, user_db};
use crate::db;
use crate::routes;

pub(super) async fn get_vacation(ctx: &ToolCtx) -> Result<ToolOutput, ToolError> {
    let v = answer(routes::vacation::get_vacation_handler(Extension(ctx.session.clone()), Extension(ctx.services.db_pool_manager.clone())).await).await?;
    let zone = super::user_zone(ctx, None).await?;
    let today = chrono::Utc::now().with_timezone(&zone).format("%Y-%m-%d").to_string();
    let date = |k: &str| v[k].as_str().filter(|d| !d.is_empty()).map(str::to_string);
    let (start, end) = (date("start_date"), date("end_date"));
    let enabled = v["enabled"].as_bool().unwrap_or(false);
    // On, and today within its dates (dates are whole days, inclusive).
    let replying_now = enabled && start.as_deref().is_none_or(|s| s <= today.as_str()) && end.as_deref().is_none_or(|e| e >= today.as_str());
    let data = json!({
        "enabled": enabled,
        "replying_now": replying_now,
        "first_day": start,
        "last_day": end,
        "subject": v["subject"],
        "body": cut(v["body"].as_str().unwrap_or(""), 10_000).0,
        "reply_interval_hours": v["reply_interval_hours"],
    });
    let summary = if enabled { "The vacation reply is on." } else { "The vacation reply is off." };
    Ok(ToolOutput { text: user_configured(summary, &data), count: Some(1), detail: None })
}

/// A condition in words: `from contains "bob"`.
pub(super) fn condition_text(c: &Value) -> String {
    let field = c["field"].as_str().unwrap_or("");
    let op = c["op"].as_str().unwrap_or("").replace('_', " ");
    let value = c["value"].as_str().unwrap_or("");
    match field {
        "has_attachment" => "has an attachment".to_string(),
        "is_reply" => "is a reply".to_string(),
        "size" => format!("size {op} {value} bytes"),
        _ => format!("{} {op} {:?}", field.replace('_', " "), value),
    }
}

/// An action in words: `move to "Work"`, `tag "Receipts"`.
pub(super) fn action_text(a: &Value, tags: &HashMap<String, String>) -> String {
    let value = a["action_value"].as_str().unwrap_or("");
    match a["action_type"].as_str().unwrap_or("") {
        "move" => format!("move to {value:?}"),
        "tag" => format!("tag {:?}", tags.get(value).map_or(value, String::as_str)),
        "forward" => format!("forward to {value}"),
        "mark_read" => "mark read".to_string(),
        "mark_starred" => "mark starred".to_string(),
        "delete" => "delete".to_string(),
        other if value.is_empty() => other.replace('_', " "),
        other => format!("{} {value:?}", other.replace('_', " ")),
    }
}

pub(super) async fn list_filters(ctx: &ToolCtx) -> Result<ToolOutput, ToolError> {
    let s = &ctx.services;
    // Rules on the mail server (ManageSieve) are read with the mail login.
    if crate::sieve::server_mode(&s.config) && ctx.session.password.is_empty() {
        return Err(super::super::NO_LOGIN.into());
    }
    let v = answer(
        routes::filters::list_filters_handler(Extension(ctx.session.clone()), Extension(s.config.clone()), Extension(s.db_pool_manager.clone())).await,
    )
    .await?;
    let tags: HashMap<String, String> = user_db(ctx, db::tags::list_tags).await?.into_iter().map(|t| (t.id, t.name)).collect();
    let mut rules: Vec<Value> = v["rules"].as_array().cloned().unwrap_or_default();
    rules.sort_by_key(|r| r["priority"].as_i64().unwrap_or(0));
    let rows: Vec<Value> = rules
        .iter()
        .map(|r| {
            let list = |k: &str| r[k].as_array().cloned().unwrap_or_default();
            let mut row = json!({
                "id": r["id"],
                "name": r["name"],
                "enabled": r["enabled"],
                "match": if r["match_mode"].as_str() == Some("any") { "any" } else { "all" },
                "conditions": list("conditions").iter().map(condition_text).collect::<Vec<_>>(),
                "actions": list("actions").iter().map(|a| action_text(a, &tags)).collect::<Vec<_>>(),
                "stop_after": r["stop_processing"],
                "agent": r["agent"].as_bool().unwrap_or(false),
            });
            if let Some(raw) = r["raw"].as_str() {
                row["sieve"] = json!(cut(raw, 4000).0);
                row["conditions"] = json!([]);
                row["actions"] = json!([]);
            }
            row
        })
        .collect();
    let count = rows.len();
    let data = json!({ "where": if v["source"] == "sieve" { "mail server (Sieve)" } else { "Rave" }, "filters": rows });
    Ok(ToolOutput { text: user_configured(&format!("{count} filters, in the order they run."), &data), count: Some(count as i64), detail: None })
}

pub(super) async fn list_tags(ctx: &ToolCtx) -> Result<ToolOutput, ToolError> {
    let v = answer(routes::tags::list_tags_handler(Extension(ctx.session.clone()), Extension(ctx.services.db_pool_manager.clone())).await).await?;
    let rows: Vec<Value> = v["tags"]
        .as_array()
        .map(|t| t.iter().map(|t| json!({ "name": t["name"], "color": t["color"], "messages": t["message_count"], "unread": t["unread_count"] })).collect())
        .unwrap_or_default();
    let count = rows.len();
    Ok(ToolOutput { text: user_configured(&format!("{count} tags."), &json!({ "tags": rows })), count: Some(count as i64), detail: None })
}
