//! Filter suggestions (#89): when the user keeps moving (or tagging) mail
//! from the same sender the same way, offer to make it a filter.
//!
//! Only the user's own moves and tags are counted, in the user's database:
//! the web app's (and the API's with the user's session) message moves and
//! tags. Filters, bulk jobs ("Select all N matching"), AI agents (MCP) and
//! sync never call [`record`].
//!
//! What counts:
//! - A move into a folder of the user's own. Archive, Trash, Junk, the Inbox,
//!   Sent, Drafts and the other standard folders are not filing (archiving
//!   or deleting is "done with it", junk has its own "Always junk"), so they
//!   are not counted.
//! - A tag added to a message that did not have it.
//! - One request counts once per sender and place, however many of the
//!   sender's messages it moved: a habit is how often the user does it.
//!
//! When to suggest (`candidates`), within the last [`WINDOW_DAYS`]:
//! - a sender: at least [`MIN_TIMES`] times to the same place, and that place
//!   at least [`MIN_SHARE_PERCENT`] % of where the sender's mail was put
//!   (folders and tags are counted apart: a message may be filed and tagged);
//! - a domain (offered before the sender, the dialog can narrow it): the same,
//!   counted over the domain's senders, of whom at least
//!   [`MIN_DOMAIN_SENDERS`] went there; never a webmail domain
//!   ([`is_freemail`]), where the senders have nothing in common.
//!
//! Not offered for a sender or domain the user turned down ("Not for this
//! sender", kept until undone in Settings → Filters), for [`PAUSE_DAYS`]
//! after it was last offered, or when a filter already does it ([`covered`]).

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

use crate::db::filters::{FilterRule, MessageContext};

const DAY: i64 = 24 * 60 * 60;
/// How many times the same place, at least.
pub const MIN_TIMES: usize = 3;
/// The period that counts.
pub const WINDOW_DAYS: i64 = 30;
/// The share of the sender's (or domain's) filing that went to that place.
pub const MIN_SHARE_PERCENT: usize = 80;
/// A domain: how many of its senders went to that place, at least.
pub const MIN_DOMAIN_SENDERS: usize = 2;
/// How long the counts are kept.
pub const KEEP_DAYS: i64 = 90;
/// After a suggestion was shown: how long until it may come again.
pub const PAUSE_DAYS: i64 = 7;
/// Times kept per sender and place (more say nothing new).
const MAX_TIMES: usize = 50;
/// `user_meta`: "0" when the user turned suggestions off ("Never ask").
const META_ENABLED: &str = "filters.suggest";

/// Where the user put the mail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Folder,
    Tag,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Folder => "folder",
            Kind::Tag => "tag",
        }
    }
}

/// A filter to offer: the mail from `key` (a sender's address, or a domain)
/// to the folder or tag `target`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct FilterSuggestion {
    /// The sender's address (lower case), or the domain when `by_domain`.
    pub key: String,
    /// The suggestion is for anyone at the domain.
    pub by_domain: bool,
    /// The sender whose mail was just filed (the dialog offers it or its domain).
    pub sender: String,
    /// "folder" (move) or "tag".
    #[cfg_attr(feature = "ts-export", ts(type = "\"folder\" | \"tag\""))]
    pub kind: String,
    /// The folder's name, or the tag's id.
    pub target: String,
    /// Times in the last 30 days.
    pub count: u32,
}

/// A suggestion and the senders it stands for (a domain's: those that went
/// there), for [`covered`].
#[derive(Debug, Clone)]
pub struct Candidate {
    pub suggestion: FilterSuggestion,
    pub senders: Vec<String>,
}

/// A sender or domain turned down for good.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct DismissedSender {
    /// An address, or a domain (no `@`).
    pub key: String,
    /// When (Unix seconds).
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub at: i64,
}

/// Domains of webmail and big mail providers: their senders have nothing in
/// common, so a domain filter would catch strangers. A name ending in `.*`
/// stands for the provider under any top-level domain (`yahoo.co.uk`).
const FREEMAIL: &[&str] = &[
    "gmail.com", "googlemail.com", "outlook.*", "hotmail.*", "live.*", "msn.com", "windowslive.com",
    "yahoo.*", "ymail.com", "rocketmail.com", "aol.*", "aim.com", "icloud.com", "me.com", "mac.com",
    "proton.me", "protonmail.com", "protonmail.ch", "pm.me", "gmx.*", "web.de", "t-online.de",
    "freenet.de", "mail.com", "email.com", "yandex.*", "ya.ru", "mail.ru", "inbox.ru", "list.ru",
    "bk.ru", "rambler.ru", "zoho.com", "zohomail.com", "fastmail.com", "fastmail.fm", "tutanota.com",
    "tutanota.de", "tuta.io", "tuta.com", "hey.com", "mailbox.org", "posteo.de", "posteo.net",
    "hushmail.com", "qq.com", "163.com", "126.com", "naver.com", "laposte.net", "orange.fr",
    "wanadoo.fr", "free.fr", "sfr.fr", "libero.it", "virgilio.it", "seznam.cz", "wp.pl", "o2.pl",
    "interia.pl", "onet.pl", "telia.com", "bredband.net", "comhem.se", "spray.se", "online.no",
    "uol.com.br", "bol.com.br", "rediffmail.com", "btinternet.com", "comcast.net", "verizon.net",
    "att.net", "sbcglobal.net",
];

/// Whether `domain` is a webmail or big provider's ([`FREEMAIL`]).
pub fn is_freemail(domain: &str) -> bool {
    let d = domain.trim().trim_end_matches('.').to_ascii_lowercase();
    FREEMAIL.iter().any(|f| match f.strip_suffix(".*") {
        Some(name) => d.strip_prefix(name).is_some_and(|rest| rest.starts_with('.') && rest.len() > 1),
        None => d == *f,
    })
}

/// A sender's address (lower case) and its domain; `None` without one.
pub fn sender_and_domain(address: &str) -> Option<(String, String)> {
    let a = address.trim().trim_matches(['<', '>']).to_lowercase();
    let (local, domain) = a.rsplit_once('@')?;
    (!local.is_empty() && domain.contains('.') && !domain.starts_with('.')).then(|| (a.clone(), domain.to_string()))
}

fn meta_get(conn: &Connection, key: &str) -> Result<Option<String>, String> {
    conn.query_row("SELECT value FROM user_meta WHERE key = ?1", [key], |r| r.get(0))
        .optional()
        .map_err(|e| format!("Failed to read filter suggestion settings: {e}"))
}

/// Whether the user wants suggestions (on unless turned off).
pub fn enabled(conn: &Connection) -> Result<bool, String> {
    Ok(meta_get(conn, META_ENABLED)?.as_deref() != Some("0"))
}

/// Turns suggestions on or off. Off forgets what was counted: nothing is
/// kept that is not used.
pub fn set_enabled(conn: &Connection, on: bool) -> Result<(), String> {
    conn.execute(
        "INSERT OR REPLACE INTO user_meta (key, value) VALUES (?1, ?2)",
        params![META_ENABLED, if on { "1" } else { "0" }],
    )
    .map_err(|e| format!("Failed to save filter suggestion settings: {e}"))?;
    if !on {
        conn.execute("DELETE FROM filter_learning", []).map_err(|e| format!("Failed to clear filter suggestions: {e}"))?;
    }
    Ok(())
}

/// Whether a move into `folder` is filing: a folder of the user's own, not
/// one of the standard ones (Inbox, Archive, Trash, Junk, Sent, Drafts,
/// Snoozed, Gmail's).
/// Whether mail in `folder` is the user's own (Sent, Drafts): moving it is
/// no habit with a sender's mail, and no filter ever sees it.
pub fn is_own_folder(folder: &str, flags: &str) -> bool {
    crate::db::fetch_accounts::is_sent_folder(folder, flags)
        || flags.split([',', ' ']).any(|f| f.trim().eq_ignore_ascii_case("\\Drafts"))
        || ["drafts", "draft", "utkast"].contains(&folder.to_lowercase().as_str())
}

pub fn is_filing_folder(conn: &Connection, folder: &str) -> Result<bool, String> {
    let folders = crate::db::folders::get_all_folders(conn)?;
    let flags = folders.iter().find(|f| f.name == folder).map_or("", |f| f.flags.as_str());
    let archive = crate::tag_jobs::find_archive(&folders);
    Ok(!crate::tag_jobs::is_special_folder(folder, flags, archive.as_deref()))
}

fn parse_times(s: &str) -> Vec<i64> {
    s.split(',').filter_map(|t| t.trim().parse().ok()).collect()
}

fn join_times(times: &[i64]) -> String {
    times.iter().map(i64::to_string).collect::<Vec<_>>().join(",")
}

/// Counts that the user put mail from `senders` (addresses, as in the
/// message list) into `target` (a folder's name or a tag's id) at `now`
/// (Unix seconds): once per sender, however many of its messages there
/// were. Counts older than [`KEEP_DAYS`] go.
pub fn record(conn: &Connection, senders: &[String], kind: Kind, target: &str, now: i64) -> Result<(), String> {
    let err = |e: rusqlite::Error| format!("Failed to count the filing: {e}");
    let keep_from = now - KEEP_DAYS * DAY;
    let distinct: BTreeMap<String, String> = senders.iter().filter_map(|s| sender_and_domain(s)).collect();
    for (sender, domain) in distinct {
        let old: Option<String> = conn
            .query_row(
                "SELECT times FROM filter_learning WHERE sender = ?1 AND kind = ?2 AND target = ?3",
                params![sender, kind.as_str(), target],
                |r| r.get(0),
            )
            .optional()
            .map_err(err)?;
        let mut times: Vec<i64> = old.as_deref().map(parse_times).unwrap_or_default();
        times.retain(|t| *t >= keep_from);
        times.push(now);
        if times.len() > MAX_TIMES {
            times.drain(..times.len() - MAX_TIMES);
        }
        conn.execute(
            "INSERT OR REPLACE INTO filter_learning (sender, domain, kind, target, times, last_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![sender, domain, kind.as_str(), target, join_times(&times), now],
        )
        .map_err(err)?;
    }
    prune(conn, now)
}

/// Forgets places not used for [`KEEP_DAYS`], and pauses that have ended.
pub fn prune(conn: &Connection, now: i64) -> Result<(), String> {
    conn.execute("DELETE FROM filter_learning WHERE last_at < ?1", [now - KEEP_DAYS * DAY])
        .and_then(|_| conn.execute("DELETE FROM filter_suggestion_muted WHERE until IS NOT NULL AND until <= ?1", [now]))
        .map(|_| ())
        .map_err(|e| format!("Failed to prune filter suggestions: {e}"))
}

/// Whether `key` is turned down or paused at `now`.
fn muted(conn: &Connection, key: &str, now: i64) -> Result<bool, String> {
    let until: Option<Option<i64>> = conn
        .query_row("SELECT until FROM filter_suggestion_muted WHERE key = ?1", [key], |r| r.get(0))
        .optional()
        .map_err(|e| format!("Failed to read dismissed senders: {e}"))?;
    Ok(match until {
        None => false,
        Some(None) => true,
        Some(Some(t)) => t > now,
    })
}

/// Whether `key` is turned down for good ("Not for this sender").
fn dismissed_for_good(conn: &Connection, key: &str) -> Result<bool, String> {
    conn.query_row("SELECT 1 FROM filter_suggestion_muted WHERE key = ?1 AND until IS NULL", [key], |_| Ok(()))
        .optional()
        .map(|r| r.is_some())
        .map_err(|e| format!("Failed to read dismissed senders: {e}"))
}

/// Per (sender, target): the times within the window, for the rows of one
/// sender or one domain.
fn window_counts(conn: &Connection, column: &str, value: &str, kind: Kind, now: i64) -> Result<Vec<(String, String, usize)>, String> {
    let from = now - WINDOW_DAYS * DAY;
    let sql = format!("SELECT sender, target, times FROM filter_learning WHERE {column} = ?1 AND kind = ?2");
    let mut stmt = conn.prepare(&sql).map_err(|e| format!("Failed to read filter suggestions: {e}"))?;
    let rows = stmt
        .query_map(params![value, kind.as_str()], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))
        .map_err(|e| format!("Failed to read filter suggestions: {e}"))?;
    let mut out = Vec::new();
    for row in rows {
        let (sender, target, times) = row.map_err(|e| format!("Failed to read filter suggestions: {e}"))?;
        let n = parse_times(&times).into_iter().filter(|t| *t >= from).count();
        if n > 0 {
            out.push((sender, target, n));
        }
    }
    Ok(out)
}

/// The rows' times to `target` and to anywhere, and the senders that went there.
fn tally(rows: &[(String, String, usize)], target: &str) -> (usize, usize, BTreeSet<String>) {
    let mut to_target = 0;
    let mut all = 0;
    let mut senders = BTreeSet::new();
    for (sender, t, n) in rows {
        all += n;
        if t == target {
            to_target += n;
            senders.insert(sender.clone());
        }
    }
    (to_target, all, senders)
}

fn clear(to_target: usize, all: usize) -> bool {
    to_target >= MIN_TIMES && to_target * 100 >= all * MIN_SHARE_PERCENT
}

/// The suggestions the user's filing of mail from `senders` into `target`
/// makes clear now, best first: per sender (most filed first) its domain,
/// then the sender itself. Leaves out what is turned down or paused; a
/// filter that already does it is for [`covered`] to say.
pub fn candidates(conn: &Connection, senders: &[String], kind: Kind, target: &str, now: i64) -> Result<Vec<Candidate>, String> {
    let mut per_sender: BTreeMap<String, (String, usize)> = BTreeMap::new();
    for (sender, domain) in senders.iter().filter_map(|s| sender_and_domain(s)) {
        per_sender.entry(sender).or_insert((domain, 0)).1 += 1;
    }
    let mut order: Vec<(String, String, usize)> = per_sender.into_iter().map(|(s, (d, n))| (s, d, n)).collect();
    order.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));

    let mut out: Vec<Candidate> = Vec::new();
    let make = |key: &str, by_domain: bool, sender: &str, count: usize, senders: Vec<String>| Candidate {
        suggestion: FilterSuggestion {
            key: key.to_string(),
            by_domain,
            sender: sender.to_string(),
            kind: kind.as_str().to_string(),
            target: target.to_string(),
            count: u32::try_from(count).unwrap_or(u32::MAX),
        },
        senders,
    };
    for (sender, domain, _) in order {
        // Turned down: nothing from this sender, not even for its domain.
        if dismissed_for_good(conn, &sender)? {
            continue;
        }
        if !is_freemail(&domain) && !muted(conn, &domain, now)? && !out.iter().any(|c| c.suggestion.key == domain) {
            let rows = window_counts(conn, "domain", &domain, kind, now)?;
            let (to_target, all, went) = tally(&rows, target);
            if went.len() >= MIN_DOMAIN_SENDERS && clear(to_target, all) {
                out.push(make(&domain, true, &sender, to_target, went.into_iter().collect()));
            }
        }
        if !muted(conn, &sender, now)? {
            let rows = window_counts(conn, "sender", &sender, kind, now)?;
            let (to_target, all, _) = tally(&rows, target);
            if clear(to_target, all) {
                out.push(make(&sender, false, &sender, to_target, vec![sender.clone()]));
            }
        }
    }
    Ok(out)
}

/// Whether a filter already files the candidate's mail there: a rule that
/// moves to (or tags with) the target and has a From condition every one of
/// the candidate's senders matches (the address, its domain, ...). A rule
/// with more conditions counts too: the user has made a rule for these
/// senders and that place already.
pub fn covered(rules: &[FilterRule], candidate: &Candidate) -> bool {
    let s = &candidate.suggestion;
    let action = if s.kind == Kind::Tag.as_str() { "tag" } else { "move" };
    rules.iter().any(|rule| {
        rule.actions.iter().any(|a| a.action_type == action && a.action_value.as_deref() == Some(s.target.as_str()))
            && rule.conditions.iter().any(|c| {
                c.field == "from"
                    && !matches!(c.op.as_str(), "not_contains" | "not_equals")
                    && candidate.senders.iter().all(|sender| {
                        let ctx = MessageContext {
                            from_address: sender,
                            from_name: "",
                            to_addresses: "",
                            cc_addresses: "",
                            subject: "",
                            body_snippet: "",
                            size: 0,
                            has_attachments: false,
                            is_reply: false,
                        };
                        crate::db::filters::conditions_match(std::slice::from_ref(c), "all", &ctx)
                    })
            })
    })
}

/// The first candidate no filter does already.
pub fn pick(candidates: Vec<Candidate>, rules: &[FilterRule]) -> Option<FilterSuggestion> {
    candidates.into_iter().find(|c| !covered(rules, c)).map(|c| c.suggestion)
}

/// A suggestion was shown: not again for [`PAUSE_DAYS`] (unless turned down for good).
pub fn mark_shown(conn: &Connection, key: &str, now: i64) -> Result<(), String> {
    conn.execute(
        "INSERT INTO filter_suggestion_muted (key, at, until) VALUES (?1, ?2, ?3)
         ON CONFLICT(key) DO UPDATE SET at = excluded.at, until = excluded.until
         WHERE filter_suggestion_muted.until IS NOT NULL",
        params![key, now, now + PAUSE_DAYS * DAY],
    )
    .map(|_| ())
    .map_err(|e| format!("Failed to note the suggestion: {e}"))
}

/// "Not for this sender": no suggestions for `key` (an address or a domain) until undone.
pub fn dismiss(conn: &Connection, key: &str, now: i64) -> Result<(), String> {
    let key = key.trim().to_lowercase();
    if key.is_empty() {
        return Err("No sender given".to_string());
    }
    conn.execute(
        "INSERT OR REPLACE INTO filter_suggestion_muted (key, at, until) VALUES (?1, ?2, NULL)",
        params![key, now],
    )
    .map(|_| ())
    .map_err(|e| format!("Failed to dismiss the sender: {e}"))
}

/// Undoes [`dismiss`]. Whether it was dismissed.
pub fn undismiss(conn: &Connection, key: &str) -> Result<bool, String> {
    conn.execute("DELETE FROM filter_suggestion_muted WHERE key = ?1 AND until IS NULL", [key.trim().to_lowercase()])
        .map(|n| n > 0)
        .map_err(|e| format!("Failed to undo the dismissal: {e}"))
}

/// The senders and domains turned down for good, latest first.
pub fn dismissed(conn: &Connection) -> Result<Vec<DismissedSender>, String> {
    let mut stmt = conn
        .prepare("SELECT key, at FROM filter_suggestion_muted WHERE until IS NULL ORDER BY at DESC, key")
        .map_err(|e| format!("Failed to read dismissed senders: {e}"))?;
    let rows = stmt
        .query_map([], |r| Ok(DismissedSender { key: r.get(0)?, at: r.get(1)? }))
        .map_err(|e| format!("Failed to read dismissed senders: {e}"))?;
    rows.collect::<Result<_, _>>().map_err(|e| format!("Failed to read dismissed senders: {e}"))
}

#[cfg(test)]
#[path = "filter_suggest_tests.rs"]
mod tests;
