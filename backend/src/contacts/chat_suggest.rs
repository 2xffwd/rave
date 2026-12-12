//! People in chats who look like a contact (Contacts → Duplicates): chat
//! people the user has not linked to a contact yet (`db::chat_links`), with
//! the contacts they may be.
//!
//! The evidence is what [`super::duplicates`] scores, with its guards:
//!
//! - **The number a WhatsApp ghost is named after** (`@whatsapp_46…`): the
//!   network vouches for it, so a contact with that number (and no other
//!   contact with it, and no other given name) is *certain*. A national
//!   number in the contacts matches through the default country code.
//! - **A WhatsApp person named after a number** without a number in their id
//!   (`@whatsapp_lid-…`: WhatsApp's LIDs are ids of their own, not numbers):
//!   the bridge names such a ghost after the number when the person has no
//!   push name, so that number is the network's too. Exactly one contact
//!   with it (no other given name, not a number three share) is *certain*.
//! - **A display name that is a phone number** elsewhere (Signal, Telegram:
//!   names the person chose): their own claim, so never certain.
//! - **The name**: worth a look at most (*possible*), as for two contacts.
//!
//! Left out: people already linked; people chat already names after a
//! contact by their number ([`crate::matrix::names`]: a ghost named after the
//! number it carries); pairs the user said are not the same
//! (`chat_link_dismissals`, V116). Bridges give no email for their people
//! (mautrix-slack publishes only its own ids, and only to Beeper's
//! homeserver), so addresses are no evidence here.
//!
//! Links made here are logged (`chat_link_log`, V116), one row per link also
//! for *Link all certain*, and each can be undone on its own for 30 days.

use std::collections::{BTreeSet, HashMap, HashSet};

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

use super::duplicates::{self, Phone, Prepared, Reason, LIKELY, MAX_BUCKET, POSSIBLE};
use crate::db;
use crate::db::contacts::Contact;

/// Most contacts suggested for one person.
const PER_PERSON: usize = 3;
/// Most links in one request (*Link all certain*).
pub const MAX_LINKS: usize = 500;
/// Log rows are kept this long (seconds).
const KEEP_SECS: i64 = 30 * 24 * 3600;
/// Fewest digits of a number a ghost is named after.
const MIN_GHOST_DIGITS: usize = 7;
/// Score of a contact with the number a ghost is named after.
const CARRIED: i32 = 90;
/// Score when two contacts have that number, or the given names differ:
/// worth a look.
const CARRIED_DOUBT: i32 = 60;
/// Highest score of a person's own claim (a number as display name).
const CLAIMED_MAX: i32 = LIKELY - 1;

/// One person the user has a chat with, as chat knows them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChatPerson {
    /// Their Matrix ID.
    pub user_id: String,
    /// Their name in chat (the network's, not a contact's).
    pub name: String,
    /// `whatsapp`, `signal`, `telegram`, `slack`, ... or `matrix`.
    pub network: String,
    /// Their picture as a Rave URL (under `/api`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
}

/// The contact of a suggestion, as the list shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ContactRef {
    pub id: String,
    pub name: String,
    pub email: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub photo: String,
}

impl ContactRef {
    fn of(c: &Contact) -> Self {
        Self { id: c.id.clone(), name: c.name.clone(), email: c.email.clone(), photo: c.photo.clone() }
    }
}

/// A chat person and a contact they may be.
#[derive(Debug, Clone, Serialize)]
pub struct Suggestion {
    pub person: ChatPerson,
    pub contact: ContactRef,
    pub score: i32,
    /// Linked by *Link all certain*: the evidence is the network's, and no
    /// other contact is suggested for the person.
    pub certain: bool,
    pub reasons: Vec<Reason>,
}

/// The number the ghost `id` is named after, for networks whose ghosts are
/// (WhatsApp: `@whatsapp_46701234567:…`, international without `+`). Others
/// carry ids of their own (Telegram's are digits too, but no phone number).
fn carried_number(id: &str, network: &str) -> Option<Phone> {
    if network != "whatsapp" {
        return None;
    }
    let local = id.strip_prefix('@')?.split(':').next()?;
    let digits = local.rsplit('_').next()?;
    (digits.len() >= MIN_GHOST_DIGITS && digits.chars().all(|c| c.is_ascii_digit())).then(|| Phone { digits: digits.to_string(), intl: true })
}

/// The contacts each person may be, best first; see the module docs.
/// `linked`: people already linked; `dismissed`: (person, contact) pairs
/// the user said are not the same.
pub fn suggest(
    contacts: &[Contact],
    people: &[ChatPerson],
    linked: &HashSet<String>,
    dismissed: &HashSet<(String, String)>,
    country: Option<&str>,
) -> Vec<Suggestion> {
    let prepared: Vec<Prepared> = contacts.iter().map(|c| duplicates::prepare(c, country)).collect();
    let mut buckets: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, p) in prepared.iter().enumerate() {
        for k in duplicates::keys(p) {
            buckets.entry(k).or_default().push(i);
        }
    }
    let shared = duplicates::shared_values(&prepared, &buckets);
    let mut seen: HashSet<&str> = HashSet::new();
    let mut out = Vec::new();
    for person in people {
        if linked.contains(&person.user_id) || !seen.insert(person.user_id.as_str()) {
            continue;
        }
        let carried = carried_number(&person.user_id, &person.network);
        let claimed = duplicates::phone(&person.name, country);
        let holders = |n: &Phone| -> Vec<usize> {
            buckets
                .get(&format!("p:{}", duplicates::phone_key(n)))
                .map(|v| v.iter().copied().filter(|&i| prepared[i].phones().iter().any(|p| duplicates::same_phone(p, n))).collect())
                .unwrap_or_default()
        };
        // Chat already shows the contact's name for them (crate::matrix::names).
        if let (Some(c), Some(n)) = (&carried, &claimed)
            && duplicates::same_phone(c, n)
            && !holders(c).is_empty()
        {
            continue;
        }
        // A number three or more people share (a family's landline) is no evidence.
        let carried_holders = carried
            .as_ref()
            .filter(|n| !shared.contains(&format!("p:{}", duplicates::phone_key(n))))
            .map(&holders)
            .unwrap_or_default();
        // A WhatsApp LID ghost named after its number by the bridge: the network's.
        let named_holders = claimed
            .as_ref()
            .filter(|n| person.network == "whatsapp" && carried.is_none() && !shared.contains(&format!("p:{}", duplicates::phone_key(n))))
            .map(&holders)
            .unwrap_or_default();
        let me = duplicates::prepare_person(&person.name, claimed.clone().into_iter().collect());
        let mut candidates: BTreeSet<usize> = carried_holders.iter().chain(&named_holders).copied().collect();
        for k in duplicates::keys(&me) {
            if let Some(v) = buckets.get(&k).filter(|v| v.len() <= MAX_BUCKET) {
                candidates.extend(v.iter().copied());
            }
        }
        let mut found: Vec<(i32, BTreeSet<Reason>, usize)> = Vec::new();
        for i in candidates {
            if dismissed.contains(&(person.user_id.clone(), contacts[i].id.clone())) {
                continue;
            }
            let (mut score, mut reasons) = duplicates::score(&me, &prepared[i], &shared);
            if claimed.is_some() {
                // The name is the number: the number is all there is.
                if reasons.contains(&Reason::SamePhone) {
                    score = score.max(CARRIED_DOUBT);
                }
                score = score.min(CLAIMED_MAX);
            }
            let network_number = if carried_holders.contains(&i) {
                Some(&carried_holders)
            } else if named_holders.contains(&i) {
                Some(&named_holders)
            } else {
                None
            };
            if let Some(holders) = network_number {
                let sure = holders.len() == 1 && !me.given_names_differ(&prepared[i]);
                score = score.max(if sure { CARRIED } else { CARRIED_DOUBT });
                reasons.insert(Reason::SamePhone);
                reasons.extend(me.name_reason(&prepared[i]));
            }
            if score >= POSSIBLE {
                found.push((score, reasons, i));
            }
        }
        found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| contacts[a.2].name.to_lowercase().cmp(&contacts[b.2].name.to_lowercase())));
        found.truncate(PER_PERSON);
        let only = found.len() == 1;
        for (score, reasons, i) in found {
            let certain = only && score >= LIKELY && (carried_holders.contains(&i) || named_holders.contains(&i));
            out.push(Suggestion { person: person.clone(), contact: ContactRef::of(&contacts[i]), score, certain, reasons: reasons.into_iter().collect() });
        }
    }
    out.sort_by(|a, b| {
        b.certain
            .cmp(&a.certain)
            .then(b.score.cmp(&a.score))
            .then_with(|| a.person.name.to_lowercase().cmp(&b.person.name.to_lowercase()))
            .then_with(|| a.person.user_id.cmp(&b.person.user_id))
    });
    out
}

fn sql(e: rusqlite::Error) -> String {
    format!("Database error: {e}")
}

// ---------------------------------------------------------------------------
// Not the same
// ---------------------------------------------------------------------------

/// The (person, contact) pairs the user said are not the same.
pub fn dismissed(conn: &Connection) -> Result<HashSet<(String, String)>, String> {
    let mut st = conn.prepare("SELECT user_id, contact_id FROM chat_link_dismissals").map_err(sql)?;
    st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map_err(sql)?.collect::<Result<_, _>>().map_err(sql)
}

/// Remember (`on`) or forget that a person is not a contact.
pub fn set_dismissed(conn: &Connection, user_id: &str, contact_id: &str, name: &str, on: bool, now: i64) -> Result<(), String> {
    if on {
        conn.execute(
            "INSERT OR REPLACE INTO chat_link_dismissals (user_id, contact_id, name, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![user_id, contact_id, name.chars().take(200).collect::<String>(), now],
        )
    } else {
        conn.execute("DELETE FROM chat_link_dismissals WHERE user_id = ?1 AND contact_id = ?2", params![user_id, contact_id])
    }
    .map(|_| ())
    .map_err(sql)
}

/// A pair in the Not the same list.
#[derive(Debug, Clone, Serialize)]
pub struct DismissedLink {
    pub user_id: String,
    /// What the chat called the person.
    pub name: String,
    pub contact_id: String,
    /// The contact, or `None` when it is gone.
    pub contact: Option<ContactRef>,
    pub created_at: i64,
}

/// The Not the same list, newest first.
pub fn dismissed_list(conn: &Connection) -> Result<Vec<DismissedLink>, String> {
    let rows: Vec<(String, String, String, i64)> = {
        let mut st = conn.prepare("SELECT user_id, contact_id, name, created_at FROM chat_link_dismissals ORDER BY created_at DESC, user_id").map_err(sql)?;
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).map_err(sql)?.collect::<Result<_, _>>().map_err(sql)?
    };
    let mut out = Vec::new();
    for (user_id, contact_id, name, created_at) in rows {
        let contact = db::contacts::get_contact(conn, &contact_id)?.map(|c| ContactRef::of(&c));
        out.push(DismissedLink { user_id, name, contact_id, contact, created_at });
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Linking, the log and undo
// ---------------------------------------------------------------------------

/// Why a link was not made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkError {
    /// Not a Matrix user ID.
    Invalid,
    /// No such contact.
    NoContact,
    /// The person was linked (to a contact) since.
    Linked,
    Db(String),
}

/// Link a person to a contact, as Link to contact… does, and log it.
/// Refused for a person linked already: a suggestion is for people who are
/// not.
pub fn link(conn: &Connection, user_id: &str, contact_id: &str, name: &str, batch: Option<&str>, now: i64) -> Result<i64, LinkError> {
    if !db::chat_links::is_user_id(user_id) {
        return Err(LinkError::Invalid);
    }
    let tx = crate::db::write_tx(conn).map_err(|e| LinkError::Db(sql(e)))?;
    let linked: bool = tx
        .query_row("SELECT EXISTS (SELECT 1 FROM chat_contact_links WHERE user_id = ?1)", [user_id], |r| r.get(0))
        .map_err(|e| LinkError::Db(sql(e)))?;
    if linked {
        return Err(LinkError::Linked);
    }
    if !db::chat_links::set(&tx, user_id, contact_id, now).map_err(LinkError::Db)? {
        return Err(LinkError::NoContact);
    }
    tx.execute(
        "INSERT INTO chat_link_log (batch, created_at, user_id, contact_id, name) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![batch, now, user_id, contact_id, name.chars().take(200).collect::<String>()],
    )
    .map_err(|e| LinkError::Db(sql(e)))?;
    let id = tx.last_insert_rowid();
    tx.execute("DELETE FROM chat_link_log WHERE created_at < ?1", [now - KEEP_SECS]).map_err(|e| LinkError::Db(sql(e)))?;
    tx.commit().map_err(|e| LinkError::Db(sql(e)))?;
    Ok(id)
}

/// Why a link could not be undone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UndoLinkError {
    NotFound,
    /// Undone already, or older than 30 days.
    Gone,
    /// The person was linked to another contact since (by the user).
    Changed,
    Db(String),
}

/// Undo a logged link: the person is unlinked, unless the user linked them
/// to another contact since. A link that followed its contact into a merge
/// is the same link. One removed already: only marked undone.
pub fn undo(conn: &Connection, id: i64, now: i64) -> Result<(), UndoLinkError> {
    let db_err = |e: rusqlite::Error| UndoLinkError::Db(sql(e));
    let tx = crate::db::write_tx(conn).map_err(db_err)?;
    let row: Option<(String, String, String, i64)> = tx
        .query_row("SELECT user_id, contact_id, state, created_at FROM chat_link_log WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .optional()
        .map_err(db_err)?;
    let Some((user_id, contact_id, state, created_at)) = row else { return Err(UndoLinkError::NotFound) };
    if state != "done" || created_at < now - KEEP_SECS {
        return Err(UndoLinkError::Gone);
    }
    let now_linked: Option<String> =
        tx.query_row("SELECT contact_id FROM chat_contact_links WHERE user_id = ?1", [&user_id], |r| r.get(0)).optional().map_err(db_err)?;
    if let Some(current) = now_linked {
        let same = current == contact_id || super::merge::merged_into(&tx, &contact_id).map_err(UndoLinkError::Db)?.as_deref() == Some(current.as_str());
        if !same {
            return Err(UndoLinkError::Changed);
        }
        db::chat_links::remove(&tx, &user_id).map_err(UndoLinkError::Db)?;
    }
    tx.execute("UPDATE chat_link_log SET state = 'undone' WHERE id = ?1", [id]).map_err(db_err)?;
    tx.commit().map_err(db_err)
}

/// A logged link, for Recent links.
#[derive(Debug, Clone, Serialize)]
pub struct LinkView {
    pub id: i64,
    pub created_at: i64,
    pub batch: Option<String>,
    pub user_id: String,
    /// What the chat called the person.
    pub name: String,
    /// The contact (followed into a merge), or `None` when it is gone.
    pub contact: Option<ContactRef>,
    pub state: String,
    pub can_undo: bool,
}

/// The links of the last 30 days, newest first.
pub fn recent(conn: &Connection, now: i64) -> Result<Vec<LinkView>, String> {
    type Row = (i64, i64, Option<String>, String, String, String, String);
    let rows: Vec<Row> = {
        let mut st = conn
            .prepare("SELECT id, created_at, batch, user_id, contact_id, name, state FROM chat_link_log WHERE created_at >= ?1 ORDER BY id DESC")
            .map_err(sql)?;
        st.query_map([now - KEEP_SECS], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)))
            .map_err(sql)?
            .collect::<Result<_, _>>()
            .map_err(sql)?
    };
    let mut out = Vec::new();
    for (id, created_at, batch, user_id, contact_id, name, state) in rows {
        let contact = match db::contacts::get_contact(conn, &contact_id)? {
            Some(c) => Some(c),
            None => match super::merge::merged_into(conn, &contact_id)? {
                Some(into) => db::contacts::get_contact(conn, &into)?,
                None => None,
            },
        };
        out.push(LinkView { id, created_at, batch, user_id, name, contact: contact.map(|c| ContactRef::of(&c)), can_undo: state == "done", state });
    }
    Ok(out)
}

/// The people already linked.
pub fn linked(conn: &Connection) -> Result<HashSet<String>, String> {
    let mut st = conn.prepare("SELECT user_id FROM chat_contact_links").map_err(sql)?;
    st.query_map([], |r| r.get(0)).map_err(sql)?.collect::<Result<_, _>>().map_err(sql)
}

/// What the Duplicates view shows for chat people.
#[derive(Debug, Clone, Serialize)]
pub struct ChatView {
    /// Chat is on (feature `matrix`) and the user has an account connected.
    pub available: bool,
    pub suggestions: Vec<Suggestion>,
    pub dismissed: Vec<DismissedLink>,
    pub links: Vec<LinkView>,
}

/// The view for `people` (`None`: chat is not available).
pub fn view(conn: &Connection, people: Option<&[ChatPerson]>, now: i64) -> Result<ChatView, String> {
    let suggestions = match people {
        Some(people) if !people.is_empty() => {
            let contacts = duplicates::all_contacts(conn)?;
            let country = duplicates::phone_country(conn, &contacts)?;
            suggest(&contacts, people, &linked(conn)?, &dismissed(conn)?, country.effective())
        }
        _ => Vec::new(),
    };
    Ok(ChatView { available: people.is_some(), suggestions, dismissed: dismissed_list(conn)?, links: recent(conn, now)? })
}

/// How many people have a suggestion (the Duplicates button's badge).
pub fn count(conn: &Connection, people: &[ChatPerson]) -> Result<usize, String> {
    if people.is_empty() {
        return Ok(0);
    }
    let contacts = duplicates::all_contacts(conn)?;
    let country = duplicates::phone_country(conn, &contacts)?;
    let found = suggest(&contacts, people, &linked(conn)?, &dismissed(conn)?, country.effective());
    Ok(found.iter().map(|s| s.person.user_id.as_str()).collect::<HashSet<_>>().len())
}

#[cfg(test)]
#[path = "chat_suggest_tests.rs"]
mod tests;
