//! Filter tools (`filters.write`): agents make filters that file and tag
//! (move to a folder, tag, mark read, star), never ones that forward,
//! reply, discard or reject, so a token cannot send mail out or destroy it
//! through a filter. They run the filter routes as the agent
//! (`routes::filters::Writer::Agent`), so the filters land where the web's
//! do (Rave's database pushed to ManageSieve, or the server's Sieve script)
//! and are marked as an agent's; agents change or delete only those.

use std::collections::HashMap;

use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::settings::{action_text, condition_text};
use super::{ToolCtx, ToolDef, ToolError, ToolOutput, answer, folders, user_db};
use crate::auth::app_tokens::SCOPE_FILTERS_WRITE;
use crate::db;
use crate::db::filters::{CreateFilterRule, FilterAction, FilterCondition, UpdateFilterRule};
use crate::routes::filters::{CreateBody, MAX_AGENT_FILTERS, UpdateBody, Writer};

/// Most conditions in an agent's filter.
const MAX_CONDITIONS: usize = 20;
/// Most tags one agent's filter sets.
const MAX_TAGS: usize = 10;
/// Longest filter name.
const MAX_NAME: usize = 100;
/// Longest condition value.
const MAX_VALUE: usize = 500;

const STRING_FIELDS: &[&str] = &["from", "to", "cc", "subject", "body", "subject_or_body"];
const STRING_OPS: &[&str] = &["contains", "not_contains", "equals", "not_equals", "starts_with", "ends_with", "matches_regex"];
const ADDRESS_OPS: &[&str] = &["domain_contains", "domain_equals"];
const ACTION_KEYS: &[&str] = &["move_to", "tags", "mark_read", "star"];

const REFUSED_ACTIONS: &str = "Agents' filters can only file and tag: move_to (a folder), tags, mark_read and star. \
Forwarding, redirecting, replies (vacation), deleting, discarding and rejecting are never available to agents; the \
user sets those up in Rave's settings.";

fn condition_schema() -> Value {
    json!({ "type": "array", "minItems": 1, "maxItems": MAX_CONDITIONS, "items": { "type": "object", "properties": {
        "field": { "type": "string", "enum": ["from", "to", "cc", "subject", "body", "subject_or_body", "has_attachment", "is_reply", "size"] },
        "op": { "type": "string", "description": "from/to/cc/subject/body/subject_or_body: contains, not_contains, equals, not_equals, \
starts_with, ends_with, matches_regex; from/to/cc also domain_contains, domain_equals; size: greater_than, less_than; \
has_attachment and is_reply take none" },
        "value": { "type": ["string", "integer"], "description": "Text to match (case ignored), or bytes for size" }
    }, "required": ["field"] } })
}

fn actions_schema() -> Value {
    json!({ "type": "object", "description": "What the filter does; at least one", "properties": {
        "move_to": { "type": "string", "description": "Folder to file into, as list_folders names it (not the trash)" },
        "tags": { "type": "array", "items": { "type": "string" }, "maxItems": MAX_TAGS, "description": "Names of existing tags (list_tags)" },
        "mark_read": { "type": "boolean" },
        "star": { "type": "boolean" }
    }, "additionalProperties": false })
}

pub(super) const CREATE: ToolDef = ToolDef {
    name: "create_filter",
    title: "Create a filter",
    scope: SCOPE_FILTERS_WRITE,
    needs_login: false,
    read_only: false,
    description: "Create a mail filter that files and tags new mail: conditions (all or any must match) and actions \
move_to (a folder), tags, mark_read and star. Nothing else: agents' filters never forward, reply, delete or reject. \
The filter runs after the user's own filters and is marked as made by an agent; list_filters shows it with \
agent: true. Folders and tags must exist (list_folders, list_tags). Only when the user has asked for the filter.",
    schema: || {
        json!({ "type": "object", "properties": {
            "name": { "type": "string", "maxLength": MAX_NAME },
            "conditions": condition_schema(),
            "match": { "type": "string", "enum": ["all", "any"], "default": "all" },
            "actions": actions_schema(),
            "stop": { "type": "boolean", "default": false, "description": "Stop: no later filter runs on a message this one matched" },
            "enabled": { "type": "boolean", "default": true }
        }, "required": ["name", "conditions", "actions"] })
    },
};

pub(super) const UPDATE: ToolDef = ToolDef {
    name: "update_filter",
    title: "Change a filter",
    scope: SCOPE_FILTERS_WRITE,
    needs_login: false,
    read_only: false,
    description: "Change a filter an agent made (filter_id from list_filters, where it has agent: true); the user's \
own filters are refused. Only the fields given change; conditions or actions given replace all of them. The same \
limits as create_filter. Filters kept on the mail server have ids by position: list the filters again just before \
changing one.",
    schema: || {
        json!({ "type": "object", "properties": {
            "filter_id": { "type": "string" },
            "name": { "type": "string", "maxLength": MAX_NAME },
            "conditions": condition_schema(),
            "match": { "type": "string", "enum": ["all", "any"] },
            "actions": actions_schema(),
            "stop": { "type": "boolean" },
            "enabled": { "type": "boolean" }
        }, "required": ["filter_id"] })
    },
};

pub(super) const DELETE: ToolDef = ToolDef {
    name: "delete_filter",
    title: "Delete a filter",
    scope: SCOPE_FILTERS_WRITE,
    needs_login: false,
    read_only: false,
    description: "Delete a filter an agent made (filter_id from list_filters, where it has agent: true); the user's own \
filters are refused. Mail it already filed stays where it is.",
    schema: || json!({ "type": "object", "properties": { "filter_id": { "type": "string" } }, "required": ["filter_id"] }),
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ConditionArg {
    field: String,
    #[serde(default)]
    op: Option<String>,
    #[serde(default)]
    value: Option<Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CreateArgs {
    name: String,
    conditions: Vec<ConditionArg>,
    #[serde(default, rename = "match")]
    match_mode: Option<String>,
    actions: Map<String, Value>,
    #[serde(default)]
    stop: bool,
    #[serde(default)]
    enabled: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct UpdateArgs {
    filter_id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    conditions: Option<Vec<ConditionArg>>,
    #[serde(default, rename = "match")]
    match_mode: Option<String>,
    #[serde(default)]
    actions: Option<Map<String, Value>>,
    #[serde(default)]
    stop: Option<bool>,
    #[serde(default)]
    enabled: Option<bool>,
}

#[derive(Deserialize)]
pub(super) struct DeleteArgs {
    filter_id: String,
}

/// Filters on the mail server are read and written with the mail login, and so
/// are Rave's own when it pushes them to ManageSieve (SIEVE_HOST): without the
/// login the server's copy would fall behind.
fn check_login(ctx: &ToolCtx) -> Result<(), ToolError> {
    if ctx.services.config.sieve_host.is_some() && ctx.session.password.is_empty() {
        return Err(super::super::NO_LOGIN.into());
    }
    Ok(())
}

fn check_name(name: &str) -> Result<String, ToolError> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME || name.chars().any(char::is_control) {
        return Err(format!("Give the filter a name of 1 to {MAX_NAME} characters on one line").into());
    }
    Ok(name.to_string())
}

fn check_match(m: Option<String>) -> Result<Option<String>, ToolError> {
    match m.as_deref() {
        None => Ok(None),
        Some("all" | "any") => Ok(m),
        Some(other) => Err(format!("match is \"all\" or \"any\", not \"{other}\"").into()),
    }
}

/// The conditions as the filter editor stores them, checked as it allows them.
pub(super) fn conditions(args: Vec<ConditionArg>) -> Result<Vec<FilterCondition>, ToolError> {
    if args.is_empty() || args.len() > MAX_CONDITIONS {
        return Err(format!("Give 1 to {MAX_CONDITIONS} conditions").into());
    }
    args.into_iter()
        .map(|c| {
            let field = c.field.trim().to_ascii_lowercase();
            let op = c.op.unwrap_or_default().trim().to_ascii_lowercase();
            let value = match c.value {
                None | Some(Value::Null) => String::new(),
                Some(Value::String(s)) => s.trim().to_string(),
                Some(Value::Number(n)) => n.to_string(),
                Some(_) => return Err(ToolError::from(format!("The value of a \"{field}\" condition is text or a number"))),
            };
            if value.chars().count() > MAX_VALUE || value.chars().any(char::is_control) {
                return Err(format!("A condition's value is one line of at most {MAX_VALUE} characters").into());
            }
            match field.as_str() {
                "has_attachment" | "is_reply" => Ok(FilterCondition { field, op: String::new(), value: String::new() }),
                "size" => {
                    if !matches!(op.as_str(), "greater_than" | "less_than") {
                        return Err("A size condition's op is greater_than or less_than".into());
                    }
                    if value.parse::<u32>().is_err() {
                        return Err("A size condition's value is a number of bytes".into());
                    }
                    Ok(FilterCondition { field, op, value })
                }
                f if STRING_FIELDS.contains(&f) => {
                    let address = matches!(f, "from" | "to" | "cc");
                    if !(STRING_OPS.contains(&op.as_str()) || address && ADDRESS_OPS.contains(&op.as_str())) {
                        let ops = if address { [STRING_OPS, ADDRESS_OPS].concat() } else { STRING_OPS.to_vec() };
                        return Err(format!("A \"{f}\" condition's op is one of: {}", ops.join(", ")).into());
                    }
                    if value.is_empty() {
                        return Err(format!("A \"{f}\" condition needs a value").into());
                    }
                    if op == "matches_regex" && regex::Regex::new(&value).is_err() {
                        return Err("The value of a matches_regex condition is not a valid regular expression".into());
                    }
                    Ok(FilterCondition { field, op, value })
                }
                other => Err(format!("\"{other}\" is not a condition field; use from, to, cc, subject, body, subject_or_body, has_attachment, is_reply or size").into()),
            }
        })
        .collect()
}

/// The actions as the filter editor stores them (tags by id, the move last as
/// the web's editor runs it), after checking that each is a filing or tagging
/// action and that its folder and tags exist.
async fn actions(ctx: &ToolCtx, a: Map<String, Value>) -> Result<Vec<FilterAction>, ToolError> {
    if let Some(bad) = a.keys().find(|k| !ACTION_KEYS.contains(&k.as_str())) {
        return Err(format!("\"{}\" is not allowed. {REFUSED_ACTIONS}", super::cut(bad, 40).0).into());
    }
    let flag = |k: &str| -> Result<bool, ToolError> {
        match a.get(k) {
            None | Some(Value::Null) => Ok(false),
            Some(Value::Bool(b)) => Ok(*b),
            Some(_) => Err(format!("{k} is true or false").into()),
        }
    };
    let (mark_read, star) = (flag("mark_read")?, flag("star")?);
    let tag_names: Vec<String> = match a.get("tags") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(t)) => t.iter().map(|v| v.as_str().map(|s| s.trim().to_string()).ok_or("tags are tag names")).collect::<Result<_, _>>()?,
        Some(_) => return Err("tags is a list of tag names".into()),
    };
    if tag_names.len() > MAX_TAGS {
        return Err(format!("At most {MAX_TAGS} tags").into());
    }
    let move_to = match a.get("move_to") {
        None | Some(Value::Null) => None,
        Some(Value::String(f)) if !f.trim().is_empty() => Some(f.trim().to_string()),
        Some(_) => return Err("move_to is a folder name".into()),
    };

    let mut out = Vec::new();
    if !tag_names.is_empty() {
        let all = user_db(ctx, db::tags::list_tags).await?;
        for name in &tag_names {
            let tag = all.iter().find(|t| t.name.eq_ignore_ascii_case(name)).ok_or_else(|| {
                let names: Vec<&str> = all.iter().map(|t| t.name.as_str()).collect();
                ToolError::from(format!("No tag named \"{}\"; the tags are: {}", super::cut(name, 60).0, names.join(", ")))
            })?;
            if !out.iter().any(|a: &FilterAction| a.action_value.as_deref() == Some(tag.id.as_str())) {
                out.push(FilterAction { action_type: "tag".into(), action_value: Some(tag.id.clone()) });
            }
        }
    }
    if mark_read {
        out.push(FilterAction { action_type: "mark_read".into(), action_value: None });
    }
    if star {
        out.push(FilterAction { action_type: "mark_starred".into(), action_value: None });
    }
    if let Some(folder) = move_to {
        let all = folders(ctx).await?;
        let f = all
            .iter()
            .find(|f| f.name == folder)
            .ok_or_else(|| ToolError::from(format!("No folder named \"{}\"; list_folders gives the names", super::cut(&folder, 100).0)))?;
        if crate::folder_kind::is_trash(&f.name, &f.flags) {
            return Err("A filter cannot file mail into the trash: that would delete it. Choose another folder.".into());
        }
        out.push(FilterAction { action_type: "move".into(), action_value: Some(folder) });
    }
    if out.is_empty() {
        return Err("Give at least one action: move_to, tags, mark_read or star".into());
    }
    Ok(out)
}

/// The filter in words, for the answer and the audit log.
async fn summary(ctx: &ToolCtx, rule: &Value) -> Result<Value, ToolError> {
    let tags: HashMap<String, String> = user_db(ctx, db::tags::list_tags).await?.into_iter().map(|t| (t.id, t.name)).collect();
    let list = |k: &str| rule[k].as_array().cloned().unwrap_or_default();
    Ok(json!({
        "id": rule["id"],
        "name": rule["name"],
        "enabled": rule["enabled"],
        "match": if rule["match_mode"].as_str() == Some("any") { "any" } else { "all" },
        "conditions": list("conditions").iter().map(condition_text).collect::<Vec<_>>(),
        "actions": list("actions").iter().map(|a| action_text(a, &tags)).collect::<Vec<_>>(),
        "stop_after": rule["stop_processing"],
        "agent": true,
    }))
}

pub(super) async fn create_filter(ctx: &ToolCtx, a: CreateArgs) -> Result<ToolOutput, ToolError> {
    check_login(ctx)?;
    let name = check_name(&a.name)?;
    let match_mode = check_match(a.match_mode)?.unwrap_or_else(|| "all".into());
    let conditions = conditions(a.conditions)?;
    let actions = actions(ctx, a.actions).await?;
    let rule = CreateFilterRule { name, enabled: a.enabled.unwrap_or(true), priority: 0, conditions, match_mode, actions, stop_processing: a.stop };
    let s = &ctx.services;
    let v = answer(
        crate::routes::filters::create_filter(&ctx.session, &s.config, &s.db_pool_manager, CreateBody { rule, raw: None, first: false }, Writer::Agent).await,
    )
    .await?;
    let made = summary(ctx, &v).await?;
    Ok(ToolOutput {
        text: format!("Filter created; it runs after the user's own filters (at most {MAX_AGENT_FILTERS} made by agents).\n{made}"),
        count: Some(1),
        detail: Some(made),
    })
}

pub(super) async fn update_filter(ctx: &ToolCtx, a: UpdateArgs) -> Result<ToolOutput, ToolError> {
    check_login(ctx)?;
    let name = a.name.as_deref().map(check_name).transpose()?;
    let match_mode = check_match(a.match_mode)?;
    let conditions = a.conditions.map(conditions).transpose()?;
    let actions = match a.actions {
        Some(m) => Some(actions(ctx, m).await?),
        None => None,
    };
    if name.is_none() && match_mode.is_none() && conditions.is_none() && actions.is_none() && a.stop.is_none() && a.enabled.is_none() {
        return Err("Nothing to change: give name, conditions, match, actions, stop or enabled".into());
    }
    let rule = UpdateFilterRule { name, enabled: a.enabled, priority: None, conditions, match_mode, actions, stop_processing: a.stop };
    let s = &ctx.services;
    let v = answer(
        crate::routes::filters::update_filter(&ctx.session, &s.config, &s.db_pool_manager, a.filter_id, UpdateBody { rule, raw: None, version: None }, Writer::Agent)
            .await,
    )
    .await?;
    let changed = summary(ctx, &v).await?;
    Ok(ToolOutput { text: format!("Filter changed.\n{changed}"), count: Some(1), detail: Some(changed) })
}

pub(super) async fn delete_filter(ctx: &ToolCtx, a: DeleteArgs) -> Result<ToolOutput, ToolError> {
    check_login(ctx)?;
    let s = &ctx.services;
    let id = a.filter_id.clone();
    answer(crate::routes::filters::delete_filter(&ctx.session, &s.config, &s.db_pool_manager, a.filter_id, None, Writer::Agent).await).await?;
    Ok(ToolOutput { text: json!({ "deleted": id }).to_string(), count: Some(1), detail: Some(json!({ "id": id })) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cond(field: &str, op: Option<&str>, value: Option<Value>) -> ConditionArg {
        ConditionArg { field: field.into(), op: op.map(Into::into), value }
    }

    #[test]
    fn conditions_are_checked_as_the_editor_allows_them() {
        let ok = conditions(vec![
            cond("From", Some("contains"), Some(json!(" shop@example.com "))),
            cond("has_attachment", Some("whatever"), Some(json!("x"))),
            cond("size", Some("greater_than"), Some(json!(100000))),
            cond("to", Some("domain_equals"), Some(json!("example.com"))),
        ])
        .unwrap();
        assert_eq!((ok[0].field.as_str(), ok[0].value.as_str()), ("from", "shop@example.com"));
        assert_eq!((ok[1].op.as_str(), ok[1].value.as_str()), ("", ""));
        assert_eq!(ok[2].value, "100000");
        assert!(conditions(vec![]).is_err(), "at least one: a filter on every message is not filing");
        assert!(conditions(vec![cond("subject", Some("domain_equals"), Some(json!("x")))]).is_err());
        assert!(conditions(vec![cond("subject", Some("contains"), None)]).is_err());
        assert!(conditions(vec![cond("header", Some("contains"), Some(json!("x")))]).is_err());
        assert!(conditions(vec![cond("size", Some("equals"), Some(json!("10")))]).is_err());
        assert!(conditions(vec![cond("subject", Some("matches_regex"), Some(json!("(")))]).is_err());
        assert!(conditions(vec![cond("subject", Some("contains"), Some(json!("a\nb")))]).is_err());
    }
}
