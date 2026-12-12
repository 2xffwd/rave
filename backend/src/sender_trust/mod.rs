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
//!   come from anywhere, which is why nothing is trusted by default.
//! - **Mail fetched from another account**: Rave adds `X-Rave-Fetched-From`
//!   above the message it fetched, so the headers below it are the source's.
//!   The topmost header below that line is read, when its authserv-id is the
//!   source's known one (Google: `mx.google.com`; Microsoft: a header without
//!   an authserv-id, as Microsoft 365 and Outlook.com write it) or one the
//!   user trusted for that account. The message must be in the fetch ledger
//!   of that account (by Message-ID), so a sender cannot make direct mail look
//!   fetched by writing the line themselves.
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

use std::collections::HashSet;
use std::sync::LazyLock;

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

/// The fetch account a message verifiably came from.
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

/// Pick the header to believe (see the module comment).
pub fn select(raw_headers: &str, scope: &Scope) -> Selection {
    let headers = crate::unsubscribe::unfolded_headers(raw_headers);
    let first_ar = headers.iter().position(|(n, _)| n == "authentication-results");
    let marker = headers.iter().position(|(n, _)| n == "x-rave-fetched-from");
    let fetched = match (&scope.fetched, marker) {
        (Some(f), Some(m)) if first_ar.is_none_or(|a| a > m) => Some((f, m)),
        _ => None,
    };
    let (start, trusted, via, account_id) = match fetched {
        Some((f, m)) => (m + 1, f.trusted.as_slice(), Some(f.name.clone()), Some(f.account_id)),
        None => (0, scope.direct.as_slice(), None, None),
    };
    let mut sel = Selection { via_account: via, account_id, ..Default::default() };
    let Some(top) = headers[start..]
        .iter()
        .filter(|(n, _)| n == "authentication-results")
        .find_map(|(_, v)| auth_results::parse(v))
    else {
        return sel;
    };
    match trusted.iter().find(|t| id_matches(top.authserv_id.as_deref(), &t.id)) {
        Some(t) => {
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
    /// Registrable domains the user writes to or has contacts at.
    pub correspondent_domains: HashSet<String>,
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

    let mut shows_address = false;
    for m in EMBEDDED_ADDRESS.find_iter(name) {
        let shown = m.as_str().trim_matches('.').to_ascii_lowercase();
        if shown != address {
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
    {
        let mut mine: Vec<&str> = known.own_domains.iter().chain(known.correspondent_domains.iter()).map(String::as_str).collect();
        mine.sort_unstable();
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

/// The whole result for a message, or `None` for the user's own mail.
pub fn evaluate(raw_headers: &str, from_name: &str, from_address: &str, scope: &Scope, known: &Known) -> Option<SenderTrust> {
    if known.own_addresses.contains(&from_address.trim().to_ascii_lowercase()) {
        return None;
    }
    let sel = select(raw_headers, scope);
    let warnings = warnings(from_name, from_address, &sel, known);
    Some(SenderTrust {
        checked: sel.checked,
        authserv_id: sel.authserv_id,
        trusted_by: sel.trusted_by,
        via_account: sel.via_account,
        dkim: sel.results.dkim,
        spf: sel.results.spf,
        dmarc: sel.results.dmarc,
        candidate: sel.candidate,
        warnings,
    })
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

/// The fetch account the message came from, when the ledger confirms it:
/// an account named `fetched_from` delivered a message with this Message-ID.
fn fetched_account(conn: &Connection, message_id: Option<&str>, fetched_from: Option<&str>) -> Result<Option<(i64, String, String, String)>, String> {
    let (Some(mid), Some(from)) = (message_id.map(str::trim).filter(|m| !m.is_empty()), fetched_from.filter(|f| !f.is_empty())) else {
        return Ok(None);
    };
    let bare = mid.trim_start_matches('<').trim_end_matches('>');
    let bracketed = format!("<{bare}>");
    let mut stmt = conn
        .prepare_cached(
            "SELECT a.id, a.name, a.auth, a.host FROM fetch_ledger l JOIN fetch_accounts a ON a.id = l.account_id
             WHERE l.message_key IN (?1, ?2) AND l.result IN ('lmtp', 'append')",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![bracketed, bare], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?)))
        .map_err(|e| e.to_string())?;
    for row in rows {
        let row = row.map_err(|e| e.to_string())?;
        if crate::fetch::deliver::fetched_from_value(&row.1) == from {
            return Ok(Some(row));
        }
    }
    Ok(None)
}

/// The scope for a message: whose headers may be believed.
pub fn scope_for(conn: &Connection, admin_ids: &[String], message_id: Option<&str>, fetched_from: Option<&str>) -> Result<Scope, String> {
    let mut direct: Vec<TrustedId> = admin_ids.iter().map(|id| TrustedId { id: id.clone(), by: TrustedBy::Admin }).collect();
    direct.extend(user_trusted(conn, DIRECT)?.into_iter().map(|id| TrustedId { id, by: TrustedBy::User }));
    let fetched = match fetched_account(conn, message_id, fetched_from)? {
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
    collect_domains(conn, "SELECT email FROM known_addresses WHERE last_sent > 0", &mut known.correspondent_domains)?;
    collect_domains(conn, "SELECT email FROM contacts WHERE email != ''", &mut known.correspondent_domains)?;
    collect_domains(
        conn,
        "SELECT CASE WHEN j.type = 'text' THEN j.value ELSE j.value->>'value' END FROM contacts, json_each(CASE WHEN json_valid(contacts.emails) THEN contacts.emails ELSE '[]' END) j",
        &mut known.correspondent_domains,
    )?;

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
    pub raw_headers: &'a str,
    pub from_name: &'a str,
    pub from_address: &'a str,
    pub message_id: Option<&'a str>,
    pub fetched_from: Option<&'a str>,
}

pub fn for_message(conn: &Connection, admin_ids: &[String], login: &str, m: &MessageFacts<'_>) -> Result<Option<SenderTrust>, String> {
    let known = known_for(conn, login, m.from_name, m.from_address)?;
    if known.own_addresses.contains(&m.from_address.trim().to_ascii_lowercase()) {
        return Ok(None);
    }
    let scope = scope_for(conn, admin_ids, m.message_id, m.fetched_from)?;
    Ok(evaluate(m.raw_headers, m.from_name, m.from_address, &scope, &known))
}

#[cfg(test)]
mod tests;
