//! Contacts of different address books linked as one person in Rave
//! (Contacts → Duplicates, *Link as one person*; docs/design/contact-merge.md
//! §5.3, phase 3).
//!
//! A Google contact and an iCloud contact of the same person, or two CardDAV
//! accounts' cards, are not merged: merging would mean deleting a contact in
//! another account (perhaps a shared or read-only book). They are linked
//! instead: nothing is written to either address book; the list shows the
//! person once (its *primary* member's name and photo), its card shows every
//! member with where it is kept, and each member is still edited in its own
//! book. Unlinking, or undoing the link, only deletes rows here.
//!
//! Members are named by contact id (`contact_person_members`, V120). An
//! address book's contacts keep their ids while the book is switched off and
//! on (`card_contact_ids`, V116), so a link outlives that; a member whose
//! contact is not there meanwhile is ignored, and a person with fewer than two
//! members there is shown as an ordinary contact.
//!
//! Every link is logged in the merge log (`contact_merges`, `kind` 'link')
//! with the members' memberships as they were, so it can be undone on its own
//! for 30 days, also one made by *Merge all likely* or *Merge selected*.

use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::duplicates;
use super::merge::{self, UndoError, Undone, KEEP_SECS};
use crate::db;
use crate::db::contacts::{Contact, PersonRef};

#[derive(Debug, PartialEq, Eq)]
pub enum LinkError {
    /// A member changed or went since the preview: review again.
    Stale,
    /// Not contacts of two or more places (those are merged, not linked).
    NotLinkable,
    Invalid(String),
    Db(String),
}

impl From<String> for LinkError {
    fn from(e: String) -> Self {
        LinkError::Db(e)
    }
}

fn sql(e: rusqlite::Error) -> String {
    e.to_string()
}

/// What to link: the members (contact ids), the one the person is shown as
/// (empty: the suggested one), and the token of the preview the user saw.
#[derive(Debug, Clone, Deserialize)]
pub struct LinkInput {
    pub members: Vec<String>,
    #[serde(default)]
    pub primary: String,
    pub token: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Linked {
    /// The log row (`POST /api/contacts/merges/{id}/undo`).
    pub id: i64,
    pub person: String,
    /// The member the person is shown as.
    pub primary: Contact,
    /// Every member of the person now (also those linked before).
    pub members: Vec<String>,
}

/// A membership as stored: (member, person, is_primary).
pub(crate) type Row = (String, String, bool);

/// What a link log row's `before` holds: the memberships of every contact
/// the link touched, as they were.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Before {
    involved: Vec<String>,
    rows: Vec<Row>,
}

fn membership(conn: &Connection, member: &str) -> Result<Option<(String, bool)>, String> {
    conn.query_row("SELECT person_id, is_primary FROM contact_person_members WHERE member = ?1", [member], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()
        .map_err(sql)
}

fn members_of(conn: &Connection, person: &str) -> Result<Vec<Row>, String> {
    let mut st = conn.prepare("SELECT member, person_id, is_primary FROM contact_person_members WHERE person_id = ?1 ORDER BY is_primary DESC, member").map_err(sql)?;
    st.query_map([person], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(sql)?.collect::<Result<_, _>>().map_err(sql)
}

/// People without members go; a person whose primary went gets another.
fn tidy(conn: &Connection) -> Result<(), String> {
    conn.execute("DELETE FROM contact_people WHERE id NOT IN (SELECT person_id FROM contact_person_members)", []).map_err(sql)?;
    conn.execute(
        "UPDATE contact_person_members SET is_primary = 1 WHERE member IN (
           SELECT MIN(m.member) FROM contact_person_members m GROUP BY m.person_id
           HAVING SUM(m.is_primary) = 0)",
        [],
    )
    .map_err(sql)?;
    Ok(())
}

/// Write memberships back as `rows` has them for the contacts `involved`
/// (those of `involved` not in `rows`: in no person).
fn restore(conn: &Connection, involved: &[String], rows: &[Row], now: i64) -> Result<(), String> {
    for m in involved {
        conn.execute("DELETE FROM contact_person_members WHERE member = ?1", [m]).map_err(sql)?;
    }
    for (member, person, primary) in rows {
        conn.execute("INSERT OR IGNORE INTO contact_people (id, created_at) VALUES (?1, ?2)", params![person, now]).map_err(sql)?;
        // Another member made primary since: this one is not.
        let taken: bool = conn
            .query_row("SELECT EXISTS(SELECT 1 FROM contact_person_members WHERE person_id = ?1 AND is_primary = 1)", [person], |r| r.get(0))
            .map_err(sql)?;
        conn.execute(
            "INSERT OR REPLACE INTO contact_person_members (member, person_id, is_primary) VALUES (?1, ?2, ?3)",
            params![member, person, *primary && !taken],
        )
        .map_err(sql)?;
    }
    tidy(conn)
}

/// Whether contacts can be linked (rather than merged): they are kept in two
/// or more places, at least two of them address books (Google, CardDAV).
pub fn linkable(members: &[Contact]) -> bool {
    duplicates::plan(members).0 == Some("books")
}

/// Link contacts of different address books as one person (see the module
/// docs). Contacts already in a person bring theirs along: one person comes
/// out. `batch` names a bulk run. Nothing changes when it fails.
pub fn link(conn: &Connection, input: &LinkInput, batch: Option<&str>, now: i64) -> Result<Linked, LinkError> {
    let mut ids: Vec<String> = Vec::new();
    for m in &input.members {
        if !ids.contains(m) {
            ids.push(m.clone());
        }
    }
    if ids.len() < 2 || ids.len() > merge::MAX_MEMBERS || (!input.primary.is_empty() && !ids.contains(&input.primary)) {
        return Err(LinkError::Invalid(format!("Link 2 to {} contacts, one of them the one shown", merge::MAX_MEMBERS)));
    }
    let tx = crate::db::write_tx(conn).map_err(sql)?;
    let mut members = Vec::new();
    for id in &ids {
        members.push(db::contacts::get_contact(&tx, id)?.ok_or(LinkError::Stale)?);
    }
    if duplicates::token(&members) != input.token {
        return Err(LinkError::Stale);
    }
    if !linkable(&members) {
        return Err(LinkError::NotLinkable);
    }
    let primary = if input.primary.is_empty() { duplicates::default_survivor(&members) } else { input.primary.clone() };

    // The people the members are in already: one person comes out of them
    // all (the first one's, the primary's when it has one).
    let mut order = ids.clone();
    order.sort_by_key(|m| *m != primary);
    let mut people: Vec<String> = Vec::new();
    for m in &order {
        if let Some((p, _)) = membership(&tx, m)?
            && !people.contains(&p)
        {
            people.push(p);
        }
    }
    let mut before = Before::default();
    for p in &people {
        before.rows.extend(members_of(&tx, p)?);
    }
    let mut involved: Vec<String> = ids.clone();
    for (m, _, _) in &before.rows {
        if !involved.contains(m) {
            involved.push(m.clone());
        }
    }
    if involved.len() > merge::MAX_MEMBERS {
        return Err(LinkError::Invalid(format!("A person has at most {} contacts", merge::MAX_MEMBERS)));
    }
    before.involved = involved.clone();
    let person = people.first().cloned().unwrap_or_else(|| uuid::Uuid::new_v4().to_string());

    let rows: Vec<Row> = involved.iter().map(|m| (m.clone(), person.clone(), *m == primary)).collect();
    restore(&tx, &involved, &rows, now)?;
    for p in people.iter().skip(1) {
        tx.execute("DELETE FROM contact_people WHERE id = ?1", [p]).map_err(sql)?;
    }

    let after = json!({ "person": person, "members": involved, "primary": primary });
    tx.execute(
        "INSERT INTO contact_merges (batch, created_at, survivor, before, after, kind) VALUES (?1, ?2, ?3, ?4, ?5, 'link')",
        params![batch, now, primary, serde_json::to_string(&before).map_err(|e| e.to_string())?, after.to_string()],
    )
    .map_err(sql)?;
    let id = tx.last_insert_rowid();
    merge::prune_log(&tx, now)?;
    let shown = db::contacts::get_contact(&tx, &primary)?.ok_or(LinkError::Stale)?;
    tx.commit().map_err(sql)?;
    tracing::info!(link = id, members = involved.len(), "Contacts linked as one person");
    Ok(Linked { id, person, primary: shown, members: involved })
}

/// Undo link `id` (called by [`merge::undo`] for a log row of kind 'link'):
/// the contacts it touched back in the people they were in (or none). The
/// address books were never written to, so nothing else changes.
pub(crate) fn undo_link(conn: &Connection, id: i64, now: i64) -> Result<Undone, UndoError> {
    let tx = crate::db::write_tx(conn).map_err(sql)?;
    let (primary, before, state, created_at): (String, String, String, i64) = tx
        .query_row("SELECT survivor, before, state, created_at FROM contact_merges WHERE id = ?1 AND kind = 'link'", [id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .optional()
        .map_err(sql)?
        .ok_or(UndoError::NotFound)?;
    if state != "done" || created_at < now - KEEP_SECS {
        return Err(UndoError::Gone);
    }
    let before: Before = serde_json::from_str(&before).map_err(|e| UndoError::Db(e.to_string()))?;
    // A later link or merge of these contacts is undone first (this undo
    // puts their memberships back as they were before this link).
    if let Some(later) = merge::later_change(&tx, id, &before.involved, true)? {
        return Err(UndoError::Later(later));
    }
    restore(&tx, &before.involved, &before.rows, now)?;
    tx.execute("UPDATE contact_merges SET state = 'undone' WHERE id = ?1", [id]).map_err(sql)?;
    let survivor = db::contacts::get_contact(&tx, &primary)?;
    tx.commit().map_err(sql)?;
    tracing::info!(link = id, "Contact link undone");
    Ok(Undone { survivor, restored: before.involved.into_iter().filter(|m| *m != primary).collect() })
}

/// Unlink a person: its contacts are shown on their own again. Its links in
/// the log are marked undone (there is nothing left of them to undo).
/// `false`: no such person.
pub fn unlink(conn: &Connection, person: &str) -> Result<bool, String> {
    let tx = crate::db::write_tx(conn).map_err(sql)?;
    let gone = tx.execute("DELETE FROM contact_person_members WHERE person_id = ?1", [person]).map_err(sql)?;
    tx.execute("DELETE FROM contact_people WHERE id = ?1", [person]).map_err(sql)?;
    tx.execute(
        "UPDATE contact_merges SET state = 'undone' WHERE kind = 'link' AND state = 'done' AND json_extract(after, '$.person') = ?1",
        [person],
    )
    .map_err(sql)?;
    tx.commit().map_err(sql)?;
    if gone > 0 {
        tracing::info!("Contacts unlinked");
    }
    Ok(gone > 0)
}

/// Show the person as `member` (its name and photo). `false`: not a member.
pub fn set_primary(conn: &Connection, person: &str, member: &str) -> Result<bool, String> {
    let tx = crate::db::write_tx(conn).map_err(sql)?;
    let is: bool = tx
        .query_row("SELECT EXISTS(SELECT 1 FROM contact_person_members WHERE person_id = ?1 AND member = ?2)", params![person, member], |r| r.get(0))
        .map_err(sql)?;
    if !is || db::contacts::get_contact(&tx, member)?.is_none() {
        return Ok(false);
    }
    tx.execute("UPDATE contact_person_members SET is_primary = (member = ?2) WHERE person_id = ?1", params![person, member]).map_err(sql)?;
    tx.commit().map_err(sql)?;
    Ok(true)
}

/// Every contact in a person (with at least two of its members there), with
/// its person. The primary is the one marked, else (its contact not there
/// meanwhile) the first member that is.
pub fn people(conn: &Connection) -> Result<HashMap<String, PersonRef>, String> {
    let rows: Vec<Row> = {
        let mut st = conn
            .prepare(
                "SELECT m.member, m.person_id, m.is_primary FROM contact_person_members m JOIN contacts c ON c.id = m.member
                 ORDER BY m.person_id, m.is_primary DESC, m.member",
            )
            .map_err(sql)?;
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map_err(sql)?.collect::<Result<_, _>>().map_err(sql)?
    };
    let mut by_person: HashMap<&str, Vec<&str>> = HashMap::new();
    for (m, p, _) in &rows {
        by_person.entry(p.as_str()).or_default().push(m.as_str());
    }
    let mut out = HashMap::new();
    for (person, members) in by_person.into_iter().filter(|(_, m)| m.len() >= 2) {
        // Ordered primary first.
        for (i, m) in members.iter().enumerate() {
            out.insert(m.to_string(), PersonRef { id: person.to_string(), primary: i == 0 });
        }
    }
    Ok(out)
}

/// Set the person of each contact (what the list and the card show).
pub fn annotate(conn: &Connection, contacts: &mut [Contact]) -> Result<(), String> {
    let people = people(conn)?;
    if people.is_empty() {
        return Ok(());
    }
    for c in contacts {
        c.person = people.get(&c.id).cloned();
    }
    Ok(())
}

/// Pairs of contacts in one person (`a < b`): not suggested as duplicates.
pub fn linked_pairs(conn: &Connection) -> Result<HashSet<(String, String)>, String> {
    let people = people(conn)?;
    let mut by_person: HashMap<&str, Vec<&str>> = HashMap::new();
    for (m, p) in &people {
        by_person.entry(p.id.as_str()).or_default().push(m.as_str());
    }
    let mut out = HashSet::new();
    for members in by_person.values() {
        for (n, x) in members.iter().enumerate() {
            for y in &members[n + 1..] {
                out.insert(duplicates::pair_key(x, y));
            }
        }
    }
    Ok(out)
}

/// A person's photo for every address of its members: the primary's, else
/// the first member's with one. (address lower-case, contact id, version),
/// listed before the contacts' own (senders' photos).
pub fn photos_by_address(conn: &Connection) -> Result<Vec<(String, String, String)>, String> {
    let people = people(conn)?;
    if people.is_empty() {
        return Ok(Vec::new());
    }
    let mut members: HashMap<String, Vec<Contact>> = HashMap::new();
    for (id, p) in &people {
        if let Some(c) = db::contacts::get_contact(conn, id)? {
            members.entry(p.id.clone()).or_default().push(c);
        }
    }
    let mut out = Vec::new();
    for list in members.values_mut() {
        list.sort_by_key(|c| (!people.get(&c.id).is_some_and(|p| p.primary), c.id.clone()));
        let Some(with) = list.iter().find(|c| !c.photo.is_empty()) else { continue };
        for c in list.iter() {
            for a in std::iter::once(c.email.as_str()).chain(c.emails.iter().map(|e| e.value.as_str())) {
                if !a.trim().is_empty() {
                    out.push((a.trim().to_lowercase(), with.id.clone(), with.photo.clone()));
                }
            }
        }
    }
    Ok(out)
}

/// The person rows of `ids` as they are (for a merge's snapshot).
pub(crate) fn memberships(conn: &Connection, ids: &[String]) -> Result<Vec<Row>, String> {
    let mut out = Vec::new();
    for m in ids {
        if let Some((p, primary)) = membership(conn, m)? {
            out.push((m.clone(), p, primary));
        }
    }
    Ok(out)
}

/// A merge removed `removed` and kept `survivor`: a removed contact's place in
/// a person goes to the survivor when that is in none (else it just goes).
pub(crate) fn merged(conn: &Connection, survivor: &str, removed: &[String]) -> Result<(), String> {
    for r in removed {
        let Some((person, primary)) = membership(conn, r)? else { continue };
        conn.execute("DELETE FROM contact_person_members WHERE member = ?1", [r]).map_err(sql)?;
        if membership(conn, survivor)?.is_none() {
            conn.execute("INSERT INTO contact_person_members (member, person_id, is_primary) VALUES (?1, ?2, ?3)", params![survivor, person, primary]).map_err(sql)?;
        }
    }
    tidy(conn)
}

/// An undone merge: the memberships of its members as they were.
pub(crate) fn unmerged(conn: &Connection, members: &[String], rows: &[Row], now: i64) -> Result<(), String> {
    restore(conn, members, rows, now)
}

/// The members of a link log row (`after`), for Recent merges.
pub(crate) fn logged_members(after: &str) -> Vec<String> {
    serde_json::from_str::<Value>(after)
        .ok()
        .and_then(|v| v.get("members").and_then(Value::as_array).map(|a| a.iter().filter_map(|m| m.as_str().map(str::to_string)).collect()))
        .unwrap_or_default()
}

#[cfg(test)]
#[path = "people_tests.rs"]
mod tests;
