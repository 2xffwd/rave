//! Task events (docs/webhooks.md "Task events"): the changes the task store
//! noted (`crate::tasks::hooks`) become `task.created`, `task.updated`,
//! `task.completed` and `task.deleted` once the user's tasks have been quiet
//! for [`TASK_QUIET`] (at most [`TASK_MAX_WAIT`] after the first change).
//!
//! Storms: a batch of more than [`TASK_BURST`] events for a hook goes as one
//! [`EVENT_TASK_MANY`] (`reason: burst`); a hook gets at most
//! [`TASK_PER_MINUTE`] task events a minute, and what comes beyond that in
//! the minute goes as one [`EVENT_TASK_MANY`] when the minute is over
//! (`reason: rate`). The first load of a list or board and sharing a list
//! give no events at all (`tasks::hooks::Actor::Quiet`).

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{
    EVENT_TASK_COMPLETED, EVENT_TASK_CREATED, EVENT_TASK_DELETED, EVENT_TASK_MANY, EVENT_TASK_UPDATED, HookOptions, TASK_EVENTS, Webhooks, clip, global,
    new_event_id, now, rfc3339,
};
use crate::db;
use crate::tasks::hooks::{Kind, ListRef, TaskChange};

/// Changes go out once the user's tasks were this long without a change…
pub const TASK_QUIET: Duration = Duration::from_secs(2);
/// …or this long after the first one.
pub const TASK_MAX_WAIT: Duration = Duration::from_secs(10);
/// More events than this for one hook in one batch: one summary instead.
pub const TASK_BURST: usize = 20;
/// Task events per hook a minute (a summary counts as one).
pub const TASK_PER_MINUTE: u32 = 60;
const WINDOW_SECS: i64 = 60;
/// Lists named in a summary.
const SUMMARY_LISTS: usize = 20;
const MAX_TITLE_CHARS: usize = 300;
const MAX_NOTES_CHARS: usize = 8_000;

/// A task was noted on this connection's database: its user's changes go
/// out after the next quiet moment. Called by `tasks::hooks::touch`.
pub fn task_touched(conn: &rusqlite::Connection) {
    let Some(svc) = global() else { return };
    let Some(user) = conn.path().and_then(|p| Path::new(p).parent()?.file_name()?.to_str().map(str::to_string)) else { return };
    if !db::pool::valid_user_hash(&user) {
        return;
    }
    svc.task_touched_by(&user);
}

/// What did not fit in a minute (or a batch), summed up.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Summary {
    pub count: u32,
    pub events: BTreeMap<&'static str, u32>,
    /// By list id: the list and its count.
    pub lists: BTreeMap<i64, (ListRef, u32)>,
    pub from: i64,
    pub until: i64,
}

impl Summary {
    fn add(&mut self, event: &'static str, c: &TaskChange) {
        if self.count == 0 {
            self.from = c.at;
        }
        self.count += 1;
        self.from = self.from.min(c.at);
        self.until = self.until.max(c.at);
        *self.events.entry(event).or_default() += 1;
        self.lists.entry(c.list.id).or_insert_with(|| (c.list.clone(), 0)).1 += 1;
    }
}

/// A hook's task events in the current minute.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Window {
    pub start: i64,
    pub sent: u32,
    pub held: Summary,
}

/// What goes to a hook.
#[derive(Debug, Clone, PartialEq)]
pub enum Out<'a> {
    One(&'static str, &'a TaskChange),
    /// A summary, and why: burst | rate.
    Many(Summary, &'static str),
}

/// The event a hook gets for a change, if any: a completion is
/// `task.completed`, or `task.updated` for a hook that takes only that.
pub fn event_for(events: &str, c: &TaskChange) -> Option<&'static str> {
    let has = |e: &str| events.split_whitespace().any(|x| x == e);
    match c.kind {
        Kind::Created => has(EVENT_TASK_CREATED).then_some(EVENT_TASK_CREATED),
        Kind::Deleted => has(EVENT_TASK_DELETED).then_some(EVENT_TASK_DELETED),
        Kind::Updated => has(EVENT_TASK_UPDATED).then_some(EVENT_TASK_UPDATED),
        Kind::Completed if has(EVENT_TASK_COMPLETED) => Some(EVENT_TASK_COMPLETED),
        Kind::Completed => has(EVENT_TASK_UPDATED).then_some(EVENT_TASK_UPDATED),
    }
}

/// What a batch sends to one hook, given its minute so far (updated).
pub fn plan<'a>(w: &mut Window, now: i64, batch: Vec<(&'static str, &'a TaskChange)>) -> Vec<Out<'a>> {
    let mut out = Vec::new();
    if now - w.start >= WINDOW_SECS {
        if w.held.count > 0 {
            out.push(Out::Many(std::mem::take(&mut w.held), "rate"));
        }
        w.start = now;
        w.sent = u32::from(!out.is_empty());
    }
    if batch.len() > TASK_BURST {
        let mut s = Summary::default();
        for (e, c) in &batch {
            s.add(e, c);
        }
        if w.sent < TASK_PER_MINUTE {
            w.sent += 1;
            out.push(Out::Many(s, "burst"));
        } else {
            for (e, c) in batch {
                w.held.add(e, c);
            }
        }
        return out;
    }
    for (e, c) in batch {
        if w.sent < TASK_PER_MINUTE {
            w.sent += 1;
            out.push(Out::One(e, c));
        } else {
            w.held.add(e, c);
        }
    }
    out
}

fn path_of(list: i64, task: Option<&str>) -> String {
    match task {
        Some(t) => format!("#/tasks/{list}/{t}"),
        None => format!("#/tasks/{list}"),
    }
}

fn link(opts: &HookOptions, path: &str) -> Option<String> {
    opts.app_url.as_deref().map(|base| format!("{base}{path}"))
}

/// A task's fields as an event shows them.
fn task_json(c: &TaskChange, opts: &HookOptions) -> Value {
    let t = &c.task;
    // A deleted task cannot be opened: its list can.
    let path = path_of(c.list.id, (c.kind != Kind::Deleted).then_some(c.task_id.as_str()));
    let mut v = json!({
        "id": c.task_id,
        "title": clip(&t.title, MAX_TITLE_CHARS),
        "column": c.column,
        "assignees": t.assignees,
        "labels": t.labels,
        "milestone": t.milestone,
        "links": t.links,
        "due": t.due,
        "due_all_day": t.due_all_day,
        "priority": t.priority,
        "completed": t.completed,
        "archived": t.archived,
        "path": path,
        "url": link(opts, &path),
    });
    if opts.task_notes {
        v["notes"] = json!(clip(&t.notes, MAX_NOTES_CHARS));
    }
    v
}

/// The previous values of what changed.
fn previous_json(c: &TaskChange, opts: &HookOptions) -> Value {
    let Some(p) = &c.previous else { return Value::Null };
    let mut v = serde_json::Map::new();
    for f in &c.changes {
        match *f {
            "title" => {
                v.insert("title".into(), json!(clip(&p.title, MAX_TITLE_CHARS)));
            }
            "notes" if opts.task_notes => {
                v.insert("notes".into(), json!(clip(&p.notes, MAX_NOTES_CHARS)));
            }
            "due" => {
                v.insert("due".into(), json!(p.due));
                v.insert("due_all_day".into(), json!(p.due_all_day));
            }
            "priority" => {
                v.insert("priority".into(), json!(p.priority));
            }
            "column" => {
                v.insert("column".into(), json!(c.previous_column));
            }
            "assignees" => {
                v.insert("assignees".into(), json!(p.assignees));
            }
            "labels" => {
                v.insert("labels".into(), json!(p.labels));
            }
            "milestone" => {
                v.insert("milestone".into(), json!(p.milestone));
            }
            "links" => {
                v.insert("links".into(), json!(p.links));
            }
            "completed" => {
                v.insert("completed".into(), json!(p.completed));
            }
            "archived" => {
                v.insert("archived".into(), json!(p.archived));
            }
            "list" => {
                v.insert("list_id".into(), json!(p.list_id));
            }
            _ => {}
        }
    }
    Value::Object(v)
}

pub fn task_payload(id: &str, sent_at: i64, login: &str, hook: &str, event: &str, c: &TaskChange, opts: &HookOptions) -> Value {
    json!({
        "event": event,
        "id": id,
        "sent_at": rfc3339(sent_at),
        "login": login,
        "by": c.by,
        "changed_at": rfc3339(c.at),
        "list": c.list,
        "task": task_json(c, opts),
        "changes": c.changes,
        "previous": previous_json(c, opts),
        "hook": hook,
    })
}

pub fn summary_payload(id: &str, sent_at: i64, login: &str, hook: &str, s: &Summary, reason: &str, opts: &HookOptions) -> Value {
    let mut lists: Vec<&(ListRef, u32)> = s.lists.values().collect();
    lists.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.id.cmp(&b.0.id)));
    let lists: Vec<Value> = lists
        .into_iter()
        .take(SUMMARY_LISTS)
        .map(|(l, n)| {
            let path = path_of(l.id, None);
            json!({ "id": l.id, "name": l.name, "kind": l.kind, "count": n, "path": path, "url": link(opts, &path) })
        })
        .collect();
    json!({
        "event": EVENT_TASK_MANY,
        "id": id,
        "sent_at": rfc3339(sent_at),
        "login": login,
        "reason": reason,
        "count": s.count,
        "events": s.events,
        "lists": lists,
        "more_lists": s.lists.len() > SUMMARY_LISTS,
        "from": rfc3339(s.from),
        "until": rfc3339(s.until),
        "hook": hook,
    })
}

impl Webhooks {
    pub(super) fn task_touched_by(&self, user: &str) {
        let at = Instant::now();
        self.task_pending
            .lock()
            .unwrap()
            .entry(user.to_string())
            .and_modify(|e| {
                e.1 = at;
                e.2 = false;
            })
            .or_insert((at, at, false));
    }

    /// Turn the noted task changes of users who have been quiet into
    /// events, and send what a full minute held back (`all`: every user
    /// with changes, now).
    pub async fn drain_tasks(self: &Arc<Self>, all: bool) {
        let (mut users, again): (Vec<String>, Vec<String>) = {
            let mut pending = self.task_pending.lock().unwrap();
            let due: Vec<(String, bool)> = pending
                .iter()
                .filter(|(_, (first, last, _))| all || last.elapsed() >= TASK_QUIET || first.elapsed() >= TASK_MAX_WAIT)
                .map(|(u, (_, _, recheck))| (u.clone(), *recheck))
                .collect();
            for (u, _) in &due {
                pending.remove(u);
            }
            let again = due.iter().filter(|(_, recheck)| !recheck).map(|(u, _)| u.clone()).collect();
            (due.into_iter().map(|(u, _)| u).collect(), again)
        };
        let at = now();
        {
            let windows = self.task_windows.lock().unwrap();
            for ((u, _), w) in windows.iter() {
                if w.held.count > 0 && at - w.start >= WINDOW_SECS && !users.contains(u) {
                    users.push(u.clone());
                }
            }
        }
        for user in users {
            self.drain_user(&user).await;
        }
        // Look once more a moment later: a change noted in a transaction
        // that had not committed yet was not there to take.
        let at = Instant::now();
        let mut pending = self.task_pending.lock().unwrap();
        for u in again {
            pending.entry(u).or_insert((at, at, true));
        }
    }

    async fn drain_user(self: &Arc<Self>, user: &str) {
        let hash = user.to_string();
        let login = db::server::with_server_db(&self.server_db, move |c| db::server::logins_for_hash(c, &hash))
            .await
            .ok()
            .and_then(|l| l.into_iter().next())
            .unwrap_or_default();
        let this = Arc::clone(self);
        let owner = user.to_string();
        let res = db::pool::with_user_db(&self.pool, user, move |c| {
            // Taking the changes and queueing their deliveries commit together:
            // a failed enqueue leaves the changes to be taken again. The hooks'
            // windows move on only once it has.
            let mut staged: HashMap<(String, String), Window> = HashMap::new();
            let queued = db::write_atomic(c, |c| drain_in(c, &this, &owner, &login, &mut staged))?;
            this.task_windows.lock().unwrap().extend(staged);
            Ok(queued)
        })
        .await;
        match res {
            Ok(0) => {}
            Ok(_) => {
                self.pending.lock().unwrap().insert(user.to_string());
                self.wake.notify_one();
            }
            Err(e) => tracing::warn!(error = %e, "Webhooks: could not queue task events"),
        }
    }
}

/// A user's noted task changes taken and queued for their hooks, in the
/// caller's transaction; the hooks' windows as they become go to `staged`.
fn drain_in(c: &rusqlite::Connection, this: &Webhooks, owner: &str, login: &str, staged: &mut HashMap<(String, String), Window>) -> Result<usize, String> {
    let changes = crate::tasks::hooks::take(c)?;
    let hooks: Vec<db::webhooks::Hook> = db::webhooks::list(c)?.into_iter().filter(|h| h.enabled && TASK_EVENTS.iter().any(|e| h.has_event(e))).collect();
    let at = now();
    // One event id per change, the same for every hook that gets it.
    let ids: Vec<String> = changes.iter().map(|_| new_event_id()).collect();
    let mut queued = 0usize;
    for h in &hooks {
        let opts = HookOptions::parse(&h.options);
        let batch: Vec<(&'static str, &TaskChange)> = changes.iter().filter_map(|ch| event_for(&h.events, ch).map(|e| (e, ch))).collect();
        let outs = {
            let key = (owner.to_string(), h.id.clone());
            let w = match staged.entry(key.clone()) {
                std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                std::collections::hash_map::Entry::Vacant(e) => e.insert(this.task_windows.lock().unwrap().get(&key).cloned().unwrap_or(Window { start: at, ..Window::default() })),
            };
            plan(w, at, batch)
        };
        for o in outs {
            let (event_id, event, body) = match o {
                Out::One(event, ch) => {
                    let i = changes.iter().position(|x| std::ptr::eq(x, ch)).unwrap_or(0);
                    (ids[i].clone(), event, task_payload(&ids[i], at, &login, &h.id, event, ch, &opts))
                }
                Out::Many(s, reason) => {
                    let id = new_event_id();
                    let body = summary_payload(&id, at, &login, &h.id, &s, reason, &opts);
                    (id, EVENT_TASK_MANY, body)
                }
            };
            let body = body.to_string();
            let dedupe = format!("task:{event_id}");
            let delivery = new_event_id();
            let e = db::webhooks::NewEvent {
                hook_id: &h.id,
                event_id: &event_id,
                delivery_id: &delivery,
                event_type: event,
                dedupe_key: &dedupe,
                body: body.as_bytes(),
                now: at,
            };
            if db::webhooks::enqueue(c, &e)? {
                queued += 1;
            }
        }
    }
    Ok(queued)
}

#[cfg(test)]
#[path = "tasks_tests.rs"]
mod tests;
