//! Google Contacts of a connected Google account, two-way through the People
//! API v1, with the OAuth grant Google calendars use
//! (`crate::calendar::google`). The account's "My Contacts" are one address
//! book (`card_books` with `google_id`); "Other contacts" are not synced.
//!
//! - **Scope:** `https://www.googleapis.com/auth/contacts`, asked for
//!   incrementally as for Google Tasks: turning Contacts on for an account
//!   whose grant lacks it keeps the switch on with the status `needs_scope`,
//!   and the user approves at Google (`/api/calendar/google/connect?contacts=1`).
//! - **Sync** with the account's calendars (and when the Contacts view opens,
//!   at most once a minute; one at a time per account): `people.connections.list` with a sync token
//!   (`requestSyncToken`), pages of 1000; a sync token Google no longer takes
//!   (410, `EXPIRED_SYNC_TOKEN`) or older than [`TOKEN_MAX_AGE_SECS`] starts
//!   over with a full listing. Each person is kept as a vCard made by Rave
//!   (`raw`, the same reading as CardDAV's, so its contact, the takeover of a
//!   contact of Rave's own with the same address and its release are
//!   [`address_books`]'), with the person as Google sent it (`person`), so a
//!   write keeps what Rave does not show. A person without an address (a
//!   phone number, a name or a company is enough) is a contact of its own,
//!   found by its resource name, as a vCard without one is.
//! - **Photos:** Google's photo is a URL; it is fetched through the image
//!   proxy's guarded client (https on Google's photo hosts only, at most
//!   [`vcard::MAX_PHOTO_BYTES`]) and kept inline in the vCard. Google's
//!   placeholders (`default: true`) are not. At most [`PHOTOS_PER_SYNC`] are
//!   fetched per sync; a photo is fetched again only when its URL changes.
//!   One that cannot be fetched waits (an hour, doubled each time, at most
//!   a week), so it neither holds up the others nor is asked for each sync.
//! - **Limits:** as CardDAV's (rows per book, bytes per book), and during a
//!   listing a byte and row budget, so a huge account cannot exhaust memory;
//!   429 (and Google's rate-limit refusals) back off and try again a few
//!   times.
//! - **Writes:** a change goes out with `people.updateContact`, only the
//!   fields the user changed (`updatePersonFields`), with the stored etag;
//!   entries Rave did not read (beyond its caps, repeats) are sent back as
//!   Google has them. A field the user changes is written as they saved it:
//!   one Rave read clipped (a note over `vcard::MAX_NOTE_CHARS`, a name over
//!   `vcard::MAX_TEXT_CHARS`) loses what was beyond the clip then; one they
//!   did not change is not sent.
//!   When Google has a newer copy (a stale etag), it is fetched, stored, and
//!   only the user's fields go on top; a field changed on both sides keeps
//!   Google's version and is reported as a conflict. New contacts:
//!   `createContact`; deletions: `deleteContact`.
//! - **Favourites:** a contact is starred in Rave when its person is in
//!   Google's system group `contactGroups/starred` (Android's and Google
//!   Contacts' favourites; read with `memberships`). Starring or unstarring
//!   one in Rave adds or removes it with `contactGroups/starred/members:modify`
//!   (memberships cannot be changed with `updateContact`); the same
//!   contacts scope covers it. A change of the star at Google since the
//!   last sync wins at the next one; a star Rave had before Google's was
//!   read (a contact of Rave's own taken over, one starred in Rave before
//!   favourites were synced) stays until Google's changes. The first sync
//!   that reads memberships lists the book in full once
//!   ([`STARRED_READ_KEY`]), so stars made at Google before come.
//! - **Detaching:** Contacts switched off, or the account removed: its
//!   contacts stay in Rave as its own (the default) or go from Rave. Nothing
//!   is ever deleted at Google by that.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use serde_json::{json, Map, Value};

use super::address_books::{self, BookView, MAX_CARDS_PER_BOOK, MAX_CARD_BYTES};
use super::vcard::{self, Fields, Photo};
use crate::calendar::caldav_accounts::edit::EditError;
use crate::calendar::google::api_error::{self, Refusal};
use crate::calendar::google::{GoogleCalendar, CONTACTS_SCOPE};
use crate::calendar::http::{codes, FetchFail};
use crate::db;
use crate::db::contacts::{Contact, Entry, Kind, PostalAddress};

pub const API: &str = "https://people.googleapis.com/v1";
/// What Rave reads of a person.
pub const PERSON_FIELDS: &str = "names,emailAddresses,phoneNumbers,addresses,organizations,biographies,birthdays,photos,memberships,metadata";
/// Google's system group of starred contacts (favourites).
pub const STARRED_GROUP: &str = "contactGroups/starred";
/// `user_meta` key (with the book's id) set once a full listing read the
/// persons' memberships: until then a sync lists the book in full (a sync
/// token only brings persons changed since, so stars made at Google before
/// would never come).
const STARRED_READ_KEY: &str = "google_book_starred_v118:";
/// The book's `remote_id`.
const BOOK_REMOTE: &str = "people/me";
/// The book's name (Google's own for these contacts).
const BOOK_NAME: &str = "My Contacts";
const PAGE_SIZE: &str = "1000";
/// Pages read per listing at most. Google may send pages far shorter than
/// asked for; a listing is bounded by its rows and bytes
/// ([`MAX_CARDS_PER_BOOK`], [`MAX_LISTING_BYTES`]), this only stops one
/// that never ends.
const MAX_PAGES: usize = 1000;
/// Largest answer read from Google.
const MAX_ANSWER_BYTES: usize = 16 * 1024 * 1024;
/// Most of an error's answer read.
const MAX_ERROR_BYTES: usize = 64 * 1024;
/// Largest person kept (as Google sent it); larger ones are skipped.
const MAX_PERSON_BYTES: usize = 256 * 1024;
/// What one listing may hold in memory (persons as kept).
const MAX_LISTING_BYTES: usize = MAX_CARD_BYTES as usize;
/// A sync token older than this is not used (Google's last 7 days).
pub const TOKEN_MAX_AGE_SECS: i64 = 6 * 24 * 3600;
/// Photos fetched per sync at most (the rest at the next ones).
pub const PHOTOS_PER_SYNC: usize = 100;
/// Tries again after a 429 at most this often.
const RETRIES: u32 = 3;
/// Longest wait between tries, also when Google asks for more.
const MAX_BACKOFF: Duration = Duration::from_secs(30);

pub fn has_contacts_scope(scopes: Option<&str>) -> bool {
    scopes.is_some_and(|s| s.split_whitespace().any(|x| x == CONTACTS_SCOPE))
}

fn sql(e: impl std::fmt::Display) -> String {
    e.to_string()
}

// ---------------------------------------------------------------------------
// Views and the switch
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct GoogleContactsView {
    pub enabled: bool,
    /// pending | ok | error | needs_scope (null while off)
    pub status: Option<String>,
    pub error: Option<String>,
    /// `api_disabled`: the People API is not enabled in the Google Cloud
    /// project of Rave's OAuth client; `error_detail` is the console page
    /// that enables it.
    pub error_code: Option<String>,
    pub error_detail: Option<String>,
    pub last_ok_at: Option<i64>,
    /// The account's address book (while on).
    pub book: Option<BookView>,
    /// How the first sync went, until the user dismisses it.
    pub summary: Option<Summary>,
}

pub fn view(conn: &Connection, account: i64) -> Result<GoogleContactsView, String> {
    let Some(mut v) = conn
        .query_row("SELECT contacts, contact_status, contact_error, contact_last_ok_at, contact_summary FROM google_accounts WHERE id = ?1", [account], |r| {
            Ok(GoogleContactsView {
                enabled: r.get::<_, i64>(0)? != 0,
                status: r.get(1)?,
                error: r.get(2)?,
                last_ok_at: r.get(3)?,
                summary: r.get::<_, Option<String>>(4)?.and_then(|s| serde_json::from_str(&s).ok()),
                ..GoogleContactsView::default()
            })
        })
        .optional()
        .map_err(sql)?
    else {
        return Ok(GoogleContactsView::default());
    };
    if let Some(url) = v.error.as_deref().and_then(api_error::disabled_url) {
        v.error_code = Some("api_disabled".into());
        v.error_detail = Some(url);
    }
    v.book = conn
        .query_row(
            "SELECT b.id, b.name, b.can_write, (SELECT COUNT(*) FROM contacts c WHERE c.book_id = b.id), b.enabled FROM card_books b WHERE b.google_id = ?1",
            [account],
            |r| Ok(BookView { id: r.get(0)?, name: r.get(1)?, can_write: r.get::<_, i64>(2)? != 0, contacts: r.get(3)?, enabled: r.get::<_, i64>(4)? != 0 }),
        )
        .optional()
        .map_err(sql)?;
    Ok(v)
}

/// The account's book, made when missing.
fn ensure_book(conn: &Connection, account: i64) -> Result<i64, String> {
    conn.execute("INSERT OR IGNORE INTO card_books (google_id, remote_id, name, can_write) VALUES (?1, ?2, ?3, 1)", params![account, BOOK_REMOTE, BOOK_NAME])
        .map_err(sql)?;
    conn.query_row("SELECT id FROM card_books WHERE google_id = ?1 AND remote_id = ?2", params![account, BOOK_REMOTE], |r| r.get(0)).map_err(sql)
}

/// The account's contacts go (Contacts off, or the account disconnected):
/// kept in Rave as its own when `keep`, else forgotten in Rave (contacts of
/// Rave's own that a person took over are Rave's own again). Nothing changes
/// at Google.
pub fn release(conn: &Connection, account: i64, keep: bool) -> Result<(), String> {
    let tx = crate::db::write_tx(conn).map_err(sql)?;
    let books: Vec<i64> = {
        let mut st = tx.prepare("SELECT id FROM card_books WHERE google_id = ?1").map_err(sql)?;
        st.query_map([account], |r| r.get(0)).map_err(sql)?.collect::<Result<_, _>>().map_err(sql)?
    };
    for book in books {
        address_books::detach_book(&tx, book, keep, "google")?;
    }
    tx.execute(
        "UPDATE google_accounts SET contacts = 0, contact_status = NULL, contact_error = NULL, contact_last_ok_at = NULL, contact_summary = NULL WHERE id = ?1",
        [account],
    )
    .map_err(sql)?;
    tx.commit().map_err(sql)
}

fn set_status(conn: &Connection, account: i64, status: &str, error: Option<&str>, ok_at: Option<i64>) -> Result<(), String> {
    conn.execute(
        "UPDATE google_accounts SET contact_status = ?2, contact_error = ?3, contact_last_ok_at = COALESCE(?4, contact_last_ok_at) WHERE id = ?1 AND contacts = 1",
        params![account, status, error, ok_at],
    )
    .map_err(sql)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Persons as Rave reads them
// ---------------------------------------------------------------------------

/// A person's resource name Rave takes (`people/` and a plain id).
fn resource_name(p: &Value) -> Option<&str> {
    let r = p.get("resourceName")?.as_str()?;
    let id = r.strip_prefix("people/")?;
    (!id.is_empty() && id.len() <= 200 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')).then_some(r)
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).map(str::trim).unwrap_or("")
}

fn is_primary(v: &Value) -> bool {
    v.pointer("/metadata/primary").and_then(Value::as_bool) == Some(true)
}

/// The entries of a field, the primary one first (Google's order otherwise),
/// at most [`vcard::MAX_ENTRIES`] read.
fn entries<'a>(p: &'a Value, field: &str) -> Vec<&'a Value> {
    let mut list: Vec<&Value> = p.get(field).and_then(Value::as_array).map(|a| a.iter().take(vcard::MAX_ENTRIES * 2).collect()).unwrap_or_default();
    list.sort_by_key(|v| !is_primary(v));
    list
}

/// The kind of an entry from Google's `type`: the kinds Rave knows, or the
/// label of a type of the user's own.
fn kind_of(entry: &Value, phone: bool) -> Kind {
    let t = text(entry, "type");
    let types: &[&str] = match t.to_ascii_lowercase().as_str() {
        "" | "other" => &[],
        "home" => &["home"],
        "work" => &["work"],
        "mobile" if phone => &["cell"],
        "main" if phone => &["main"],
        "homefax" if phone => &["home", "fax"],
        "workfax" if phone => &["work", "fax"],
        "otherfax" if phone => &["fax"],
        "pager" if phone => &["pager"],
        "workmobile" if phone => &["work", "cell"],
        "workpager" if phone => &["work", "pager"],
        _ => {
            let shown = text(entry, "formattedType");
            return Kind { types: Vec::new(), label: if shown.is_empty() { t.to_string() } else { shown.to_string() } }.cleaned();
        }
    };
    Kind { types: types.iter().map(|t| t.to_string()).collect(), label: String::new() }.cleaned()
}

/// Google's `type` for a kind (a label is a type of the user's own).
fn type_of(kind: &Kind, phone: bool) -> String {
    if !kind.label.is_empty() {
        return kind.label.clone();
    }
    let has = |t: &str| kind.types.iter().any(|x| x == t);
    let t = if phone {
        match () {
            _ if has("work") && has("cell") => "workMobile",
            _ if has("work") && has("pager") => "workPager",
            _ if has("home") && has("fax") => "homeFax",
            _ if has("work") && has("fax") => "workFax",
            _ if has("fax") => "otherFax",
            _ if has("cell") => "mobile",
            _ if has("pager") => "pager",
            _ if has("main") => "main",
            _ if has("home") => "home",
            _ if has("work") => "work",
            _ => "other",
        }
    } else if has("home") {
        "home"
    } else if has("work") {
        "work"
    } else {
        "other"
    };
    t.to_string()
}

fn clip(s: &str, max: usize) -> String {
    crate::calendar::ics::clip_chars(s.trim(), max).trim_end().to_string()
}

fn entry_of(v: &Value, phone: bool) -> Entry {
    let max = if phone { vcard::MAX_PHONE_CHARS } else { vcard::MAX_EMAIL_CHARS + 1 };
    Entry { value: clip(text(v, "value"), max), kind: kind_of(v, phone) }
}

fn postal_of(v: &Value) -> PostalAddress {
    let part = |k: &str| clip(text(v, k), vcard::MAX_ADDRESS_PART_CHARS);
    let street = [part("poBox"), part("extendedAddress"), part("streetAddress")].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n");
    PostalAddress { street, city: part("city"), region: part("region"), postal_code: part("postalCode"), country: part("country"), kind: kind_of(v, false) }.cleaned()
}

fn name_of(p: &Value) -> String {
    let Some(n) = entries(p, "names").into_iter().next() else { return String::new() };
    let shown = [text(n, "displayName"), text(n, "unstructuredName")].into_iter().find(|s| !s.is_empty()).map(str::to_string);
    let name = shown.unwrap_or_else(|| [text(n, "givenName"), text(n, "middleName"), text(n, "familyName")].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" "));
    clip(&name, vcard::MAX_TEXT_CHARS)
}

fn birthday_of(p: &Value) -> String {
    for b in entries(p, "birthdays") {
        if let Some(d) = b.get("date") {
            let num = |k: &str| d.get(k).and_then(Value::as_i64).unwrap_or(0);
            let (y, m, day) = (num("year"), num("month"), num("day"));
            let v = if y > 0 { format!("{y:04}-{m:02}-{day:02}") } else { format!("--{m:02}-{day:02}") };
            let v = vcard::normalize_birthday(&v);
            if !v.is_empty() {
                return v;
            }
        }
        let v = vcard::normalize_birthday(text(b, "text"));
        if !v.is_empty() {
            return v;
        }
    }
    String::new()
}

/// What Rave shows of a person (before the vCard's reading caps).
pub fn fields_of(p: &Value) -> Fields {
    Fields {
        name: name_of(p),
        emails: entries(p, "emailAddresses").into_iter().map(|e| entry_of(e, false)).collect(),
        phones: entries(p, "phoneNumbers").into_iter().map(|e| entry_of(e, true)).collect(),
        company: entries(p, "organizations").first().map(|o| clip(text(o, "name"), vcard::MAX_TEXT_CHARS)).unwrap_or_default(),
        notes: entries(p, "biographies").first().map(|b| clip(text(b, "value"), vcard::MAX_NOTE_CHARS)).unwrap_or_default(),
        birthday: birthday_of(p),
        addresses: entries(p, "addresses").into_iter().map(postal_of).collect(),
    }
    .cleaned()
}

/// The URL of a person's photo, unless it is Google's placeholder.
pub fn photo_src(p: &Value) -> Option<String> {
    entries(p, "photos")
        .into_iter()
        .filter(|ph| ph.get("default").and_then(Value::as_bool) != Some(true))
        .find_map(|ph| ph.get("url").and_then(Value::as_str).map(str::trim).filter(|u| !u.is_empty() && u.len() <= 2000 && !u.chars().any(char::is_control)))
        .map(str::to_string)
}

/// A person as Rave keeps it: the fields it reads (the person's own
/// metadata only for `deleted`). `memberships` is always there (none:
/// empty), so a stored person tells whether its star was read
/// ([`starred_read`]).
fn trimmed(p: &Value) -> Value {
    let mut out = Map::new();
    for k in ["resourceName", "etag", "names", "emailAddresses", "phoneNumbers", "addresses", "organizations", "biographies", "birthdays", "photos", "memberships"] {
        if let Some(v) = p.get(k) {
            out.insert(k.to_string(), v.clone());
        }
    }
    out.entry("memberships").or_insert_with(|| json!([]));
    Value::Object(out)
}

/// Whether a person is in Google's starred group (a favourite).
pub fn starred(p: &Value) -> bool {
    p.get("memberships").and_then(Value::as_array).is_some_and(|m| {
        m.iter().any(|x| x.pointer("/contactGroupMembership/contactGroupResourceName").and_then(Value::as_str) == Some(STARRED_GROUP))
    })
}

/// A stored person's star, unless it was stored before memberships were
/// read (`None`).
fn starred_read(p: &Value) -> Option<bool> {
    p.get("memberships").is_some().then(|| starred(p))
}

/// `p` with its starred membership set to `on` (the rest as they are).
fn with_starred(p: &Value, on: bool) -> Value {
    let mut p = p.clone();
    let mut list: Vec<Value> = p.get("memberships").and_then(Value::as_array).cloned().unwrap_or_default();
    list.retain(|x| x.pointer("/contactGroupMembership/contactGroupResourceName").and_then(Value::as_str) != Some(STARRED_GROUP));
    if on {
        list.push(json!({ "contactGroupMembership": { "contactGroupResourceName": STARRED_GROUP, "contactGroupId": "starred" } }));
    }
    if let Some(o) = p.as_object_mut() {
        o.insert("memberships".into(), Value::Array(list));
    }
    p
}

/// The card's contact follows Google's star: when it changed since the
/// stored person (`had`) it is Google's; when the stored person did not
/// tell (`None`: none stored, or stored before memberships were read) a
/// star at Google stars it and none leaves Rave's mark as it is.
fn follow_star(conn: &Connection, book: i64, href: &str, had: Option<bool>, now: bool) -> Result<(), String> {
    if had == Some(now) || (had.is_none() && !now) {
        return Ok(());
    }
    conn.execute("UPDATE contacts SET is_favorite = ?3 WHERE book_id = ?1 AND card_href = ?2", params![book, href, now]).map_err(sql)?;
    Ok(())
}

/// The star of a stored person whose etag did not change: Google may not
/// give a person a new etag when only its groups change, and persons
/// stored before memberships were read have none.
fn note_star(conn: &Connection, book: i64, href: &str, p: &Value) -> Result<(), String> {
    let stored: Option<String> =
        conn.query_row("SELECT person FROM card_objects WHERE book_id = ?1 AND href = ?2", params![book, href], |r| r.get(0)).optional().map_err(sql)?.flatten();
    let Some(stored) = stored.and_then(|s| serde_json::from_str::<Value>(&s).ok()) else { return Ok(()) };
    let (had, now) = (starred_read(&stored), starred(p));
    if had == Some(now) {
        return Ok(());
    }
    let person = with_starred(&stored, now);
    conn.execute("UPDATE card_objects SET person = ?3 WHERE book_id = ?1 AND href = ?2", params![book, href, person.to_string()]).map_err(sql)?;
    follow_star(conn, book, href, had, now)
}

/// The vCard Rave keeps for a person (with its photo).
pub fn card_raw(p: &Value, photo: Option<&Photo>) -> String {
    let uid = resource_name(p).unwrap_or("people/unknown");
    let card = vcard::new_card(uid, &fields_of(p), chrono::DateTime::UNIX_EPOCH);
    match photo {
        Some(ph) => vcard::with_photo(&card, ph),
        None => card,
    }
}

/// What Rave shows of a person: its vCard read as any other.
pub fn read(p: &Value) -> Fields {
    vcard::parse(&card_raw(p, None)).map(|c| c.fields.cleaned()).unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Writes as Google takes them
// ---------------------------------------------------------------------------

/// An entry of a person sent back: without what Google makes itself.
fn sendable(v: &Value) -> Value {
    let mut v = v.clone();
    if let Some(o) = v.as_object_mut() {
        for k in ["metadata", "formattedType", "formattedValue", "canonicalForm", "formattedProtocol"] {
            o.remove(k);
        }
    }
    v
}

fn names_value(name: &str) -> Value {
    let name = name.trim();
    if name.is_empty() {
        return json!([]);
    }
    match name.rsplit_once(char::is_whitespace) {
        Some((given, family)) => json!([{ "givenName": given.trim(), "familyName": family.trim() }]),
        None => json!([{ "givenName": name }]),
    }
}

/// Every entry of a field as Google sent it, the primary one first (what
/// Rave writes back keeps those it did not read).
fn all_entries<'a>(p: &'a Value, field: &str) -> Vec<&'a Value> {
    let mut list: Vec<&Value> = p.get(field).and_then(Value::as_array).map(|a| a.iter().collect()).unwrap_or_default();
    list.sort_by_key(|v| !is_primary(v));
    list
}

/// The entries of `stored` that no wanted entry took (`used`) and that Rave
/// did not show the user (each shown entry stands for one stored entry read
/// the same, `like`): beyond the caps, too long to read, or a repeat of an
/// address read once. They are not the user's to remove and stay, as a
/// card's do (`vcard::set_lines`); the shown ones not wanted go.
fn keep_unread<T>(stored: &[&Value], used: &HashSet<usize>, shown: &[T], like: impl Fn(&Value, &T) -> bool) -> Vec<Value> {
    let mut seen = HashSet::new();
    for t in shown {
        if let Some(i) = (0..stored.len()).find(|i| !seen.contains(i) && like(stored[*i], t)) {
            seen.insert(i);
        }
    }
    stored.iter().enumerate().filter(|(i, _)| !used.contains(i) && !seen.contains(i)).map(|(_, s)| sendable(s)).collect()
}

/// Entries for `want` (from `shown`, what Rave read): one Google already
/// has the same (as Rave reads it) is sent back as Google wrote it, the
/// others new; those Rave did not read stay ([`keep_unread`]).
fn entries_value(stored: &[&Value], shown: &[Entry], want: &[Entry], phone: bool) -> Value {
    let mut used = HashSet::new();
    let mut out: Vec<Value> = want
        .iter()
        .map(|e| {
            let same = stored.iter().enumerate().find(|(i, s)| {
                let have = entry_of(s, phone);
                !used.contains(i) && have.kind == e.kind && if phone { have.value == e.value } else { have.value.eq_ignore_ascii_case(&e.value) }
            });
            match same {
                Some((i, s)) => {
                    used.insert(i);
                    sendable(s)
                }
                None => json!({ "value": e.value, "type": type_of(&e.kind, phone) }),
            }
        })
        .collect();
    out.extend(keep_unread(stored, &used, shown, |s, e| {
        let have = entry_of(s, phone);
        have.kind == e.kind && if phone { have.value == e.value } else { have.value.eq_ignore_ascii_case(&e.value) }
    }));
    Value::Array(out)
}

fn addresses_value(stored: &[&Value], shown: &[PostalAddress], want: &[PostalAddress]) -> Value {
    let mut used = HashSet::new();
    let mut out: Vec<Value> = want
        .iter()
        .map(|a| match stored.iter().enumerate().find(|(i, s)| !used.contains(i) && postal_of(s) == *a) {
            Some((i, s)) => {
                used.insert(i);
                sendable(s)
            }
            None => {
                let mut o = Map::new();
                for (k, v) in [("streetAddress", &a.street), ("city", &a.city), ("region", &a.region), ("postalCode", &a.postal_code), ("country", &a.country)] {
                    if !v.is_empty() {
                        o.insert(k.into(), json!(v));
                    }
                }
                o.insert("type".into(), json!(type_of(&a.kind, false)));
                Value::Object(o)
            }
        })
        .collect();
    out.extend(keep_unread(stored, &used, shown, |s, a| postal_of(s) == *a));
    Value::Array(out)
}

fn organizations_value(stored: &[&Value], company: &str) -> Value {
    let mut list: Vec<Value> = stored.iter().map(|o| sendable(o)).collect();
    match (list.first_mut(), company.is_empty()) {
        (Some(first), false) => first["name"] = json!(company),
        (None, false) => list.push(json!({ "name": company })),
        (Some(first), true) => {
            if let Some(o) = first.as_object_mut() {
                o.remove("name");
                if o.keys().all(|k| k == "type") {
                    list.remove(0);
                }
            }
        }
        (None, true) => {}
    }
    Value::Array(list)
}

fn birthdays_value(b: &str) -> Value {
    if let Some(md) = b.strip_prefix("--") {
        let (m, d) = md.split_once('-').unwrap_or(("0", "0"));
        return json!([{ "date": { "month": m.parse::<i64>().unwrap_or(0), "day": d.parse::<i64>().unwrap_or(0) } }]);
    }
    let parts: Vec<i64> = b.split('-').filter_map(|x| x.parse().ok()).collect();
    match parts.as_slice() {
        [y, m, d] => json!([{ "date": { "year": y, "month": m, "day": d } }]),
        _ => json!([]),
    }
}

/// The body of an update of `person` (as Rave read it: `had`) to `want`,
/// and the person fields it changes (`updatePersonFields`). Fields that did
/// not change are not in either.
pub fn person_patch(person: &Value, had: &Fields, want: &Fields) -> (Value, Vec<&'static str>) {
    let mut body = Map::new();
    let mut fields = Vec::new();
    if had.name != want.name {
        body.insert("names".into(), names_value(&want.name));
        fields.push("names");
    }
    if had.emails != want.emails {
        body.insert("emailAddresses".into(), entries_value(&all_entries(person, "emailAddresses"), &had.emails, &want.emails, false));
        fields.push("emailAddresses");
    }
    if had.phones != want.phones {
        body.insert("phoneNumbers".into(), entries_value(&all_entries(person, "phoneNumbers"), &had.phones, &want.phones, true));
        fields.push("phoneNumbers");
    }
    if had.addresses != want.addresses {
        body.insert("addresses".into(), addresses_value(&all_entries(person, "addresses"), &had.addresses, &want.addresses));
        fields.push("addresses");
    }
    if had.company != want.company {
        body.insert("organizations".into(), organizations_value(&entries(person, "organizations"), &want.company));
        fields.push("organizations");
    }
    if had.notes != want.notes {
        let v = if want.notes.is_empty() { json!([]) } else { json!([{ "value": want.notes, "contentType": "TEXT_PLAIN" }]) };
        body.insert("biographies".into(), v);
        fields.push("biographies");
    }
    if had.birthday != want.birthday {
        body.insert("birthdays".into(), birthdays_value(&want.birthday));
        fields.push("birthdays");
    }
    (Value::Object(body), fields)
}

/// A new person with `f`.
pub fn new_person(f: &Fields) -> Value {
    let (body, _) = person_patch(&json!({}), &Fields::default(), f);
    body
}

/// The user's change (`had` → `wanted`) on top of Google's newer copy
/// (`server`): each field the user changed, unless Google changed it too to
/// something else; then Google's stays and it is a conflict (`true`).
pub fn merge(had: &Fields, wanted: &Fields, server: &Fields) -> (Fields, bool) {
    let mut conflict = false;
    let mut pick = |w: bool, s: bool, same: bool| -> bool {
        // true: take the user's
        if w && s && !same {
            conflict = true;
            false
        } else {
            w
        }
    };
    macro_rules! field {
        ($f:ident) => {
            if pick(wanted.$f != had.$f, server.$f != had.$f, server.$f == wanted.$f) { wanted.$f.clone() } else { server.$f.clone() }
        };
    }
    let out = Fields {
        name: field!(name),
        emails: field!(emails),
        phones: field!(phones),
        company: field!(company),
        notes: field!(notes),
        birthday: field!(birthday),
        addresses: field!(addresses),
    };
    (out, conflict)
}

/// Of what was sent (`sent`, the user's change merged onto Google's copy),
/// the user's own changes: each field as the user wanted it where that went
/// through, else as they had it (unchanged).
pub fn users_part(had: &Fields, wanted: &Fields, sent: &Fields) -> Fields {
    macro_rules! field {
        ($f:ident) => {
            if sent.$f == wanted.$f { wanted.$f.clone() } else { had.$f.clone() }
        };
    }
    Fields {
        name: field!(name),
        emails: field!(emails),
        phones: field!(phones),
        company: field!(company),
        notes: field!(notes),
        birthday: field!(birthday),
        addresses: field!(addresses),
    }
}

// ---------------------------------------------------------------------------
// The database
// ---------------------------------------------------------------------------

/// What a listing brought.
#[derive(Debug, Default)]
pub struct Listing {
    /// Persons (as kept), not deleted.
    pub people: Vec<Value>,
    /// Resource names deleted at Google (incremental listings).
    pub deleted: Vec<String>,
    /// Persons too large to keep: what Rave has of them stays.
    pub skipped: Vec<String>,
    /// A full listing: what it does not hold is gone.
    pub full: bool,
    pub token: Option<String>,
}

fn stored_etags(conn: &Connection, book: i64) -> Result<HashMap<String, Option<String>>, String> {
    let mut st = conn.prepare("SELECT href, etag FROM card_objects WHERE book_id = ?1").map_err(sql)?;
    st.query_map([book], |r| Ok((r.get(0)?, r.get(1)?))).map_err(sql)?.collect::<Result<_, _>>().map_err(sql)
}

/// Store a person and its contact. Its photo stays when its URL did not
/// change; otherwise it is fetched later ([`GoogleContacts::fill_photos`]).
fn put_person(conn: &Connection, book: i64, p: &Value) -> Result<(), String> {
    let Some(href) = resource_name(p) else { return Ok(()) };
    let src = photo_src(p);
    let old: Option<(String, Option<String>, Option<String>)> = conn
        .query_row("SELECT raw, photo_url, person FROM card_objects WHERE book_id = ?1 AND href = ?2", params![book, href], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .optional()
        .map_err(sql)?;
    let had_star = old.as_ref().and_then(|o| o.2.as_deref()).and_then(|s| serde_json::from_str::<Value>(s).ok()).and_then(|s| starred_read(&s));
    let (photo_url, photo) = match old {
        Some((raw, Some(url), _)) if src.as_deref() == Some(url.as_str()) => (Some(url), vcard::parse(&raw).and_then(|c| c.photo)),
        _ => (None, None),
    };
    let raw = card_raw(p, photo.as_ref());
    let etag = p.get("etag").and_then(Value::as_str);
    conn.execute(
        "INSERT INTO card_objects (book_id, href, url_path, etag, uid, raw, person, photo_src, photo_url) VALUES (?1, ?2, ?2, ?3, ?2, ?4, ?5, ?6, ?7)
         ON CONFLICT (book_id, href) DO UPDATE SET etag = excluded.etag, raw = excluded.raw, person = excluded.person,
            photo_src = excluded.photo_src, photo_url = excluded.photo_url,
            photo_tries = CASE WHEN photo_src IS excluded.photo_src THEN photo_tries ELSE 0 END,
            photo_retry_at = CASE WHEN photo_src IS excluded.photo_src THEN photo_retry_at ELSE NULL END",
        params![book, href, etag, raw, p.to_string(), src, photo_url],
    )
    .map_err(sql)?;
    address_books::apply_card(conn, book, href, vcard::parse(&raw).as_ref())?;
    follow_star(conn, book, href, had_star, starred(p))
}

fn check_limits(conn: &Connection, book: i64) -> Result<(), String> {
    let (cards, bytes): (i64, i64) = conn
        .query_row(
            "SELECT COUNT(*), COALESCE(SUM(length(raw) + COALESCE(length(person), 0)), 0) FROM card_objects WHERE book_id = ?1",
            [book],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(sql)?;
    if cards > MAX_CARDS_PER_BOOK {
        return Err(codes::TOO_MANY_EVENTS.to_string());
    }
    if bytes > MAX_CARD_BYTES {
        return Err(codes::TOO_LARGE.to_string());
    }
    Ok(())
}

/// The account's book while its Contacts are on (`None`: switched off or
/// removed meanwhile: what came is not kept).
fn live_book(conn: &Connection, account: i64) -> Result<Option<i64>, String> {
    conn.query_row(
        "SELECT b.id FROM card_books b JOIN google_accounts g ON g.id = b.google_id WHERE g.id = ?1 AND g.contacts = 1 AND b.enabled = 1",
        [account],
        |r| r.get(0),
    )
    .optional()
    .map_err(sql)
}

/// Persons stored per transaction, so a first sync of thousands does not
/// hold the user's database for long.
pub const STORE_BATCH: usize = 250;

/// Store some of a listing's persons (one transaction). Persons whose etag
/// did not change are left as they are, but for their star ([`note_star`]).
pub fn store_people(conn: &Connection, account: i64, people: &[Value]) -> Result<(), String> {
    let tx = crate::db::write_tx(conn).map_err(sql)?;
    let Some(book) = live_book(&tx, account)? else { return Ok(()) };
    for p in people {
        let Some(href) = resource_name(p) else { continue };
        let etag = p.get("etag").and_then(Value::as_str);
        let known: Option<Option<String>> =
            tx.query_row("SELECT etag FROM card_objects WHERE book_id = ?1 AND href = ?2", params![book, href], |r| r.get(0)).optional().map_err(sql)?;
        if etag.is_some() && known.flatten().as_deref() == etag {
            note_star(&tx, book, href, p)?;
            continue;
        }
        put_person(&tx, book, p)?;
    }
    check_limits(&tx, book)?;
    tx.commit().map_err(sql)
}

/// The end of a listing whose persons are stored ([`store_people`]): what
/// is gone removed, the sync token kept; after the first sync, how it went
/// ([`Summary`]).
pub fn finish_listing(conn: &Connection, account: i64, l: &Listing) -> Result<(), String> {
    let tx = crate::db::write_tx(conn).map_err(sql)?;
    let Some(book) = live_book(&tx, account)? else { return Ok(()) };
    if l.full {
        let keep: HashSet<&str> = l.people.iter().filter_map(resource_name).chain(l.skipped.iter().map(String::as_str)).collect();
        for href in stored_etags(&tx, book)?.keys().filter(|h| !keep.contains(h.as_str())) {
            address_books::remove_card(&tx, book, href)?;
        }
    }
    for href in &l.deleted {
        address_books::remove_card(&tx, book, href)?;
    }
    check_limits(&tx, book)?;
    let first: bool = tx.query_row("SELECT synced_at IS NULL FROM card_books WHERE id = ?1", [book], |r| r.get(0)).map_err(sql)?;
    tx.execute("UPDATE card_books SET sync_token = ?2, synced_at = ?3 WHERE id = ?1", params![book, l.token, chrono::Utc::now().timestamp()]).map_err(sql)?;
    if l.full {
        tx.execute("INSERT OR REPLACE INTO user_meta (key, value) VALUES (?1 || ?2, '1')", params![STARRED_READ_KEY, book]).map_err(sql)?;
    }
    if first {
        let (linked, added): (i64, i64) = tx
            .query_row(
                "SELECT COALESCE(SUM(local_fields IS NOT NULL), 0), COALESCE(SUM(local_fields IS NULL), 0) FROM contacts WHERE book_id = ?1",
                [book],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(sql)?;
        let json = serde_json::to_string(&Summary { linked, added }).map_err(sql)?;
        tx.execute("UPDATE google_accounts SET contact_summary = ?2 WHERE id = ?1", params![account, json]).map_err(sql)?;
    }
    tx.commit().map_err(sql)
}

/// How the first sync went: contacts of Rave's own now linked to a Google
/// contact (same address), and contacts added from Google.
#[derive(Debug, Clone, Copy, Default, Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct Summary {
    pub linked: i64,
    pub added: i64,
}

/// The summary seen: not shown again.
pub fn dismiss_summary(conn: &Connection, account: i64) -> Result<bool, String> {
    Ok(conn.execute("UPDATE google_accounts SET contact_summary = NULL WHERE id = ?1", [account]).map_err(sql)? > 0)
}

/// Photos to fetch: persons whose photo URL is not the one their vCard's
/// photo came from, those not tried yet first; one that failed waits
/// ([`photo_failed`]).
fn pending_photos(conn: &Connection, book: i64, limit: usize, now: i64) -> Result<Vec<(String, String)>, String> {
    let mut st = conn
        .prepare(
            "SELECT href, photo_src FROM card_objects WHERE book_id = ?1 AND photo_src IS NOT NULL AND photo_src IS NOT photo_url
               AND (photo_retry_at IS NULL OR photo_retry_at <= ?3)
             ORDER BY photo_tries, href LIMIT ?2",
        )
        .map_err(sql)?;
    st.query_map(params![book, limit as i64, now], |r| Ok((r.get(0)?, r.get(1)?))).map_err(sql)?.collect::<Result<_, _>>().map_err(sql)
}

/// Longest wait before a photo that failed is tried again.
const PHOTO_RETRY_MAX_SECS: i64 = 7 * 24 * 3600;

/// A photo that could not be fetched (not one Google refused for good:
/// [`set_photo`] with none): tried again after an hour, doubled each time,
/// at most [`PHOTO_RETRY_MAX_SECS`]; a new URL starts over.
fn photo_failed(conn: &Connection, book: i64, href: &str, src: &str, now: i64) -> Result<(), String> {
    conn.execute(
        "UPDATE card_objects SET photo_tries = photo_tries + 1,
                photo_retry_at = ?4 + MIN(3600 * (1 << MIN(photo_tries, 10)), ?5)
          WHERE book_id = ?1 AND href = ?2 AND photo_src = ?3",
        params![book, href, src, now, PHOTO_RETRY_MAX_SECS],
    )
    .map_err(sql)?;
    Ok(())
}

/// A person's photo from `src`, or none (not an image Rave shows): stored
/// unless the person's photo changed meanwhile, or it would take the book
/// over its byte limit (then none).
fn set_photo(conn: &Connection, book: i64, href: &str, src: &str, photo: Option<&Photo>) -> Result<(), String> {
    let tx = crate::db::write_tx(conn).map_err(sql)?;
    let row: Option<(Option<String>, Option<String>)> = tx
        .query_row("SELECT person, photo_src FROM card_objects WHERE book_id = ?1 AND href = ?2", params![book, href], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()
        .map_err(sql)?;
    let Some((Some(person), Some(now_src))) = row else { return Ok(()) };
    if now_src != src {
        return Ok(());
    }
    let p: Value = serde_json::from_str(&person).map_err(sql)?;
    let mut raw = card_raw(&p, photo);
    let put = |raw: &str| -> Result<(), String> {
        tx.execute("UPDATE card_objects SET raw = ?3, photo_url = ?4 WHERE book_id = ?1 AND href = ?2", params![book, href, raw, src]).map_err(sql)?;
        Ok(())
    };
    put(&raw)?;
    if photo.is_some() && check_limits(&tx, book).is_err() {
        raw = card_raw(&p, None);
        put(&raw)?;
    }
    address_books::apply_card(&tx, book, href, vcard::parse(&raw).as_ref())?;
    tx.commit().map_err(sql)
}

/// Where a write goes: the contact's book and person.
struct Located {
    book: i64,
    account: i64,
    href: String,
    raw: String,
    person: Value,
    /// The contact's first address as Rave shows it.
    email: String,
}

fn locate(conn: &Connection, contact: &str) -> Result<Option<Located>, String> {
    conn.query_row(
        "SELECT b.id, b.google_id, o.href, o.raw, o.person, c.email FROM contacts c JOIN card_books b ON b.id = c.book_id
         JOIN card_objects o ON o.book_id = b.id AND o.href = c.card_href WHERE c.id = ?1 AND b.google_id IS NOT NULL",
        [contact],
        |r| {
            let person: Option<String> = r.get(4)?;
            Ok(Located {
                book: r.get(0)?,
                account: r.get(1)?,
                href: r.get(2)?,
                raw: r.get(3)?,
                person: person.and_then(|p| serde_json::from_str(&p).ok()).unwrap_or(Value::Null),
                email: r.get(5)?,
            })
        },
    )
    .optional()
    .map_err(sql)
}

// ---------------------------------------------------------------------------
// Client
// ---------------------------------------------------------------------------

/// Why a call to Google did not give what was asked.
#[derive(Debug, Clone, PartialEq)]
pub enum GError {
    NotFound,
    /// The grant lacks the contacts scope.
    NeedsScope,
    /// 404: the person is gone.
    Gone,
    /// The etag sent is not the person's now (400 `FAILED_PRECONDITION`, 412).
    Stale,
    /// The sync token is no longer taken (410, `EXPIRED_SYNC_TOKEN`).
    Expired,
    /// Google's quota, after backing off.
    Quota,
    /// Too many contacts, or too much for the book (`codes::TOO_MANY_EVENTS`, `codes::TOO_LARGE`).
    Limit(&'static str),
    Google(String),
    Internal(String),
}

impl std::fmt::Display for GError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GError::Google(e) | GError::Internal(e) => write!(f, "{e}"),
            GError::Quota => write!(f, "Google contacts: Google's quota is used up for now"),
            GError::Limit(c) if *c == codes::TOO_LARGE => write!(f, "Google contacts: too much for Rave to keep"),
            GError::Limit(_) => write!(f, "Google contacts: too many contacts for Rave to keep"),
            other => write!(f, "{other:?}"),
        }
    }
}

impl From<GError> for EditError {
    fn from(e: GError) -> Self {
        match e {
            GError::NotFound => EditError::NotFound,
            GError::Gone | GError::Stale | GError::Expired => EditError::Conflict,
            GError::NeedsScope => EditError::Server(FetchFail::new(codes::DENIED).detail("needs_scope")),
            GError::Quota => EditError::Server(FetchFail::new(codes::RATE_LIMITED)),
            GError::Limit(c) => EditError::Server(FetchFail::new(c)),
            GError::Google(m) => EditError::Server(FetchFail::new(codes::HTTP_STATUS).detail(m)),
            GError::Internal(m) => EditError::Internal(m),
        }
    }
}

fn limit_or_internal(e: String) -> GError {
    match e.as_str() {
        codes::TOO_MANY_EVENTS => GError::Limit(codes::TOO_MANY_EVENTS),
        codes::TOO_LARGE => GError::Limit(codes::TOO_LARGE),
        _ => GError::Internal(e),
    }
}

/// How photos are fetched.
pub enum Photos {
    /// Through the image proxy's guarded client.
    Proxy,
    /// From a map of URL → bytes (tests); a URL not in it fails.
    #[cfg(test)]
    Map(std::sync::Arc<std::sync::Mutex<HashMap<String, Vec<u8>>>>),
}

/// What fetching a photo gave.
enum PhotoGot {
    Photo(Photo),
    /// Not one Rave shows (not an image, too large, not Google's host):
    /// not fetched again until the URL changes.
    Refused,
    /// Tried again at a later sync.
    Failed,
}

/// Google Contacts for the connected accounts of [`GoogleCalendar`].
pub struct GoogleContacts<'a> {
    g: &'a GoogleCalendar,
    api: String,
    photos: Photos,
    /// The first wait after a 429 (doubled each time).
    backoff: Duration,
}

impl<'a> GoogleContacts<'a> {
    pub fn new(g: &'a GoogleCalendar) -> Self {
        GoogleContacts { g, api: API.to_string(), photos: Photos::Proxy, backoff: Duration::from_secs(1) }
    }

    #[cfg(test)]
    pub fn with_api(g: &'a GoogleCalendar, api: &str, photos: Photos) -> Self {
        GoogleContacts { g, api: api.to_string(), photos, backoff: Duration::from_millis(5) }
    }

    async fn token(&self, pool: &db::pool::DbPoolManager, user: &str, account: i64) -> Result<String, GError> {
        self.g.access_token(pool, user, account).await.map_err(GError::Google)
    }

    fn wait(&self, attempt: u32, retry_after: Option<u64>) -> Duration {
        let ask = retry_after.map(Duration::from_secs).unwrap_or(self.backoff * 2u32.pow(attempt));
        ask.min(MAX_BACKOFF).max(self.backoff)
    }

    /// Send a request (tried again after a 429 or a rate-limit refusal),
    /// read its JSON answer (`None`: empty).
    async fn send(&self, req: reqwest::RequestBuilder, what: &str) -> Result<Option<Value>, GError> {
        for attempt in 0..=RETRIES {
            let r = req.try_clone().ok_or_else(|| GError::Internal(format!("{what}: request not repeatable")))?;
            let resp = r.send().await.map_err(|e| GError::Google(format!("{what}: {}", e.without_url())))?;
            let status = resp.status().as_u16();
            let retry_after = resp.headers().get(reqwest::header::RETRY_AFTER).and_then(|v| v.to_str().ok()).and_then(|v| v.trim().parse::<u64>().ok());
            if (200..300).contains(&status) {
                let mut resp = resp;
                let mut bytes = Vec::new();
                while let Some(chunk) = resp.chunk().await.map_err(|e| GError::Google(format!("{what}: {}", e.without_url())))? {
                    if bytes.len() + chunk.len() > MAX_ANSWER_BYTES {
                        return Err(GError::Limit(codes::TOO_LARGE));
                    }
                    bytes.extend_from_slice(&chunk);
                }
                if bytes.iter().all(u8::is_ascii_whitespace) {
                    return Ok(None);
                }
                return serde_json::from_slice(&bytes).map(Some).map_err(|e| GError::Google(format!("{what}: {e}")));
            }
            // An error's body is read only so far (it is parsed for its reason).
            let mut resp = resp;
            let mut body = Vec::new();
            while body.len() < MAX_ERROR_BYTES
                && let Ok(Some(chunk)) = resp.chunk().await
            {
                body.extend_from_slice(&chunk[..chunk.len().min(MAX_ERROR_BYTES - body.len())]);
            }
            let e = api_error::parse(&String::from_utf8_lossy(&body));
            let rate_limited = status == 429
                || e.status == "RESOURCE_EXHAUSTED"
                || matches!(e.reason.as_str(), "RATE_LIMIT_EXCEEDED" | "rateLimitExceeded" | "userRateLimitExceeded" | "quotaExceeded");
            if rate_limited {
                if attempt < RETRIES {
                    let wait = self.wait(attempt, retry_after);
                    tracing::warn!(http = status, wait_ms = wait.as_millis() as u64, what, "Google contacts rate-limited; backing off");
                    tokio::time::sleep(wait).await;
                    continue;
                }
                e.log(status, what);
                return Err(GError::Quota);
            }
            return Err(match status {
                404 => GError::Gone,
                410 => GError::Expired,
                412 => GError::Stale,
                400 | 409 if e.reason == "EXPIRED_SYNC_TOKEN" || e.message.to_ascii_lowercase().contains("sync token") => GError::Expired,
                // A stale etag (Google: "Request person.etag is different
                // than the current person.etag"); other failed
                // preconditions are not fixed by fetching the person again.
                400 | 409 if e.status == "ABORTED" || (e.status == "FAILED_PRECONDITION" && e.message.to_ascii_lowercase().contains("etag")) => GError::Stale,
                401 | 403 => {
                    e.log(status, what);
                    match e.refusal(api_error::PEOPLE_SERVICE) {
                        Refusal::NeedsScope => GError::NeedsScope,
                        Refusal::ApiDisabled { url } => GError::Google(api_error::disabled_message("People API", &url)),
                        Refusal::Other => GError::Google(format!("{what}: refused ({status})")),
                    }
                }
                s => {
                    e.log(s, what);
                    GError::Google(format!("{what}: Google answered {s}"))
                }
            });
        }
        Err(GError::Quota)
    }

    /// All of "My Contacts" (`sync_token`: what changed since it).
    async fn list(&self, token: &str, sync_token: Option<&str>) -> Result<Listing, GError> {
        let mut out = Listing { full: sync_token.is_none(), ..Listing::default() };
        let mut page: Option<String> = None;
        let mut bytes = 0usize;
        for _ in 0..MAX_PAGES {
            let mut req = self
                .g
                .http()
                .get(format!("{}/people/me/connections", self.api))
                .bearer_auth(token)
                .query(&[("personFields", PERSON_FIELDS), ("pageSize", PAGE_SIZE), ("requestSyncToken", "true")]);
            if let Some(t) = sync_token {
                req = req.query(&[("syncToken", t)]);
            }
            if let Some(p) = &page {
                req = req.query(&[("pageToken", p)]);
            }
            let v = self.send(req, "Google contacts").await?.unwrap_or_else(|| json!({}));
            for p in v.get("connections").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default() {
                let Some(name) = resource_name(p) else { continue };
                // Deleted and skipped names count as rows and bytes too.
                if p.pointer("/metadata/deleted").and_then(Value::as_bool) == Some(true) {
                    bytes += name.len();
                    out.deleted.push(name.to_string());
                } else {
                    let kept = trimmed(p);
                    let size = kept.to_string().len();
                    if size > MAX_PERSON_BYTES {
                        bytes += name.len();
                        out.skipped.push(name.to_string());
                    } else {
                        bytes += size;
                        out.people.push(kept);
                    }
                }
                if bytes > MAX_LISTING_BYTES {
                    return Err(GError::Limit(codes::TOO_LARGE));
                }
                if out.people.len() as i64 > MAX_CARDS_PER_BOOK || (out.people.len() + out.deleted.len() + out.skipped.len()) as i64 > 2 * MAX_CARDS_PER_BOOK {
                    return Err(GError::Limit(codes::TOO_MANY_EVENTS));
                }
            }
            if let Some(t) = v.get("nextSyncToken").and_then(Value::as_str) {
                out.token = Some(t.to_string());
            }
            page = v.get("nextPageToken").and_then(Value::as_str).filter(|p| !p.is_empty()).map(str::to_string);
            if page.is_none() {
                if !out.skipped.is_empty() {
                    tracing::warn!(skipped = out.skipped.len(), "Google contacts too large to keep were skipped");
                }
                return Ok(out);
            }
        }
        Err(GError::Limit(codes::TOO_MANY_EVENTS))
    }

    /// Sync an account's contacts (when its Contacts switch is on). One at a
    /// time per account: while one runs, another is not started (`Ok`).
    pub async fn sync_account(&self, pool: &db::pool::DbPoolManager, user: &str, account: i64) -> Result<(), String> {
        if !self.g.claim_contact_sync(user, account) {
            tracing::debug!(account, "Google contacts sync already running; not started again");
            return Ok(());
        }
        struct Running<'a>(&'a GoogleCalendar, &'a str, i64);
        impl Drop for Running<'_> {
            fn drop(&mut self) {
                self.0.release_contact_sync(self.1, self.2);
            }
        }
        let _running = Running(self.g, user, account);
        self.sync_account_now(pool, user, account).await
    }

    async fn sync_account_now(&self, pool: &db::pool::DbPoolManager, user: &str, account: i64) -> Result<(), String> {
        let state = db::pool::with_user_db(pool, user, move |c| {
            c.query_row("SELECT contacts, scopes FROM google_accounts WHERE id = ?1", [account], |r| Ok((r.get::<_, i64>(0)? != 0, r.get::<_, Option<String>>(1)?)))
                .optional()
                .map_err(sql)
        })
        .await?;
        let Some((true, scopes)) = state else { return Ok(()) };
        if !has_contacts_scope(scopes.as_deref()) {
            return db::pool::with_user_db(pool, user, move |c| set_status(c, account, "needs_scope", None, None)).await;
        }
        let result = self.sync_people(pool, user, account).await;
        let now = chrono::Utc::now().timestamp();
        let (status, error, ok_at) = match &result {
            Ok(()) => ("ok", None, Some(now)),
            Err(GError::NeedsScope) => ("needs_scope", None, None),
            Err(e) => ("error", Some(e.to_string()), None),
        };
        db::pool::with_user_db(pool, user, move |c| set_status(c, account, status, error.as_deref(), ok_at)).await?;
        result.map_err(|e| e.to_string())
    }

    async fn sync_people(&self, pool: &db::pool::DbPoolManager, user: &str, account: i64) -> Result<(), GError> {
        let (book, sync_token, synced_at) = db::pool::with_user_db(pool, user, move |c| {
            let book = ensure_book(c, account)?;
            address_books::reread_book(c, book)?;
            let (t, at) = c.query_row("SELECT sync_token, synced_at FROM card_books WHERE id = ?1", [book], |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<i64>>(1)?))).map_err(sql)?;
            // Memberships never read in full yet: no token ([`STARRED_READ_KEY`]).
            let read: bool = c.query_row("SELECT EXISTS(SELECT 1 FROM user_meta WHERE key = ?1 || ?2)", params![STARRED_READ_KEY, book], |r| r.get(0)).map_err(sql)?;
            Ok((book, t.filter(|_| read), at))
        })
        .await
        .map_err(GError::Internal)?;
        let now = chrono::Utc::now().timestamp();
        let usable = sync_token.filter(|_| synced_at.is_some_and(|at| now - at < TOKEN_MAX_AGE_SECS));
        let token = self.token(pool, user, account).await?;
        let listing = match self.list(&token, usable.as_deref()).await {
            Err(GError::Expired) if usable.is_some() => {
                tracing::info!(account, "Google contacts sync token expired; listing them all");
                self.list(&token, None).await?
            }
            r => r?,
        };
        // In batches, each its own transaction (other requests get the
        // database in between), then what is gone and the token.
        for chunk in listing.people.chunks(STORE_BATCH) {
            let chunk = chunk.to_vec();
            db::pool::with_user_db(pool, user, move |c| store_people(c, account, &chunk)).await.map_err(limit_or_internal)?;
        }
        db::pool::with_user_db(pool, user, move |c| finish_listing(c, account, &listing)).await.map_err(limit_or_internal)?;
        self.fill_photos(pool, user, book).await;
        Ok(())
    }

    async fn fetch_photo(&self, url: &str) -> PhotoGot {
        let got = match &self.photos {
            Photos::Proxy => {
                let Ok(u) = url::Url::parse(url) else { return PhotoGot::Refused };
                if crate::image_proxy::Targets::GooglePhotos.check(&u).is_err() {
                    return PhotoGot::Refused;
                }
                let Some(proxy) = crate::image_proxy::global() else { return PhotoGot::Failed };
                match proxy.fetch_capped(url, vcard::MAX_PHOTO_BYTES, crate::image_proxy::Targets::GooglePhotos).await {
                    Ok((bytes, _)) => Some(bytes),
                    Err(crate::image_proxy::FetchError::NotAllowed(_)) => return PhotoGot::Refused,
                    Err(e) => {
                        tracing::warn!(error = %e, "Google contact photo not fetched");
                        return PhotoGot::Failed;
                    }
                }
            }
            #[cfg(test)]
            Photos::Map(m) => m.lock().unwrap().get(url).cloned(),
        };
        match got.map(Photo::of_bytes) {
            Some(Some(p)) => PhotoGot::Photo(p),
            Some(None) => PhotoGot::Refused,
            None => PhotoGot::Failed,
        }
    }

    /// Fetch photos whose URL changed (at most [`PHOTOS_PER_SYNC`]).
    async fn fill_photos(&self, pool: &db::pool::DbPoolManager, user: &str, book: i64) {
        let now = chrono::Utc::now().timestamp();
        let Ok(pending) = db::pool::with_user_db(pool, user, move |c| pending_photos(c, book, PHOTOS_PER_SYNC, now)).await else { return };
        for (href, src) in pending {
            let photo = match self.fetch_photo(&src).await {
                PhotoGot::Photo(p) => Some(p),
                PhotoGot::Refused => None,
                PhotoGot::Failed => {
                    if let Err(e) = db::pool::with_user_db(pool, user, move |c| photo_failed(c, book, &href, &src, now)).await {
                        tracing::warn!(error = %e, "Google contact photo failure not recorded");
                    }
                    continue;
                }
            };
            if let Err(e) = db::pool::with_user_db(pool, user, move |c| set_photo(c, book, &href, &src, photo.as_ref())).await {
                tracing::warn!(error = %e, "Google contact photo not stored");
            }
        }
    }

    /// Turn Contacts on for an account (`Ok(true)`: the grant lacks the
    /// contacts scope; the switch is on and waits for the user's approval)
    /// or off (its contacts kept in Rave as its own when `keep`). The caller
    /// syncs after turning it on.
    pub async fn set_enabled(&self, pool: &db::pool::DbPoolManager, user: &str, account: i64, on: bool, keep: bool) -> Result<bool, GError> {
        let scopes = db::pool::with_user_db(pool, user, move |c| {
            c.query_row("SELECT scopes FROM google_accounts WHERE id = ?1", [account], |r| r.get::<_, Option<String>>(0)).optional().map_err(sql)
        })
        .await
        .map_err(GError::Internal)?
        .ok_or(GError::NotFound)?;
        if !on {
            db::pool::with_user_db(pool, user, move |c| release(c, account, keep)).await.map_err(GError::Internal)?;
            return Ok(false);
        }
        let needs = !has_contacts_scope(scopes.as_deref());
        let status = if needs { "needs_scope" } else { "pending" };
        db::pool::with_user_db(pool, user, move |c| {
            c.execute("UPDATE google_accounts SET contacts = 1, contact_status = ?2, contact_error = NULL WHERE id = ?1", params![account, status]).map_err(sql)?;
            ensure_book(c, account).map(|_| ())
        })
        .await
        .map_err(GError::Internal)?;
        Ok(needs)
    }

    // -----------------------------------------------------------------------
    // Writes
    // -----------------------------------------------------------------------

    async fn get_person(&self, token: &str, href: &str) -> Result<Value, GError> {
        let req = self.g.http().get(format!("{}/{href}", self.api)).bearer_auth(token).query(&[("personFields", PERSON_FIELDS)]);
        self.send(req, "Google contact").await?.ok_or_else(|| GError::Google("Google contact: no answer".into()))
    }

    /// Store a person Google gave back (as a sync would).
    async fn keep_person(&self, pool: &db::pool::DbPoolManager, user: &str, account: i64, book: i64, p: Value) -> Result<(), EditError> {
        let p = trimmed(&p);
        db::pool::with_user_db(pool, user, move |c| {
            let tx = crate::db::write_tx(c).map_err(sql)?;
            if live_book(&tx, account)? != Some(book) {
                return Ok(());
            }
            put_person(&tx, book, &p)?;
            tx.commit().map_err(sql)
        })
        .await
        .map_err(EditError::Internal)
    }

    async fn forget(&self, pool: &db::pool::DbPoolManager, user: &str, book: i64, href: &str) -> Result<(), EditError> {
        let href = href.to_string();
        db::pool::with_user_db(pool, user, move |c| address_books::remove_card(c, book, &href)).await.map_err(EditError::Internal)
    }

    async fn contact_after(pool: &db::pool::DbPoolManager, user: &str, book: i64, href: &str) -> Result<Contact, EditError> {
        let href = href.to_string();
        db::pool::with_user_db(pool, user, move |c| address_books::contact_of_card(c, book, &href))
            .await
            .map_err(EditError::Internal)?
            .ok_or_else(|| EditError::Invalid("Another contact already has this address".into()))
    }

    async fn needs_scope(pool: &db::pool::DbPoolManager, user: &str, account: i64) -> Result<(), EditError> {
        let scopes = db::pool::with_user_db(pool, user, move |c| {
            c.query_row("SELECT scopes FROM google_accounts WHERE id = ?1", [account], |r| r.get::<_, Option<String>>(0)).optional().map_err(sql)
        })
        .await
        .map_err(EditError::Internal)?
        .ok_or(EditError::NotFound)?;
        if has_contacts_scope(scopes.as_deref()) { Ok(()) } else { Err(GError::NeedsScope.into()) }
    }

    /// Create a contact in an account's book. Returns the contact made from it.
    pub async fn create_contact(&self, pool: &db::pool::DbPoolManager, user: &str, book: i64, fields: &Fields) -> Result<Contact, EditError> {
        let fields = fields.clone().cleaned();
        if fields.is_blank() {
            return Err(EditError::Invalid("A contact needs a name, an address, a phone number or a company".into()));
        }
        let account = db::pool::with_user_db(pool, user, move |c| {
            c.query_row(
                "SELECT g.id FROM card_books b JOIN google_accounts g ON g.id = b.google_id WHERE b.id = ?1 AND g.contacts = 1 AND b.enabled = 1",
                [book],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(sql)
        })
        .await
        .map_err(EditError::Internal)?
        .ok_or(EditError::NotFound)?;
        Self::needs_scope(pool, user, account).await?;
        // Refused before anything is written: a person left at Google would
        // come back as a second one when the user tries again.
        let check = fields.clone();
        if !db::pool::with_user_db(pool, user, move |c| address_books::would_get_contact(c, book, &check)).await.map_err(EditError::Internal)? {
            return Err(EditError::Invalid("Another contact already has this address".into()));
        }
        let token = self.token(pool, user, account).await?;
        let req = self.g.http().post(format!("{}/people:createContact", self.api)).bearer_auth(&token).query(&[("personFields", PERSON_FIELDS)]).json(&new_person(&fields));
        let p = self.send(req, "Google contact create").await?.ok_or_else(|| GError::Google("Google contact create: no answer".into()))?;
        let href = resource_name(&p).ok_or_else(|| GError::Google("Google contact create: no resource name".into()))?.to_string();
        self.keep_person(pool, user, account, book, p).await?;
        Self::contact_after(pool, user, book, &href).await
    }

    /// Change a contact that comes from Google: only the fields the user
    /// changed are sent, with the stored etag; on a newer copy at Google, see
    /// [`merge`]. Returns the contact as stored after.
    pub async fn update_contact(&self, pool: &db::pool::DbPoolManager, user: &str, contact_id: &str, wanted: &Fields) -> Result<Contact, EditError> {
        let wanted = wanted.clone().cleaned();
        if wanted.is_blank() {
            return Err(EditError::Invalid("A contact needs a name, an address, a phone number or a company".into()));
        }
        let id = contact_id.to_string();
        let loc = db::pool::with_user_db(pool, user, move |c| locate(c, &id)).await.map_err(EditError::Internal)?.ok_or(EditError::NotFound)?;
        let had = vcard::parse(&loc.raw).map(|c| c.fields.cleaned()).unwrap_or_default();
        // Compared like with like: the form has the contact's addresses (a
        // taken-over contact's own one first, in its own spelling), the
        // stored card Google's. A case-only difference is none, and unless
        // the user chose another first address, Google's order stays (its
        // primary is not changed by the way Rave shows them).
        let mut wanted = wanted.spelled_as(&had);
        if wanted.emails.first().is_some_and(|e| e.value.eq_ignore_ascii_case(&loc.email)) {
            wanted = wanted.in_order_of(&had);
        }
        if had == wanted {
            return Self::contact_after(pool, user, loc.book, &loc.href).await;
        }
        Self::needs_scope(pool, user, loc.account).await?;
        let token = self.token(pool, user, loc.account).await?;
        let (mut person, mut base, mut target) = (loc.person.clone(), had.clone(), wanted.clone());
        let mut conflict = false;
        for attempt in 0..2 {
            let (mut body, fields) = person_patch(&person, &base, &target);
            if fields.is_empty() {
                break;
            }
            // The person's top-level etag. Google's reference for
            // `updateContact` asks for `person.metadata.sources` with each
            // source's etag; the API takes the top-level etag (edits made
            // from Rave reach Google with it), so that is what is sent.
            body["etag"] = person.get("etag").cloned().unwrap_or(Value::Null);
            let req = self
                .g
                .http()
                .patch(format!("{}/{}:updateContact", self.api, loc.href))
                .bearer_auth(&token)
                .query(&[("updatePersonFields", fields.join(",").as_str()), ("personFields", PERSON_FIELDS)])
                .json(&body);
            match self.send(req, "Google contact update").await {
                Ok(Some(p)) => {
                    self.keep_person(pool, user, loc.account, loc.book, p).await?;
                    break;
                }
                Ok(None) => return Err(GError::Google("Google contact update: no answer".into()).into()),
                Err(GError::Stale) if attempt == 0 => {
                    // Changed at Google meanwhile: its copy, the user's fields on top.
                    tracing::warn!(account = loc.account, "Google contact changed at Google meanwhile; merging");
                    let fresh = match self.get_person(&token, &loc.href).await {
                        Err(GError::Gone) => {
                            self.forget(pool, user, loc.book, &loc.href).await?;
                            return Err(EditError::Conflict);
                        }
                        r => trimmed(&r?),
                    };
                    self.keep_person(pool, user, loc.account, loc.book, fresh.clone()).await?;
                    base = read(&fresh);
                    let (merged, clash) = merge(&had, &wanted, &base);
                    (person, target, conflict) = (fresh, merged, clash);
                }
                Err(GError::Stale) => return Err(EditError::Conflict),
                Err(GError::Gone) => {
                    self.forget(pool, user, loc.book, &loc.href).await?;
                    return Err(EditError::Conflict);
                }
                Err(e) => return Err(e.into()),
            }
        }
        // What a contact of Rave's own taken over keeps of the edit: only the
        // user's changes that went to Google, never Google's side of a conflict.
        let (id, kept) = (contact_id.to_string(), users_part(&had, &wanted, &target));
        db::pool::with_user_db(pool, user, move |c| address_books::keep_edit(c, &id, &had, &kept)).await.map_err(EditError::Internal)?;
        if conflict {
            tracing::warn!(account = loc.account, "Google contact: a field changed both in Rave and at Google; Google's kept");
            return Err(EditError::Conflict);
        }
        Self::contact_after(pool, user, loc.book, &loc.href).await
    }

    /// Star or unstar a contact that comes from Google: its person added to
    /// or removed from Google's starred group (`members:modify`; a person's
    /// memberships cannot be changed with `updateContact`). The stored person
    /// gets the change too, so the next sync sees no change of the star
    /// unless Google's changes again.
    pub async fn set_starred(&self, pool: &db::pool::DbPoolManager, user: &str, contact_id: &str, on: bool) -> Result<(), EditError> {
        let id = contact_id.to_string();
        let loc = db::pool::with_user_db(pool, user, move |c| locate(c, &id)).await.map_err(EditError::Internal)?.ok_or(EditError::NotFound)?;
        Self::needs_scope(pool, user, loc.account).await?;
        let token = self.token(pool, user, loc.account).await?;
        let list = if on { "resourceNamesToAdd" } else { "resourceNamesToRemove" };
        let req = self.g.http().post(format!("{}/{STARRED_GROUP}/members:modify", self.api)).bearer_auth(&token).json(&Value::Object(Map::from_iter([(list.to_string(), json!([loc.href]))])));
        let answer = match self.send(req, "Google contact star").await {
            Ok(a) => a.unwrap_or_else(|| json!({})),
            Err(e) => return Err(e.into()),
        };
        let named = |k: &str| answer.get(k).and_then(Value::as_array).is_some_and(|a| a.iter().any(|x| x.as_str() == Some(loc.href.as_str())));
        if named("notFoundResourceNames") {
            // Gone at Google meanwhile.
            self.forget(pool, user, loc.book, &loc.href).await?;
            return Err(EditError::Conflict);
        }
        if named("canNotRemoveLastContactGroupResourceNames") {
            return Err(GError::Google("Google contact star: Google kept the contact in its starred group".into()).into());
        }
        let (book, href, person) = (loc.book, loc.href.clone(), with_starred(&loc.person, on));
        db::pool::with_user_db(pool, user, move |c| {
            let tx = crate::db::write_tx(c).map_err(sql)?;
            if !person.is_null() {
                tx.execute("UPDATE card_objects SET person = ?3 WHERE book_id = ?1 AND href = ?2", params![book, href, person.to_string()]).map_err(sql)?;
            }
            tx.execute("UPDATE contacts SET is_favorite = ?3 WHERE book_id = ?1 AND card_href = ?2", params![book, href, on]).map_err(sql)?;
            tx.commit().map_err(sql)
        })
        .await
        .map_err(EditError::Internal)
    }

    /// Delete a contact that comes from Google, at Google too.
    pub async fn delete_contact(&self, pool: &db::pool::DbPoolManager, user: &str, contact_id: &str) -> Result<(), EditError> {
        let id = contact_id.to_string();
        let loc = db::pool::with_user_db(pool, user, move |c| locate(c, &id)).await.map_err(EditError::Internal)?.ok_or(EditError::NotFound)?;
        Self::needs_scope(pool, user, loc.account).await?;
        let token = self.token(pool, user, loc.account).await?;
        let req = self.g.http().delete(format!("{}/{}:deleteContact", self.api, loc.href)).bearer_auth(&token);
        match self.send(req, "Google contact delete").await {
            Ok(_) | Err(GError::Gone) => {}
            Err(e) => return Err(e.into()),
        }
        self.forget(pool, user, loc.book, &loc.href).await?;
        // A contact that was Rave's own before goes too: the user deleted it.
        let id = contact_id.to_string();
        db::pool::with_user_db(pool, user, move |c| db::contacts::delete_contact(c, &id).map(|_| ())).await.map_err(EditError::Internal)
    }
}

#[cfg(test)]
#[path = "google_tests.rs"]
mod tests;
