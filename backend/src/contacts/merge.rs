//! Merging duplicate contacts of Rave's own, the merge log and undo.
//!
//! A merge keeps one contact (the survivor, same id) with the fields the
//! user chose, and removes the others in one transaction: their groups, the
//! favourite mark, the larger count and the later last-contacted date go to
//! the survivor, and so do the people in chats linked to them
//! (`chat_contact_links`), so chat names and sender photos follow. Every
//! merge is logged (`contact_merges`, V116) with a snapshot of all its
//! members as they were, and can be undone on its own for 30 days, also one
//! made by *Merge all likely* (one log row per group, never per run).
//!
//! A group with one address-book contact (CardDAV, Google) is folded into
//! that card: it stays as its server has it (nothing is written there), and
//! the addresses, phone numbers and postal addresses the others bring are
//! kept on it in Rave only (`contacts.local_extra`, shown after the card's
//! own each time it is read, kept while its book is switched off and on).
//! Two address-book contacts are not merged here: that writes to their
//! servers (docs/design/contact-merge.md, phases 2 and 3).

use rusqlite::types::{Value as SqlValue, ValueRef};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::duplicates::{self, MergeFields};
use super::vcard;
use crate::db;
use crate::db::contacts::{Contact, Entry, LocalExtra};

/// How long a merge can be undone (and is listed).
pub const KEEP_SECS: i64 = 30 * 86_400;
/// The log keeps at least this many merges, however old.
const KEEP_AT_LEAST: i64 = 500;
/// Most contacts merged into one at a time.
pub const MAX_MEMBERS: usize = 10;

#[derive(Debug, PartialEq, Eq)]
pub enum MergeError {
    /// A member changed or went since the preview (or the token is not
    /// theirs): review again.
    Stale,
    /// Two or more members are in address books (merged there later, not in Rave).
    NotOwn,
    /// *Merge all likely*: the members disagree on a field (a choice to make).
    Conflict,
    /// Another contact has the merged contact's main address.
    AddressTaken,
    Invalid(String),
    Db(String),
}

impl From<String> for MergeError {
    fn from(e: String) -> Self {
        MergeError::Db(e)
    }
}

/// What to merge: the members (contact ids), the one that stays, the token
/// of the preview the user saw, and the fields chosen (none: the suggested ones).
#[derive(Debug, Clone, Deserialize)]
pub struct MergeInput {
    pub members: Vec<String>,
    pub survivor: String,
    pub token: String,
    #[serde(default)]
    pub fields: Option<MergeFields>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Merged {
    /// The log row (`POST /api/contacts/merges/{id}/undo`).
    pub id: i64,
    pub survivor: Contact,
    pub removed: Vec<String>,
}

/// A member as it was before a merge.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct MemberSnap {
    /// Every column of its `contacts` row.
    row: Map<String, Value>,
    groups: Vec<String>,
    /// Chat links to it: (Matrix ID, created_at).
    links: Vec<(String, i64)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Snapshot {
    members: Vec<MemberSnap>,
    /// The members' places in people (contacts of other address books
    /// linked with them), as they were.
    #[serde(default)]
    people: Vec<super::people::Row>,
}

fn sql(e: rusqlite::Error) -> String {
    e.to_string()
}

/// A contact's row, every column (also those `Contact` leaves out:
/// `local_fields`, `card_read`), as JSON.
fn row_map(conn: &Connection, id: &str) -> Result<Option<Map<String, Value>>, String> {
    let mut st = conn.prepare("SELECT * FROM contacts WHERE id = ?1").map_err(sql)?;
    let names: Vec<String> = st.column_names().map(|s| s.to_string()).collect();
    st.query_row([id], |r| {
        let mut m = Map::new();
        for (i, n) in names.iter().enumerate() {
            let v = match r.get_ref(i)? {
                ValueRef::Null | ValueRef::Blob(_) => Value::Null,
                ValueRef::Integer(n) => Value::from(n),
                ValueRef::Real(f) => Value::from(f),
                ValueRef::Text(t) => Value::from(String::from_utf8_lossy(t).into_owned()),
            };
            m.insert(n.clone(), v);
        }
        Ok(m)
    })
    .optional()
    .map_err(sql)
}

fn sql_value(v: &Value) -> SqlValue {
    match v {
        Value::Null => SqlValue::Null,
        Value::Bool(b) => SqlValue::Integer(*b as i64),
        Value::Number(n) => n.as_i64().map(SqlValue::Integer).unwrap_or_else(|| SqlValue::Real(n.as_f64().unwrap_or_default())),
        Value::String(s) => SqlValue::Text(s.clone()),
        other => SqlValue::Text(other.to_string()),
    }
}

/// The snapshot's columns that the table still has.
fn known_columns(conn: &Connection, row: &Map<String, Value>) -> Result<Vec<String>, String> {
    let mut st = conn.prepare("SELECT name FROM pragma_table_info('contacts')").map_err(sql)?;
    let cols: Vec<String> = st.query_map([], |r| r.get(0)).map_err(sql)?.collect::<Result<_, _>>().map_err(sql)?;
    Ok(cols.into_iter().filter(|c| row.contains_key(c)).collect())
}

/// Put a snapshot row back: inserted (a removed member), or written over the
/// contact with its id (the survivor).
fn write_row(conn: &Connection, row: &Map<String, Value>, insert: bool) -> Result<(), rusqlite::Error> {
    let cols = known_columns(conn, row).map_err(rusqlite::Error::InvalidParameterName)?;
    let values: Vec<SqlValue> = cols.iter().map(|c| sql_value(&row[c])).collect();
    let sql = if insert {
        let marks: Vec<String> = (1..=cols.len()).map(|i| format!("?{i}")).collect();
        format!("INSERT INTO contacts ({}) VALUES ({})", cols.join(", "), marks.join(", "))
    } else {
        let id = cols.iter().position(|c| c == "id").map(|i| i + 1).unwrap_or(0);
        let sets: Vec<String> = cols.iter().enumerate().filter(|(_, c)| *c != "id").map(|(i, c)| format!("{c} = ?{}", i + 1)).collect();
        format!("UPDATE contacts SET {} WHERE id = ?{id}", sets.join(", "))
    };
    conn.execute(&sql, rusqlite::params_from_iter(values)).map(|_| ())
}

fn groups_of(conn: &Connection, id: &str) -> Result<Vec<String>, String> {
    let mut st = conn.prepare("SELECT group_id FROM contact_group_members WHERE contact_id = ?1 ORDER BY group_id").map_err(sql)?;
    st.query_map([id], |r| r.get(0)).map_err(sql)?.collect::<Result<_, _>>().map_err(sql)
}

fn links_of(conn: &Connection, id: &str) -> Result<Vec<(String, i64)>, String> {
    let mut st = conn.prepare("SELECT user_id, created_at FROM chat_contact_links WHERE contact_id = ?1 ORDER BY user_id").map_err(sql)?;
    st.query_map([id], |r| Ok((r.get(0)?, r.get(1)?))).map_err(sql)?.collect::<Result<_, _>>().map_err(sql)
}

fn is_unique_violation(e: &rusqlite::Error) -> bool {
    matches!(e, rusqlite::Error::SqliteFailure(f, _) if f.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE)
}

/// The chosen fields, cleaned and checked: addresses only of the members,
/// within the caps a card has (refused, not clipped), something to know the
/// contact by.
fn checked(f: MergeFields, members: &[Contact]) -> Result<MergeFields, MergeError> {
    let fields = vcard::Fields {
        name: f.name,
        emails: f.emails,
        phones: f.phones,
        company: f.company,
        notes: f.notes,
        birthday: f.birthday,
        addresses: f.addresses,
    }
    .cleaned();
    if fields.is_blank() {
        return Err(MergeError::Invalid("A contact needs a name, an address, a phone number or a company".into()));
    }
    let theirs = |a: &str| members.iter().any(|c| c.email.eq_ignore_ascii_case(a) || c.emails.iter().any(|e| e.value.eq_ignore_ascii_case(a)));
    if let Some(e) = fields.emails.iter().find(|e| !theirs(&e.value)) {
        return Err(MergeError::Invalid(format!("Not an address of these contacts: {}", e.value.escape_debug())));
    }
    let too_long = |s: &str, max: usize| s.chars().count() > max;
    if [&fields.emails.len(), &fields.phones.len(), &fields.addresses.len()].iter().any(|n| **n > vcard::MAX_ENTRIES)
        || too_long(&fields.name, vcard::MAX_TEXT_CHARS)
        || too_long(&fields.company, vcard::MAX_TEXT_CHARS)
        || too_long(&fields.notes, vcard::MAX_NOTE_CHARS)
        || fields.phones.iter().any(|p| too_long(&p.value, vcard::MAX_PHONE_CHARS) || p.value.chars().any(char::is_control))
    {
        return Err(MergeError::Invalid("The merged contact is too large (too many entries or too long a text)".into()));
    }
    if !f.photo_from.is_empty() && !members.iter().any(|c| c.id == f.photo_from && !c.photo.is_empty()) {
        return Err(MergeError::Invalid("The photo must be one of these contacts'".into()));
    }
    Ok(MergeFields {
        name: fields.name,
        emails: fields.emails,
        phones: fields.phones,
        company: fields.company,
        birthday: fields.birthday,
        notes: fields.notes,
        addresses: fields.addresses,
        photo_from: f.photo_from,
    })
}

/// The entries of one or more contacts, to look values up in.
fn entries_of<'a>(contacts: impl Iterator<Item = &'a Contact>) -> LocalExtra {
    let mut all = LocalExtra::default();
    for c in contacts {
        let emails: Vec<Entry> = std::iter::once(Entry { value: c.email.clone(), kind: c.email_kind.clone() }).chain(c.emails.iter().cloned()).filter(|e| !e.value.is_empty()).collect();
        LocalExtra { emails, phones: c.phones.clone(), addresses: c.addresses.clone() }.add(&mut all.emails, &mut all.phones, &mut all.addresses);
    }
    all
}

/// Contacts of Rave's own folded into the card `card`: what the card keeps
/// in Rave only after it (`local_extra`): what it kept before, and the
/// entries of the chosen fields it has not, which must be the others'. The
/// card's own entries and its name, company, birthday, notes and photo stay
/// as they are (nothing is written to its server).
fn card_extra(chosen: Option<MergeFields>, members: &[Contact], card: &Contact) -> Result<LocalExtra, MergeError> {
    let chosen = chosen.unwrap_or_else(|| duplicates::default_fields(members, &card.id));
    let has = entries_of(std::iter::once(card));
    let theirs = entries_of(members.iter().filter(|c| c.id != card.id));
    let mut extra = card.local_extra.clone().unwrap_or_default();
    let bad = |what: &str, v: &str| MergeError::Invalid(format!("Not {what} of these contacts: {}", v.escape_debug()));
    for e in chosen.emails.iter().filter(|e| !e.value.trim().is_empty() && !has.has_email(&e.value)) {
        let e = theirs.emails.iter().find(|x| x.value.eq_ignore_ascii_case(&e.value)).ok_or_else(|| bad("an address", &e.value))?;
        if !extra.has_email(&e.value) {
            extra.emails.push(e.clone());
        }
    }
    for p in chosen.phones.iter().filter(|p| !p.value.trim().is_empty() && !has.has_phone(&p.value)) {
        let p = theirs.phones.iter().find(|x| x.value == p.value).ok_or_else(|| bad("a phone number", &p.value))?;
        if !extra.has_phone(&p.value) {
            extra.phones.push(p.clone());
        }
    }
    for a in chosen.addresses.iter().filter(|a| !has.has_address(a)) {
        if !theirs.has_address(a) {
            return Err(MergeError::Invalid("Not a postal address of these contacts".into()));
        }
        if !extra.has_address(a) {
            extra.addresses.push(a.clone());
        }
    }
    let mut total = has.clone();
    extra.add(&mut total.emails, &mut total.phones, &mut total.addresses);
    if [total.emails.len(), total.phones.len(), total.addresses.len()].iter().any(|n| *n > vcard::MAX_ENTRIES) {
        return Err(MergeError::Invalid("The merged contact is too large (too many entries)".into()));
    }
    Ok(extra)
}

/// Merge contacts of Rave's own (see the module docs). `batch` names a
/// *Merge all likely* run; `strict` (that run) refuses a group whose members
/// disagree on a field. Nothing changes when it fails.
pub fn merge(conn: &Connection, input: &MergeInput, batch: Option<&str>, now: i64, strict: bool) -> Result<Merged, MergeError> {
    let mut ids: Vec<String> = Vec::new();
    for m in &input.members {
        if !ids.contains(m) {
            ids.push(m.clone());
        }
    }
    if ids.len() < 2 || ids.len() > MAX_MEMBERS || !ids.contains(&input.survivor) {
        return Err(MergeError::Invalid(format!("Merge 2 to {MAX_MEMBERS} contacts, one of them the one that stays")));
    }
    let tx = crate::db::write_tx(conn).map_err(sql)?;
    let mut members = Vec::new();
    for id in &ids {
        members.push(db::contacts::get_contact(&tx, id)?.ok_or(MergeError::Stale)?);
    }
    if duplicates::token(&members) != input.token {
        return Err(MergeError::Stale);
    }
    let cards: Vec<&Contact> = members.iter().filter(|c| c.book_id.is_some()).collect();
    if cards.len() > 1 {
        return Err(MergeError::NotOwn);
    }
    // One address-book contact: the others are folded into it.
    let card = cards.first().map(|c| (*c).clone());
    if card.as_ref().is_some_and(|c| c.id != input.survivor) {
        return Err(MergeError::Invalid("The address book's contact is the one that stays".into()));
    }
    if strict && !duplicates::conflicts(&members).is_empty() {
        return Err(MergeError::Conflict);
    }
    let extra = match &card {
        Some(c) => Some(card_extra(input.fields.clone(), &members, c)?),
        None => None,
    };
    let fields = match &card {
        Some(_) => MergeFields::default(),
        None => checked(input.fields.clone().unwrap_or_else(|| duplicates::default_fields(&members, &input.survivor)), &members)?,
    };
    let main = fields.emails.first().cloned().unwrap_or_default();
    if !main.value.is_empty() {
        let holders: Vec<String> = {
            let mut st = tx.prepare("SELECT id FROM contacts WHERE email = ?1").map_err(sql)?;
            st.query_map([&main.value], |r| r.get(0)).map_err(sql)?.collect::<Result<_, _>>().map_err(sql)?
        };
        if holders.iter().any(|h| !ids.contains(h)) {
            return Err(MergeError::AddressTaken);
        }
    }

    // The snapshot, before anything changes.
    let mut snap = Snapshot { members: Vec::new(), people: super::people::memberships(&tx, &ids)? };
    for id in &ids {
        let row = row_map(&tx, id)?.ok_or(MergeError::Stale)?;
        snap.members.push(MemberSnap { row, groups: groups_of(&tx, id)?, links: links_of(&tx, id)? });
    }
    let photos: Vec<(String, String, Vec<u8>, String)> = {
        let mut out = Vec::new();
        for id in &ids {
            let p: Option<(String, Vec<u8>, String)> = tx
                .query_row("SELECT mime, data, version FROM contact_photos WHERE contact_id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .optional()
                .map_err(sql)?;
            out.extend(p.map(|(m, d, v)| (id.clone(), m, d, v)));
        }
        out
    };

    let survivor_id = input.survivor.clone();
    // A Google contact's star is Google's (its starred group): the others'
    // stars do not star it in Rave only.
    let google_card = match card.as_ref().and_then(|c| c.book_id) {
        Some(b) => google_book(&tx, b)?,
        None => false,
    };
    let others: Vec<&Contact> = members.iter().filter(|c| c.id != survivor_id).collect();
    let mut target = members.iter().find(|c| c.id == survivor_id).cloned().ok_or(MergeError::Stale)?;
    // The photo chosen: copied to the survivor before the others go (a
    // card keeps its own).
    if card.is_none() && fields.photo_from.is_empty() {
        tx.execute("DELETE FROM contact_photos WHERE contact_id = ?1", [&survivor_id]).map_err(sql)?;
        target.photo = String::new();
    } else if card.is_none() && fields.photo_from != survivor_id {
        tx.execute(
            "INSERT OR REPLACE INTO contact_photos (contact_id, mime, data, version) SELECT ?2, mime, data, version FROM contact_photos WHERE contact_id = ?1",
            params![fields.photo_from, survivor_id],
        )
        .map_err(sql)?;
        target.photo = tx
            .query_row("SELECT version FROM contact_photos WHERE contact_id = ?1", [&survivor_id], |r| r.get(0))
            .optional()
            .map_err(sql)?
            .unwrap_or_default();
    }
    for o in &others {
        tx.execute("INSERT OR IGNORE INTO contact_group_members (group_id, contact_id) SELECT group_id, ?2 FROM contact_group_members WHERE contact_id = ?1", params![o.id, survivor_id])
            .map_err(sql)?;
        // People in chats linked to it stay linked, to the one that stays.
        tx.execute("UPDATE chat_contact_links SET contact_id = ?2 WHERE contact_id = ?1", params![o.id, survivor_id]).map_err(sql)?;
        tx.execute("DELETE FROM contact_group_members WHERE contact_id = ?1", [&o.id]).map_err(sql)?;
        tx.execute("DELETE FROM contact_photos WHERE contact_id = ?1", [&o.id]).map_err(sql)?;
        tx.execute("DELETE FROM contacts WHERE id = ?1", [&o.id]).map_err(sql)?;
        target.is_favorite |= o.is_favorite && !google_card;
        target.contact_count = target.contact_count.max(o.contact_count);
        if o.last_contacted > target.last_contacted {
            target.last_contacted = o.last_contacted.clone();
        }
    }
    // A removed contact's place in a person goes to the one that stays.
    super::people::merged(&tx, &survivor_id, &others.iter().map(|c| c.id.clone()).collect::<Vec<_>>())?;
    target.updated_at = tx.query_row("SELECT datetime('now')", [], |r| r.get(0)).map_err(sql)?;
    if let Some(extra) = &extra {
        // The card as it is, what the others brought kept on it in Rave only.
        db::contacts::upsert_contact(&tx, &target)?;
        super::address_books::set_local_extra(&tx, &survivor_id, Some(extra))?;
        target = db::contacts::get_contact(&tx, &survivor_id)?.ok_or(MergeError::Stale)?;
    } else {
        target.name = fields.name;
        (target.email, target.email_kind) = (main.value, main.kind);
        target.emails = fields.emails.into_iter().skip(1).collect();
        target.phones = fields.phones;
        target.company = fields.company;
        target.birthday = fields.birthday;
        target.notes = fields.notes;
        target.addresses = fields.addresses;
        db::contacts::upsert_contact(&tx, &target)?;
    }

    let after = row_map(&tx, &survivor_id)?.ok_or(MergeError::Stale)?;
    tx.execute(
        "INSERT INTO contact_merges (batch, created_at, survivor, before, after) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![batch, now, survivor_id, serde_json::to_string(&snap).map_err(|e| e.to_string())?, Value::Object(after).to_string()],
    )
    .map_err(sql)?;
    let id = tx.last_insert_rowid();
    for (contact, mime, data, version) in photos {
        tx.execute("INSERT INTO contact_merge_photos (merge_id, contact_id, mime, data, version) VALUES (?1, ?2, ?3, ?4, ?5)", params![id, contact, mime, data, version])
            .map_err(sql)?;
    }
    prune_log(&tx, now)?;
    tx.commit().map_err(sql)?;
    tracing::info!(merge = id, members = ids.len(), "Contacts merged");
    Ok(Merged { id, survivor: target, removed: others.iter().map(|c| c.id.clone()).collect() })
}

/// Whether book `book` is a Google account's (its contacts' stars are
/// Google's starred group).
fn google_book(conn: &Connection, book: i64) -> Result<bool, String> {
    Ok(matches!(super::address_books::book_owner(conn, book)?, Some(super::address_books::BookOwner::Google(_))))
}

/// Log rows older than the undo window and beyond the last few hundred go.
pub(crate) fn prune_log(conn: &Connection, now: i64) -> Result<(), String> {
    conn.execute(
        "DELETE FROM contact_merges WHERE created_at < ?1 AND id NOT IN (SELECT id FROM contact_merges ORDER BY id DESC LIMIT ?2)",
        params![now - KEEP_SECS, KEEP_AT_LEAST],
    )
    .map(|_| ())
    .map_err(sql)
}

// ---------------------------------------------------------------------------
// Undo
// ---------------------------------------------------------------------------

/// What an undo does with a survivor changed after the merge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum UndoMode {
    /// Refuse ([`UndoError::Changed`]) so the user can choose.
    #[default]
    Ask,
    /// Keep the survivor as it is now (the addresses that go back to the
    /// restored contacts excepted).
    Keep,
    /// Put the survivor back as it was before the merge.
    Restore,
}

#[derive(Debug, PartialEq, Eq)]
pub enum UndoError {
    NotFound,
    /// Undone already, or older than the undo window.
    Gone,
    /// The survivor is not there (deleted, or merged into another contact:
    /// `Some(that one)`, whose merge is undone first).
    SurvivorGone(Option<String>),
    /// The survivor was changed after the merge ([`UndoMode::Ask`]).
    Changed,
    /// A contact made since has a restored contact's address.
    AddressTaken,
    /// A later merge or link of these contacts (that log row) is still in
    /// place: undoing this one first would leave the people (contacts
    /// linked as one) unlike the log says. That one is undone first.
    Later(i64),
    Db(String),
}

impl From<String> for UndoError {
    fn from(e: String) -> Self {
        UndoError::Db(e)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Undone {
    pub survivor: Option<Contact>,
    pub restored: Vec<String>,
}

/// The fields of a contact the user sees and edits (a change to these after
/// a merge is asked about before an undo puts them back).
const USER_FIELDS: &[&str] = &["name", "email", "email_kind", "emails", "phones", "company", "notes", "birthday", "addresses", "photo", "is_favorite"];

fn str_of<'a>(row: &'a Map<String, Value>, key: &str) -> &'a str {
    row.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// The addresses of a snapshot row (its main one and the others).
fn row_addresses(row: &Map<String, Value>) -> Vec<String> {
    let more: Vec<Entry> = serde_json::from_str(str_of(row, "emails")).unwrap_or_default();
    std::iter::once(str_of(row, "email").to_string()).chain(more.into_iter().map(|e| e.value)).filter(|a| !a.is_empty()).collect()
}

/// Undo merge `id` (see [`UndoMode`]): the removed contacts back with their
/// ids, groups, photos and chat links; the survivor as it was, or as it is
/// without their addresses. One transaction.
pub fn undo(conn: &Connection, id: i64, mode: UndoMode, now: i64) -> Result<Undone, UndoError> {
    // A link of contacts of different address books: unlinked.
    let kind: Option<String> = conn.query_row("SELECT kind FROM contact_merges WHERE id = ?1", [id], |r| r.get(0)).optional().map_err(sql)?;
    if kind.as_deref() == Some("link") {
        return super::people::undo_link(conn, id, now);
    }
    let tx = crate::db::write_tx(conn).map_err(sql)?;
    let (survivor, before, after, state, created_at): (String, String, String, String, i64) = tx
        .query_row("SELECT survivor, before, after, state, created_at FROM contact_merges WHERE id = ?1", [id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })
        .optional()
        .map_err(sql)?
        .ok_or(UndoError::NotFound)?;
    if state != "done" || created_at < now - KEEP_SECS {
        return Err(UndoError::Gone);
    }
    let snap: Snapshot = serde_json::from_str(&before).map_err(|e| UndoError::Db(e.to_string()))?;
    // A later link of these contacts (or merge, when either touched people)
    // is undone first: this undo puts their people back as they were.
    let all: Vec<String> = snap.members.iter().map(|m| str_of(&m.row, "id").to_string()).collect();
    if let Some(later) = later_change(&tx, id, &all, !snap.people.is_empty())? {
        return Err(UndoError::Later(later));
    }
    let after: Map<String, Value> = serde_json::from_str(&after).map_err(|e| UndoError::Db(e.to_string()))?;
    let own = snap.members.iter().find(|m| str_of(&m.row, "id") == survivor).ok_or_else(|| UndoError::Db("The survivor is not in the snapshot".into()))?;
    let removed: Vec<&MemberSnap> = snap.members.iter().filter(|m| str_of(&m.row, "id") != survivor).collect();
    // Folded into an address-book contact: what it keeps in Rave only goes
    // back to what it was; the card itself was never changed.
    let into_card = own.row.get("book_id").is_some_and(|v| !v.is_null());
    let extra_before = own.row.get("local_extra").and_then(Value::as_str).map(str::to_string);
    let now_row = row_map(&tx, &survivor)?;
    let restore_groups = |tx: &Connection| -> Result<(), UndoError> {
        tx.execute(
            &format!(
                "DELETE FROM contact_group_members WHERE contact_id = ?1 AND group_id NOT IN ({})",
                own.groups.iter().map(|g| format!("'{}'", g.replace('\'', "''"))).collect::<Vec<_>>().join(", ")
            ),
            [&survivor],
        )
        .map_err(sql)?;
        for g in &own.groups {
            tx.execute("INSERT OR IGNORE INTO contact_group_members (group_id, contact_id) SELECT id, ?2 FROM contact_groups WHERE id = ?1", params![g, survivor]).map_err(sql)?;
        }
        Ok(())
    };
    // A card's contact still a card's (or its book switched off meanwhile,
    // the contact to come back with it).
    let card_now = now_row.as_ref().is_some_and(|r| !r.get("book_id").is_none_or(Value::is_null) || !r.get("local_extra").is_none_or(Value::is_null));
    let remembered: bool =
        tx.query_row("SELECT EXISTS(SELECT 1 FROM card_contact_ids WHERE contact_id = ?1)", [&survivor], |r| r.get(0)).map_err(sql)?;
    let Some(now_row) = now_row else {
        if !(into_card && remembered) {
            return Err(UndoError::SurvivorGone(merged_into(&tx, &survivor)?));
        }
        // The star as it was (a Google contact's is Google's: left alone).
        let favourite = own.row.get("is_favorite").and_then(Value::as_i64).unwrap_or(0);
        tx.execute(
            "UPDATE card_contact_ids SET local_extra = ?2, is_favorite = CASE WHEN owner LIKE 'google:%' THEN is_favorite ELSE ?3 END WHERE contact_id = ?1",
            params![survivor, extra_before, favourite],
        )
        .map_err(sql)?;
        return finish_undo(tx, id, &survivor, &removed, &snap, now);
    };
    if into_card && card_now {
        restore_groups(&tx)?;
        let google = match now_row.get("book_id").and_then(Value::as_i64) {
            Some(b) => google_book(&tx, b)?,
            None => false,
        };
        if !google {
            let favourite = own.row.get("is_favorite").and_then(Value::as_i64).unwrap_or(0);
            tx.execute("UPDATE contacts SET is_favorite = ?2 WHERE id = ?1", params![survivor, favourite]).map_err(sql)?;
        }
        let extra = LocalExtra::from_column(extra_before.as_deref());
        super::address_books::set_local_extra(&tx, &survivor, extra.as_ref())?;
        return finish_undo(tx, id, &survivor, &removed, &snap, now);
    }
    // A card's contact no more (its book let go of it with its contacts
    // kept): as one of Rave's own changed since.
    let changed = into_card || USER_FIELDS.iter().any(|k| now_row.get(*k) != after.get(*k));
    let mode = if into_card { UndoMode::Keep } else { mode };
    if changed && mode == UndoMode::Ask {
        return Err(UndoError::Changed);
    }

    if !changed || mode == UndoMode::Restore {
        write_row(&tx, &own.row, false).map_err(|e| if is_unique_violation(&e) { UndoError::AddressTaken } else { UndoError::Db(e.to_string()) })?;
        restore_groups(&tx)?;
        tx.execute("DELETE FROM contact_photos WHERE contact_id = ?1", [&survivor]).map_err(sql)?;
        tx.execute(
            "INSERT INTO contact_photos (contact_id, mime, data, version) SELECT contact_id, mime, data, version FROM contact_merge_photos WHERE merge_id = ?1 AND contact_id = ?2",
            params![id, survivor],
        )
        .map_err(sql)?;
    } else {
        // The changes made since stay; the addresses that were the removed
        // contacts' own go back to them.
        let had = row_addresses(&own.row);
        let going: Vec<String> = removed
            .iter()
            .flat_map(|m| row_addresses(&m.row))
            .filter(|a| !had.iter().any(|h| h.eq_ignore_ascii_case(a)))
            .collect();
        if let Some(mut c) = db::contacts::get_contact(&tx, &survivor)? {
            let all: Vec<Entry> = std::iter::once(Entry { value: c.email.clone(), kind: c.email_kind.clone() })
                .chain(c.emails.iter().cloned())
                .filter(|e| !e.value.is_empty() && !going.iter().any(|g| g.eq_ignore_ascii_case(&e.value)))
                .collect();
            let mut all = all.into_iter();
            let main = all.next().unwrap_or_default();
            (c.email, c.email_kind, c.emails) = (main.value, main.kind, all.collect());
            db::contacts::upsert_contact(&tx, &c)?;
        }
    }

    finish_undo(tx, id, &survivor, &removed, &snap, now)
}

/// The rest of an undo: the removed contacts back with their ids, groups,
/// photos, chat links and places in people; the log row undone; committed.
fn finish_undo(tx: rusqlite::Transaction<'_>, id: i64, survivor: &str, removed: &[&MemberSnap], snap: &Snapshot, now: i64) -> Result<Undone, UndoError> {
    let mut restored = Vec::new();
    for m in removed {
        let mid = str_of(&m.row, "id").to_string();
        write_row(&tx, &m.row, true).map_err(|e| if is_unique_violation(&e) { UndoError::AddressTaken } else { UndoError::Db(e.to_string()) })?;
        for g in &m.groups {
            tx.execute("INSERT OR IGNORE INTO contact_group_members (group_id, contact_id) SELECT id, ?2 FROM contact_groups WHERE id = ?1", params![g, mid]).map_err(sql)?;
        }
        tx.execute(
            "INSERT OR REPLACE INTO contact_photos (contact_id, mime, data, version) SELECT contact_id, mime, data, version FROM contact_merge_photos WHERE merge_id = ?1 AND contact_id = ?2",
            params![id, mid],
        )
        .map_err(sql)?;
        // Its people in chats back to it, unless linked elsewhere since.
        for (user, _) in &m.links {
            tx.execute("UPDATE chat_contact_links SET contact_id = ?3 WHERE user_id = ?1 AND contact_id = ?2", params![user, survivor, mid]).map_err(sql)?;
        }
        restored.push(mid);
    }
    let all: Vec<String> = snap.members.iter().map(|m| str_of(&m.row, "id").to_string()).collect();
    super::people::unmerged(&tx, &all, &snap.people, now)?;
    tx.execute("UPDATE contact_merges SET state = 'undone' WHERE id = ?1", [id]).map_err(sql)?;
    let survivor = db::contacts::get_contact(&tx, survivor)?;
    tx.commit().map_err(sql)?;
    tracing::info!(merge = id, restored = restored.len(), "Contact merge undone");
    Ok(Undone { survivor, restored })
}

/// The first log row after `id`, merge or link, still done, that involves
/// any of `contacts` (`None`: none). A later merge counts when it touched
/// people (its snapshot has memberships) or `any_merge` is set (this row's
/// own undo puts people back). Undoing `id` before it would put people back
/// as they were before it, leaving the later row "done" with nothing of it
/// left (or a contact merged away in a person).
pub(crate) fn later_change(conn: &Connection, id: i64, contacts: &[String], any_merge: bool) -> Result<Option<i64>, String> {
    let ids = Value::from(contacts.to_vec()).to_string();
    conn.query_row(
        "SELECT id FROM contact_merges WHERE id > ?1 AND state = 'done' AND (
           (kind = 'merge' AND (?3 OR COALESCE(json_array_length(before, '$.people'), 0) > 0)
              AND EXISTS (SELECT 1 FROM json_each(before, '$.members') m WHERE json_extract(m.value, '$.row.id') IN (SELECT value FROM json_each(?2))))
           OR (kind = 'link' AND (
              EXISTS (SELECT 1 FROM json_each(before, '$.involved') m WHERE m.value IN (SELECT value FROM json_each(?2)))
              OR EXISTS (SELECT 1 FROM json_each(after, '$.members') m WHERE m.value IN (SELECT value FROM json_each(?2))))))
         ORDER BY id LIMIT 1",
        params![id, ids, any_merge],
        |r| r.get(0),
    )
    .optional()
    .map_err(sql)
}

/// The contact a contact `id` (no longer there) was merged into, following
/// later merges to one that is; `None` when the log does not know it.
pub fn merged_into(conn: &Connection, id: &str) -> Result<Option<String>, String> {
    let mut current = id.to_string();
    for _ in 0..MAX_MEMBERS {
        let next: Option<String> = conn
            .query_row(
                "SELECT survivor FROM contact_merges WHERE kind = 'merge' AND state = 'done' AND survivor <> ?1
                   AND EXISTS (SELECT 1 FROM json_each(before, '$.members') m WHERE json_extract(m.value, '$.row.id') = ?1)
                 ORDER BY id DESC LIMIT 1",
                [&current],
                |r| r.get(0),
            )
            .optional()
            .map_err(sql)?;
        let Some(next) = next else { return Ok(None) };
        if db::contacts::get_contact(conn, &next)?.is_some() {
            return Ok(Some(next));
        }
        current = next;
    }
    Ok(None)
}

// ---------------------------------------------------------------------------
// Recent merges
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct MemberView {
    pub id: String,
    pub name: String,
    pub email: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct MergeView {
    pub id: i64,
    pub created_at: i64,
    pub batch: Option<String>,
    /// `merge`, or `link` (contacts of different address books linked as
    /// one person: `survivor` is the one shown, `removed` the others).
    pub kind: String,
    /// `done` or `undone`.
    pub state: String,
    /// The contact that stayed (its name now, else as merged).
    pub survivor: MemberView,
    /// The contacts merged into it, as they were.
    pub removed: Vec<MemberView>,
    pub can_undo: bool,
}

/// A log row as read: id, created_at, batch, state, survivor, before, after, kind.
type LogRow = (i64, i64, Option<String>, String, String, String, String, String);

/// The merges of the last 30 days, newest first.
pub fn recent(conn: &Connection, now: i64) -> Result<Vec<MergeView>, String> {
    let rows: Vec<LogRow> = {
        let mut st = conn
            .prepare("SELECT id, created_at, batch, state, survivor, before, after, kind FROM contact_merges WHERE created_at >= ?1 ORDER BY id DESC")
            .map_err(sql)?;
        st.query_map([now - KEEP_SECS], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?)))
            .map_err(sql)?
            .collect::<Result<_, _>>()
            .map_err(sql)?
    };
    let view = |row: &Map<String, Value>| MemberView { id: str_of(row, "id").into(), name: str_of(row, "name").into(), email: str_of(row, "email").into() };
    let mut out = Vec::new();
    for (id, created_at, batch, state, survivor, before, after, kind) in rows {
        if kind == "link" {
            let now_view = |id: &str| -> Result<MemberView, String> {
                Ok(match db::contacts::get_contact(conn, id)? {
                    Some(c) => MemberView { id: c.id, name: c.name, email: c.email },
                    None => MemberView { id: id.to_string(), name: String::new(), email: String::new() },
                })
            };
            let others = super::people::logged_members(&after).into_iter().filter(|m| *m != survivor).map(|m| now_view(&m)).collect::<Result<_, _>>()?;
            out.push(MergeView { id, created_at, batch, kind, can_undo: state == "done", state, survivor: now_view(&survivor)?, removed: others });
            continue;
        }
        let snap: Snapshot = serde_json::from_str(&before).map_err(|e| e.to_string())?;
        let after: Map<String, Value> = serde_json::from_str(&after).map_err(|e| e.to_string())?;
        let survivor_view = match db::contacts::get_contact(conn, &survivor)? {
            Some(c) => MemberView { id: c.id, name: c.name, email: c.email },
            None => view(&after),
        };
        let removed = snap.members.iter().filter(|m| str_of(&m.row, "id") != survivor).map(|m| view(&m.row)).collect();
        out.push(MergeView { id, created_at, batch, kind, can_undo: state == "done", state, survivor: survivor_view, removed });
    }
    Ok(out)
}

#[cfg(test)]
#[path = "merge_tests.rs"]
mod tests;
