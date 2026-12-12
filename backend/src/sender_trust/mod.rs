//! Sender trust (issue #48): what the receiving server found when it checked
//! a message's DKIM signatures, SPF and DMARC, and warnings about senders
//! that pretend to be someone else. Shown in the reading pane; nothing is
//! ever blocked or moved.
//!
//! # Which `Authentication-Results` header is believed
//!
//! Anyone can write an `Authentication-Results` header into the mail they
//! send, so a header is only believed when it was written by a server the
//! user relies on, and only the newest one (the topmost: each server adds its
//! headers above the ones already there) is looked at:
//!
//! - **Mail that arrived in this mailbox directly**: the topmost header of
//!   the message, when its authserv-id is one the administrator listed in
//!   `TRUSTED_AUTHSERV_IDS` (the receiving mail server's name) or one the
//!   user chose to trust from the message itself ("Trust this server").
//!   If the receiving server writes no header of its own the topmost one may
//!   come from anywhere, which is why nothing is trusted by default. A
//!   server that writes one header per check (OpenDKIM, OpenDMARC and an SPF
//!   milter each add their own) has them read together: the headers right
//!   below the topmost one with the same authserv-id, up to the first other
//!   header, fill in the checks the ones above them lack.
//! - **Mail fetched from another account**: Rave adds `X-Rave-Fetched-From`
//!   above the message it fetched, so the headers below it are the source's,
//!   and right below it `X-Rave-Fetch-Token`, a random value made for that
//!   delivery and kept in the account's fetch ledger. The topmost header
//!   below those lines is read, when its authserv-id is the source's known
//!   one (Google: `mx.google.com`; Microsoft: see below) or one the user
//!   trusted for that account. The message's Message-ID must be in the
//!   ledger of the account the line names, with the same token: a sender can
//!   write both lines into direct mail (and get a Message-ID into the ledger
//!   by sending the message to the other account first), but cannot know the
//!   token. Mail fetched before tokens existed shows as "not checked".
//! - **Microsoft** (Microsoft 365, Outlook.com) writes its header without an
//!   authserv-id, so it cannot be told from one a sender wrote by its name.
//!   It is believed only for a verified fetched message that also carries
//!   `X-MS-Exchange-Organization-AuthAs: Anonymous`: Exchange's header
//!   firewall removes `X-MS-Exchange-Organization-*` headers from incoming
//!   mail, so only Exchange wrote it, and it marks mail from outside the
//!   organization, which Exchange always gives a header of its own (the
//!   topmost). Mail without it (from inside the organization, or a server
//!   that drops these headers) is "not checked". A header without an
//!   authserv-id is never believed for direct mail.
//!
//! An authserv-id matches a trusted one when they are equal or share their
//! registrable domain (`mx1.example.com` and `mx2.example.com`).
//!
//! When no header can be believed the message is "not checked". Rave does not
//! verify DKIM itself: the public key would have to be looked up in DNS when
//! the message is opened, which tells the sender's DNS server that (and
//! when) it was read, and keys are rotated, so old mail would fail.

pub mod auth_results;
pub mod lookalike;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

pub use auth_results::{MethodResult, Outcome};
pub use lookalike::LookalikeReason;

use crate::smtp::identity::registrable_domain;

/// Who made Rave trust the server whose results are shown.
#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub enum TrustedBy {
    /// `TRUSTED_AUTHSERV_IDS` in the server's configuration.
    Admin,
    /// The connected account's provider (Google, Microsoft).
    Provider,
    /// The user, with "Trust this server" on a message.
    User,
}

/// A warning about the sender. Never blocks anything.
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub enum TrustWarning {
    /// The trusted server found that the message fails DMARC: the From
    /// domain's owner says mail like this is not theirs.
    DmarcFail { domain: Option<String> },
    /// The display name holds an email address other than the sender's.
    NameShowsAddress { address: String },
    /// The display name is a contact's name, but the address is not one of
    /// that contact's (nor one the user has written to).
    NameMatchesContact { contact: String },
    /// The display name names one of the user's own domains, the address is
    /// from another one.
    NameMentionsOwnDomain { domain: String },
    /// The sender's domain looks like `like` (a domain the user knows, or a
    /// well-known brand). `like` is `None` for a name that only mixes scripts.
    LookalikeDomain { domain: String, like: Option<String>, reason: LookalikeReason },
}

/// A message's sender trust, for the reading pane (`MessageDetailResponse`).
#[derive(Serialize, Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct SenderTrust {
    /// Results from a trusted server were found: `dkim`, `spf` and `dmarc`.
    pub checked: bool,
    /// The server whose results are shown (or, unchecked, the `candidate`'s).
    /// `None` with `checked` for a header without one (Microsoft).
    pub authserv_id: Option<String>,
    pub trusted_by: Option<TrustedBy>,
    /// Fetched mail: the connected account (as `X-Rave-Fetched-From` names
    /// it) whose server's results count.
    pub via_account: Option<String>,
    pub dkim: Vec<MethodResult>,
    pub spf: Option<MethodResult>,
    pub dmarc: Option<MethodResult>,
    /// Not checked: the authserv-id of the newest header, which the user may
    /// choose to trust if it is their receiving server (or the account's).
    pub candidate: Option<String>,
    pub warnings: Vec<TrustWarning>,
}

/// A trusted authserv-id. `""` stands for "a header without one" (Microsoft).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustedId {
    pub id: String,
    pub by: TrustedBy,
}

/// The fetch account a message verifiably came from (its token matched the
/// ledger, see the module comment).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchedScope {
    pub account_id: i64,
    pub name: String,
    pub trusted: Vec<TrustedId>,
}

/// Which servers' headers may be believed for one message.
#[derive(Debug, Clone, Default)]
pub struct Scope {
    pub direct: Vec<TrustedId>,
    pub fetched: Option<FetchedScope>,
}

/// The known authserv-id of a provider's incoming mail, for a fetch account.
pub fn provider_ids(auth: &str, host: &str) -> Vec<String> {
    let host = host.to_ascii_lowercase();
    if auth == "google" || host == "imap.gmail.com" || host == "imap.googlemail.com" {
        vec!["mx.google.com".into()]
    } else if auth == "microsoft" || host == "outlook.office365.com" || host == "imap-mail.outlook.com" {
        vec![String::new()]
    } else {
        Vec::new()
    }
}

/// `TRUSTED_AUTHSERV_IDS`: names separated by commas or spaces, lower case.
pub fn parse_id_list(s: &str) -> Vec<String> {
    s.split([',', ' ', '\t', '\n']).map(|p| p.trim().to_ascii_lowercase()).filter(|p| !p.is_empty()).collect()
}

/// Whether a header's authserv-id (`None`: it has none) is a trusted one.
pub fn id_matches(found: Option<&str>, trusted: &str) -> bool {
    match found {
        None => trusted.is_empty(),
        Some(_) if trusted.is_empty() => false,
        Some(f) => {
            f.eq_ignore_ascii_case(trusted)
                || matches!((registrable_domain(f), registrable_domain(trusted)), (Some(a), Some(b)) if a == b)
        }
    }
}

/// What `select` read from the headers.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Selection {
    pub checked: bool,
    pub authserv_id: Option<String>,
    pub trusted_by: Option<TrustedBy>,
    pub via_account: Option<String>,
    pub results: auth_results::AuthResults,
    pub candidate: Option<String>,
    /// The scope the result belongs to: `Some(account)` for fetched mail.
    pub account_id: Option<i64>,
}

const AR: &str = "authentication-results";
const MARKER: &str = "x-rave-fetched-from";
const TOKEN: &str = "x-rave-fetch-token";

/// The trust token below the topmost `X-Rave-Fetched-From` line (the one
/// Rave added when it delivered the message), when the next header is one.
pub fn fetch_token_in(raw_headers: &str) -> Option<String> {
    let headers = crate::unsubscribe::unfolded_headers(raw_headers);
    let m = headers.iter().position(|(n, _)| n == MARKER)?;
    let (n, v) = headers.get(m + 1)?;
    let v = v.trim();
    (n == TOKEN && !v.is_empty()).then(|| v.to_string())
}

/// Exchange's mark of mail from outside the organization (see the module
/// comment): the first `X-MS-Exchange-Organization-AuthAs` says `Anonymous`.
fn exchange_external(headers: &[(String, String)]) -> bool {
    headers
        .iter()
        .find(|(n, _)| n == "x-ms-exchange-organization-authas")
        .is_some_and(|(_, v)| v.trim().eq_ignore_ascii_case("anonymous"))
}

/// Pick the header to believe (see the module comment).
pub fn select(raw_headers: &str, scope: &Scope) -> Selection {
    let headers = crate::unsubscribe::unfolded_headers(raw_headers);
    let first_ar = headers.iter().position(|(n, _)| n == AR);
    let marker = headers.iter().position(|(n, _)| n == MARKER);
    let fetched = match (&scope.fetched, marker) {
        (Some(f), Some(m)) if first_ar.is_none_or(|a| a > m) => Some((f, m)),
        _ => None,
    };
    let (start, trusted, via, account_id) = match fetched {
        Some((f, m)) => (m + 1, f.trusted.as_slice(), Some(f.name.clone()), Some(f.account_id)),
        None => (0, scope.direct.as_slice(), None, None),
    };
    let mut sel = Selection { via_account: via, account_id, ..Default::default() };
    let below = &headers[start..];
    let Some((at, mut top)) = below.iter().enumerate().filter(|(_, (n, _))| n == AR).find_map(|(i, (_, v))| auth_results::parse(v).map(|r| (i, r)))
    else {
        return sel;
    };
    let found = trusted.iter().find(|t| id_matches(top.authserv_id.as_deref(), &t.id));
    // A header without an authserv-id: only Microsoft's, and only when
    // Exchange marked the message as coming from outside.
    let found = found.filter(|t| !t.id.is_empty() || (fetched.is_some() && exchange_external(below)));
    match found {
        Some(t) => {
            // Direct mail: the same server's headers right below it (one
            // per milter) fill in what it lacks.
            if fetched.is_none()
                && let Some(id) = top.authserv_id.clone()
            {
                for (n, v) in &below[at + 1..] {
                    let Some(next) = (n == AR).then(|| auth_results::parse(v)).flatten() else { break };
                    if !next.authserv_id.as_deref().is_some_and(|i| i.eq_ignore_ascii_case(&id)) {
                        break;
                    }
                    if top.dkim.is_empty() {
                        top.dkim = next.dkim;
                    }
                    top.spf = top.spf.or(next.spf);
                    top.dmarc = top.dmarc.or(next.dmarc);
                }
            }
            sel.checked = true;
            sel.trusted_by = Some(t.by);
            sel.authserv_id = top.authserv_id.clone();
            sel.results = top;
        }
        None => {
            sel.candidate = top.authserv_id.clone();
            sel.authserv_id = top.authserv_id;
        }
    }
    sel
}

/// What the user's data says about senders, for the warnings.
#[derive(Debug, Clone, Default)]
pub struct Known {
    /// Registrable domains of the user's own addresses.
    pub own_domains: HashSet<String>,
    /// The user's own addresses (lower case).
    pub own_addresses: HashSet<String>,
    /// Registrable domains the user writes to or has contacts at (kept per
    /// database between messages, see `correspondent_domains`).
    pub correspondent_domains: Arc<BTreeSet<String>>,
    /// Addresses of the contacts named like the sender's display name.
    pub name_contacts: Vec<String>,
    /// The user has written to the sender's address.
    pub written_to_sender: bool,
}

static EMBEDDED_ADDRESS: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*\.[A-Za-z]{2,}").expect("valid regex"));

/// The registrable domain of an address's domain, lower case.
fn address_domain(address: &str) -> Option<String> {
    let (_, d) = address.trim().rsplit_once('@')?;
    registrable_domain(d)
}

/// The warnings for a sender.
pub fn warnings(from_name: &str, from_address: &str, sel: &Selection, known: &Known) -> Vec<TrustWarning> {
    let mut out = Vec::new();
    if sel.checked
        && let Some(d) = &sel.results.dmarc
        && d.result == Outcome::Fail
    {
        out.push(TrustWarning::DmarcFail { domain: d.domain.clone() });
    }
    let address = from_address.trim().to_ascii_lowercase();
    let sender_domain = address_domain(&address);
    let name = from_name.trim();

    // Another address in the name, on another domain: `support@example.org`
    // as the name of `noreply@example.org` is the same sender.
    let mut shows_address = false;
    for m in EMBEDDED_ADDRESS.find_iter(name) {
        let shown = m.as_str().trim_matches('.').to_ascii_lowercase();
        if shown != address && address_domain(&shown) != sender_domain {
            out.push(TrustWarning::NameShowsAddress { address: shown });
            shows_address = true;
            break;
        }
    }

    if !known.name_contacts.is_empty()
        && !known.written_to_sender
        && !known.name_contacts.iter().any(|c| c.eq_ignore_ascii_case(&address))
    {
        out.push(TrustWarning::NameMatchesContact { contact: known.name_contacts[0].clone() });
    }

    let sender_is_own = sender_domain.as_ref().is_some_and(|d| known.own_domains.contains(d));
    if !shows_address && !sender_is_own {
        let lower = name.to_lowercase();
        let mut own: Vec<&String> = known.own_domains.iter().collect();
        own.sort();
        if let Some(d) = own.into_iter().find(|d| mentions(&lower, d)) {
            out.push(TrustWarning::NameMentionsOwnDomain { domain: d.clone() });
        }
    }

    if let Some(d) = sender_domain
        && !known.own_domains.contains(&d)
        && !known.correspondent_domains.contains(&d)
        && !lookalike::well_known(&d)
    {
        let mut own: Vec<&str> = known.own_domains.iter().map(String::as_str).collect();
        own.sort_unstable();
        let mine = own.into_iter().chain(known.correspondent_domains.iter().map(String::as_str));
        let found = lookalike::find(&d, mine, false).or_else(|| lookalike::find(&d, lookalike::BRANDS.iter().copied(), true));
        match found {
            Some((like, reason)) => out.push(TrustWarning::LookalikeDomain { domain: d, like: Some(like), reason }),
            None if lookalike::mixed_script(&d) => {
                out.push(TrustWarning::LookalikeDomain { domain: d, like: None, reason: LookalikeReason::MixedScript })
            }
            None => {}
        }
    }
    out
}

/// Whether `text` names `domain` as a word of its own (not `notexample.com`).
fn mentions(text: &str, domain: &str) -> bool {
    text.match_indices(domain).any(|(i, _)| {
        let before = text[..i].chars().next_back();
        let after = text[i + domain.len()..].chars().next();
        let boundary = |c: Option<char>| c.is_none_or(|c| !(c.is_alphanumeric() || c == '-' || c == '.'));
        boundary(before) && boundary(after)
    })
}

/// The whole result for a message. Mail from the user's own address is
/// evaluated like any other (a forged "from yourself" is a classic); only
/// what the user sent themselves is left out, by `for_message`.
pub fn evaluate(raw_headers: &str, from_name: &str, from_address: &str, scope: &Scope, known: &Known) -> SenderTrust {
    let sel = select(raw_headers, scope);
    let warnings = warnings(from_name, from_address, &sel, known);
    SenderTrust {
        checked: sel.checked,
        authserv_id: sel.authserv_id,
        trusted_by: sel.trusted_by,
        via_account: sel.via_account,
        dkim: sel.results.dkim,
        spf: sel.results.spf,
        dmarc: sel.results.dmarc,
        candidate: sel.candidate,
        warnings,
    }
}

// --- Gathering from the user's database ------------------------------------

/// Account key of direct mail in `trusted_auth_servers`.
pub const DIRECT: i64 = 0;

/// The authserv-ids the user trusts for one scope (`DIRECT` or an account id).
pub fn user_trusted(conn: &Connection, account: i64) -> Result<Vec<String>, String> {
    let mut stmt = conn
        .prepare_cached("SELECT authserv_id FROM trusted_auth_servers WHERE account_id = ?1 ORDER BY authserv_id")
        .map_err(|e| e.to_string())?;
    let rows = stmt.query_map([account], |r| r.get::<_, String>(0)).map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
}

/// Trust (or stop trusting) an authserv-id for a scope.
pub fn set_user_trusted(conn: &Connection, account: i64, authserv_id: &str, trusted: bool, now: i64) -> Result<(), String> {
    let id = authserv_id.trim().to_ascii_lowercase();
    if trusted {
        conn.execute(
            "INSERT OR IGNORE INTO trusted_auth_servers (account_id, authserv_id, created_at) VALUES (?1, ?2, ?3)",
            params![account, id, now],
        )
    } else {
        conn.execute("DELETE FROM trusted_auth_servers WHERE account_id = ?1 AND authserv_id = ?2", params![account, id])
    }
    .map(|_| ())
    .map_err(|e| e.to_string())
}

/// Whether two tokens are equal, in time that does not depend on where they differ.
fn same_token(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// The fetch account the message came from, when the ledger confirms it:
/// an account named `fetched_from` delivered a message with this Message-ID,
/// and the delivery's trust token is `token` (from the message).
fn fetched_account(
    conn: &Connection,
    message_id: Option<&str>,
    fetched_from: Option<&str>,
    token: Option<&str>,
) -> Result<Option<(i64, String, String, String)>, String> {
    let (Some(mid), Some(from), Some(token)) = (
        message_id.map(str::trim).filter(|m| !m.is_empty()),
        fetched_from.filter(|f| !f.is_empty()),
        token.map(str::trim).filter(|t| !t.is_empty()),
    ) else {
        return Ok(None);
    };
    let bare = mid.trim_start_matches('<').trim_end_matches('>');
    let bracketed = format!("<{bare}>");
    let mut stmt = conn
        .prepare_cached(
            "SELECT a.id, a.name, a.auth, a.host, l.trust_token FROM fetch_ledger l JOIN fetch_accounts a ON a.id = l.account_id
             WHERE l.message_key IN (?1, ?2) AND l.result IN ('lmtp', 'append') AND l.trust_token IS NOT NULL",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![bracketed, bare], |r| {
            Ok(((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?), r.get::<_, String>(4)?))
        })
        .map_err(|e| e.to_string())?;
    for row in rows {
        let (row, stored) = row.map_err(|e| e.to_string())?;
        if crate::fetch::deliver::fetched_from_value(&row.1) == from && same_token(&stored, token) {
            return Ok(Some(row));
        }
    }
    Ok(None)
}

/// The scope for a message: whose headers may be believed. `fetch_token`:
/// the message's `X-Rave-Fetch-Token` ([`fetch_token_in`]).
pub fn scope_for(
    conn: &Connection,
    admin_ids: &[String],
    message_id: Option<&str>,
    fetched_from: Option<&str>,
    fetch_token: Option<&str>,
) -> Result<Scope, String> {
    let mut direct: Vec<TrustedId> = admin_ids.iter().map(|id| TrustedId { id: id.clone(), by: TrustedBy::Admin }).collect();
    direct.extend(user_trusted(conn, DIRECT)?.into_iter().map(|id| TrustedId { id, by: TrustedBy::User }));
    let fetched = match fetched_account(conn, message_id, fetched_from, fetch_token)? {
        Some((id, name, auth, host)) => {
            let mut trusted: Vec<TrustedId> = provider_ids(&auth, &host).into_iter().map(|id| TrustedId { id, by: TrustedBy::Provider }).collect();
            trusted.extend(user_trusted(conn, id)?.into_iter().map(|id| TrustedId { id, by: TrustedBy::User }));
            Some(FetchedScope { account_id: id, name: crate::fetch::deliver::fetched_from_value(&name), trusted })
        }
        None => None,
    };
    Ok(Scope { direct, fetched })
}

fn collect_domains(conn: &Connection, sql: &str, out: &mut HashSet<String>) -> Result<(), String> {
    let mut stmt = conn.prepare_cached(sql).map_err(|e| e.to_string())?;
    let rows = stmt.query_map([], |r| r.get::<_, Option<String>>(0)).map_err(|e| e.to_string())?;
    for row in rows {
        if let Some(d) = row.map_err(|e| e.to_string())?.as_deref().and_then(address_domain) {
            out.insert(d);
        }
    }
    Ok(())
}

/// Databases whose correspondent domains are kept, at most.
const CACHED_DBS: usize = 256;

/// Correspondent domains per database (`sender_trust_version.db`): the
/// version they were read at, the domains, and when last used.
type DomainCache = HashMap<String, (i64, Arc<BTreeSet<String>>, u64)>;
static DOMAINS: LazyLock<Mutex<(DomainCache, u64)>> = LazyLock::new(|| Mutex::new((HashMap::new(), 0)));

/// The registrable domains the user writes to or has contacts at. Read
/// again only when the contacts or the addresses written to have changed
/// (triggers count `sender_trust_version.n` up, V134), not for every
/// message opened.
pub fn correspondent_domains(conn: &Connection) -> Result<Arc<BTreeSet<String>>, String> {
    let (db, n): (String, i64) = conn
        .query_row("SELECT db, n FROM sender_trust_version WHERE id = 1", [], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(|e| e.to_string())?;
    {
        let mut guard = DOMAINS.lock().unwrap_or_else(|e| e.into_inner());
        let (map, clock) = &mut *guard;
        *clock += 1;
        if let Some(entry) = map.get_mut(&db).filter(|e| e.0 == n) {
            entry.2 = *clock;
            return Ok(Arc::clone(&entry.1));
        }
    }
    let mut set = HashSet::new();
    collect_domains(conn, "SELECT email FROM known_addresses WHERE last_sent > 0", &mut set)?;
    collect_domains(conn, "SELECT email FROM contacts WHERE email != ''", &mut set)?;
    collect_domains(
        conn,
        "SELECT CASE WHEN j.type = 'text' THEN j.value ELSE j.value->>'value' END FROM contacts, json_each(CASE WHEN json_valid(contacts.emails) THEN contacts.emails ELSE '[]' END) j",
        &mut set,
    )?;
    let domains = Arc::new(set.into_iter().collect::<BTreeSet<_>>());
    let mut guard = DOMAINS.lock().unwrap_or_else(|e| e.into_inner());
    let (map, clock) = &mut *guard;
    *clock += 1;
    if map.len() >= CACHED_DBS
        && !map.contains_key(&db)
        && let Some(oldest) = map.iter().min_by_key(|(_, e)| e.2).map(|(k, _)| k.clone())
    {
        map.remove(&oldest);
    }
    map.insert(db, (n, Arc::clone(&domains), *clock));
    Ok(domains)
}

/// What the user's data says, for a sender.
pub fn known_for(conn: &Connection, login: &str, from_name: &str, from_address: &str) -> Result<Known, String> {
    let mut known = Known::default();
    let mut own: Vec<String> = crate::db::identities::list_identities(conn)?.into_iter().map(|i| i.email).collect();
    if login.contains('@') {
        own.push(login.to_string());
    }
    for a in own {
        let a = a.trim().to_ascii_lowercase();
        if let Some(d) = address_domain(&a) {
            known.own_domains.insert(d);
        }
        known.own_addresses.insert(a);
    }
    known.correspondent_domains = correspondent_domains(conn)?;

    let name = from_name.trim();
    if name.chars().count() >= 3 && name.contains(|c: char| c.is_alphabetic()) {
        let mut stmt = conn
            .prepare_cached("SELECT email, emails FROM contacts WHERE name = ?1 COLLATE NOCASE LIMIT 20")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([name], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)))
            .map_err(|e| e.to_string())?;
        for row in rows {
            let (email, emails) = row.map_err(|e| e.to_string())?;
            if !email.is_empty() {
                known.name_contacts.push(email.to_ascii_lowercase());
            }
            let extra: Vec<crate::db::contacts::Entry> = emails.as_deref().and_then(|e| serde_json::from_str(e).ok()).unwrap_or_default();
            known.name_contacts.extend(extra.into_iter().map(|e| e.value.to_ascii_lowercase()).filter(|v| !v.is_empty()));
        }
    }
    known.written_to_sender = conn
        .query_row(
            "SELECT last_sent > 0 FROM known_addresses WHERE email = ?1 COLLATE NOCASE LIMIT 1",
            [from_address.trim()],
            |r| r.get::<_, bool>(0),
        )
        .optional()
        .map_err(|e| e.to_string())?
        .unwrap_or(false);
    Ok(known)
}

/// Sender trust for a message, from the user's database.
pub struct MessageFacts<'a> {
    /// The folder the message is in.
    pub folder: &'a str,
    pub raw_headers: &'a str,
    pub from_name: &'a str,
    pub from_address: &'a str,
    pub message_id: Option<&'a str>,
    pub fetched_from: Option<&'a str>,
}

/// `None` for mail the user sent themselves (see [`sent_by_user`]).
pub fn for_message(conn: &Connection, admin_ids: &[String], login: &str, m: &MessageFacts<'_>) -> Result<Option<SenderTrust>, String> {
    let known = known_for(conn, login, m.from_name, m.from_address)?;
    if known.own_addresses.contains(&m.from_address.trim().to_ascii_lowercase()) && sent_by_user(conn, m.folder, m.message_id)? {
        return Ok(None);
    }
    let token = fetch_token_in(m.raw_headers);
    let scope = scope_for(conn, admin_ids, m.message_id, m.fetched_from, token.as_deref())?;
    Ok(Some(evaluate(m.raw_headers, m.from_name, m.from_address, &scope, &known)))
}

/// Whether a folder is Sent or Drafts (by its special-use flag, else its name).
fn sent_or_drafts(name: &str, flags: &str) -> bool {
    crate::db::fetch_accounts::is_sent_folder(name, flags)
        || flags.split(',').any(|f| f.trim().eq_ignore_ascii_case("\\Drafts"))
        || ["drafts", "draft", "utkast"].contains(&name.to_lowercase().as_str())
}

/// Whether the user sent this message (from their own address) themselves:
/// it is in Sent or Drafts, or a copy with its Message-ID is. Mail that only
/// claims to be from the user (sent to them by someone else) is not.
pub fn sent_by_user(conn: &Connection, folder: &str, message_id: Option<&str>) -> Result<bool, String> {
    let flags: String = conn
        .query_row("SELECT COALESCE(flags, '') FROM folders WHERE name = ?1", [folder], |r| r.get(0))
        .optional()
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    if sent_or_drafts(folder, &flags) {
        return Ok(true);
    }
    let Some(mid) = message_id.map(str::trim).filter(|m| !m.is_empty()) else { return Ok(false) };
    let bare = mid.trim_start_matches('<').trim_end_matches('>');
    let mut stmt = conn
        .prepare_cached(
            "SELECT m.folder, COALESCE(f.flags, '') FROM messages m LEFT JOIN folders f ON f.name = m.folder
             WHERE m.message_id IN (?1, ?2) LIMIT 50",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![format!("<{bare}>"), bare], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map_err(|e| e.to_string())?;
    for row in rows {
        let (f, fl) = row.map_err(|e| e.to_string())?;
        if sent_or_drafts(&f, &fl) {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests;
