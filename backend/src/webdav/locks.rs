//! WebDAV locks (class 2) and the `If` header (RFC 4918 §6, §10.4).
//!
//! Locks are write locks, exclusive or shared, on a path (by [`super::path::key`]),
//! depth 0 or infinity, kept in memory per user: a restart forgets them and
//! clients lock again. They exist so desktop clients that insist on locking
//! (Finder, Explorer, Office) can write; a lock also keeps a second client of
//! the same user from writing without its token.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Longest lock (a client refreshes before it runs out).
pub const MAX_TIMEOUT: Duration = Duration::from_secs(3600);
/// Locks one user may hold at once.
pub const MAX_PER_USER: usize = 1000;

#[derive(Debug, Clone)]
pub struct Lock {
    pub token: String,
    /// The locked path's key (`""`: the files root).
    pub key: String,
    /// The href the lock was taken on (`lockroot`).
    pub root: String,
    pub infinite: bool,
    pub exclusive: bool,
    /// The client's `owner` element, re-serialised (never parsed further).
    pub owner: Option<String>,
    pub timeout: Duration,
    expires: Instant,
}

impl Lock {
    /// Whether the lock covers the path `key`: on it, or above it with depth infinity.
    pub fn covers(&self, key: &str) -> bool {
        self.key == key || (self.infinite && is_below(key, &self.key))
    }

    pub fn seconds_left(&self) -> u64 {
        self.expires.saturating_duration_since(Instant::now()).as_secs().max(1)
    }
}

/// Whether `key` is strictly below `parent`.
fn is_below(key: &str, parent: &str) -> bool {
    if parent.is_empty() {
        return !key.is_empty();
    }
    key.len() > parent.len() && key.starts_with(parent) && key.as_bytes()[parent.len()] == b'/'
}

/// What a LOCK asks for.
pub struct NewLock<'a> {
    pub key: &'a str,
    pub root: &'a str,
    pub infinite: bool,
    pub exclusive: bool,
    pub owner: Option<String>,
    pub timeout: Duration,
}

#[derive(Default)]
pub struct Locks {
    by_user: Mutex<HashMap<String, Vec<Lock>>>,
}

/// Why a lock was not given.
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    /// Another lock is in the way (423).
    Conflict,
    /// The user holds too many (503).
    TooMany,
}

pub fn global() -> &'static Locks {
    static LOCKS: OnceLock<Locks> = OnceLock::new();
    LOCKS.get_or_init(Locks::default)
}

pub fn new_token() -> String {
    format!("opaquelocktoken:{}", uuid::Uuid::new_v4())
}

impl Locks {
    fn with<T>(&self, user: &str, f: impl FnOnce(&mut Vec<Lock>) -> T) -> T {
        let mut map = self.by_user.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        let list = map.entry(user.to_string()).or_default();
        list.retain(|l| l.expires > now);
        let out = f(list);
        if list.is_empty() {
            map.remove(user);
        }
        out
    }

    /// The locks on `key` or above it (those that cover it).
    pub fn covering(&self, user: &str, key: &str) -> Vec<Lock> {
        self.with(user, |l| l.iter().filter(|l| l.covers(key)).cloned().collect())
    }

    /// The locks covering `key` or anything below it (what a DELETE or a
    /// MOVE of a collection needs the tokens of).
    pub fn in_tree(&self, user: &str, key: &str) -> Vec<Lock> {
        self.with(user, |l| l.iter().filter(|l| l.covers(key) || is_below(&l.key, key)).cloned().collect())
    }

    /// A new lock, unless one in the way: an exclusive lock wants no other
    /// lock covering the path (or, with depth infinity, below it); a shared
    /// one no exclusive one.
    pub fn lock(&self, user: &str, new: NewLock) -> Result<Lock, Refused> {
        let NewLock { key, root, infinite, exclusive, owner, timeout } = new;
        self.with(user, |list| {
            let in_way = list.iter().any(|l| {
                let overlaps = l.covers(key) || (infinite && is_below(&l.key, key));
                overlaps && (exclusive || l.exclusive)
            });
            if in_way {
                return Err(Refused::Conflict);
            }
            if list.len() >= MAX_PER_USER {
                return Err(Refused::TooMany);
            }
            let timeout = timeout.min(MAX_TIMEOUT);
            let lock = Lock {
                token: new_token(),
                key: key.to_string(),
                root: root.to_string(),
                infinite,
                exclusive,
                owner,
                timeout,
                expires: Instant::now() + timeout,
            };
            list.push(lock.clone());
            Ok(lock)
        })
    }

    /// Refresh the lock `token` covering `key`.
    pub fn refresh(&self, user: &str, key: &str, token: &str, timeout: Duration) -> Option<Lock> {
        self.with(user, |list| {
            let l = list.iter_mut().find(|l| l.token == token && l.covers(key))?;
            l.timeout = timeout.min(MAX_TIMEOUT);
            l.expires = Instant::now() + l.timeout;
            Some(l.clone())
        })
    }

    /// Remove the lock `token` if it covers `key`.
    pub fn unlock(&self, user: &str, key: &str, token: &str) -> bool {
        self.with(user, |list| {
            let before = list.len();
            list.retain(|l| !(l.token == token && l.covers(key)));
            list.len() < before
        })
    }

    /// Forget the locks on `key` and below it (it was deleted or moved away).
    pub fn forget_tree(&self, user: &str, key: &str) {
        self.with(user, |list| list.retain(|l| !(l.key == key || is_below(&l.key, key))));
    }
}

// ---------------------------------------------------------------------------
// The If header
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cond {
    /// A state token (a lock token, or any other URI such as `DAV:no-lock`).
    Token(String),
    /// An entity tag, without `W/` and quotes.
    ETag(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Condition {
    pub not: bool,
    pub cond: Cond,
}

/// One list of conditions (all must hold), for the request URI (`None`) or
/// the resource tagged before it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct List {
    pub resource: Option<String>,
    pub conditions: Vec<Condition>,
}

/// The `If` header's lists; `Err` when it cannot be parsed (400).
pub fn parse_if(raw: &str) -> Result<Vec<List>, ()> {
    let mut lists = Vec::new();
    let mut resource: Option<String> = None;
    let mut rest = raw.trim_start();
    while !rest.is_empty() {
        if let Some(r) = rest.strip_prefix('<') {
            let end = r.find('>').ok_or(())?;
            resource = Some(r[..end].to_string());
            rest = r[end + 1..].trim_start();
            if !rest.starts_with('(') {
                return Err(());
            }
            continue;
        }
        let r = rest.strip_prefix('(').ok_or(())?;
        let end = r.find(')').ok_or(())?;
        let mut inner = r[..end].trim();
        let mut conditions = Vec::new();
        while !inner.is_empty() {
            let mut not = false;
            if inner.len() >= 3 && inner[..3].eq_ignore_ascii_case("not") {
                not = true;
                inner = inner[3..].trim_start();
            }
            if let Some(t) = inner.strip_prefix('<') {
                let e = t.find('>').ok_or(())?;
                conditions.push(Condition { not, cond: Cond::Token(t[..e].trim().to_string()) });
                inner = t[e + 1..].trim_start();
            } else if let Some(t) = inner.strip_prefix('[') {
                let e = t.find(']').ok_or(())?;
                let tag = t[..e].trim();
                let tag = tag.strip_prefix("W/").unwrap_or(tag).trim_matches('"');
                conditions.push(Condition { not, cond: Cond::ETag(tag.to_string()) });
                inner = t[e + 1..].trim_start();
            } else {
                return Err(());
            }
        }
        if conditions.is_empty() {
            return Err(());
        }
        lists.push(List { resource: resource.clone(), conditions });
        rest = r[end + 1..].trim_start();
    }
    if lists.is_empty() {
        return Err(());
    }
    Ok(lists)
}

/// The lock tokens an `If` header submits (every state token in it that is
/// not negated).
pub fn submitted(lists: &[List]) -> Vec<String> {
    let mut out = Vec::new();
    for l in lists {
        for c in &l.conditions {
            if let (false, Cond::Token(t)) = (c.not, &c.cond) {
                out.push(t.clone());
            }
        }
    }
    out
}

/// What a list is checked against: the resource's etag (`None`: none, or
/// not mapped) and the tokens of the locks covering it.
#[derive(Debug, Default, Clone)]
pub struct State {
    pub etag: Option<String>,
    pub tokens: Vec<String>,
}

/// Whether a list holds for a resource in `state`.
pub fn holds(list: &List, state: &State) -> bool {
    list.conditions.iter().all(|c| {
        let ok = match &c.cond {
            Cond::Token(t) => state.tokens.iter().any(|x| x == t),
            Cond::ETag(e) => state.etag.as_deref() == Some(e.as_str()),
        };
        ok != c.not
    })
}

/// A `Timeout` header (`Second-n`, `Infinite`, a list of them): the first
/// one understood, at most [`MAX_TIMEOUT`]; that when absent.
pub fn timeout(raw: Option<&str>) -> Duration {
    for t in raw.unwrap_or_default().split(',').map(str::trim) {
        if t.eq_ignore_ascii_case("infinite") {
            return MAX_TIMEOUT;
        }
        if let Some(n) = t.get(..7).filter(|p| p.eq_ignore_ascii_case("second-")).and_then(|_| t[7..].parse::<u64>().ok()) {
            return Duration::from_secs(n.clamp(1, MAX_TIMEOUT.as_secs()));
        }
    }
    MAX_TIMEOUT
}

#[cfg(test)]
mod tests {
    use super::*;

    fn take(locks: &Locks, key: &str, root: &str, infinite: bool, exclusive: bool, timeout: Duration) -> Result<Lock, Refused> {
        locks.lock("u", NewLock { key, root, infinite, exclusive, owner: None, timeout })
    }

    #[test]
    fn locks_cover_conflict_refresh_and_go() {
        let locks = Locks::default();
        let t = Duration::from_secs(60);
        let a = take(&locks, "docs", "/dav/files/docs/", true, true, t).unwrap();
        assert!(locks.covering("u", "docs/a.txt").iter().any(|l| l.token == a.token));
        assert!(locks.covering("u", "docsx").is_empty());
        assert!(locks.covering("v", "docs").is_empty(), "per user");
        assert_eq!(take(&locks, "docs/a.txt", "", false, false, t).unwrap_err(), Refused::Conflict);
        assert_eq!(take(&locks, "", "", true, false, t).unwrap_err(), Refused::Conflict, "a lock below is in the way");
        // Shared locks share.
        let s1 = take(&locks, "x", "", false, false, t).unwrap();
        take(&locks, "x", "", false, false, t).unwrap();
        assert_eq!(take(&locks, "x", "", false, true, t).unwrap_err(), Refused::Conflict);
        assert_eq!(locks.in_tree("u", "").len(), 3);
        assert!(locks.refresh("u", "docs/a.txt", &a.token, Duration::from_secs(99_999)).unwrap().timeout == MAX_TIMEOUT);
        assert!(locks.refresh("u", "x", &a.token, t).is_none(), "not on that path");
        assert!(!locks.unlock("u", "y", &s1.token));
        assert!(locks.unlock("u", "x", &s1.token));
        locks.forget_tree("u", "docs");
        assert!(locks.covering("u", "docs/a.txt").is_empty());
        let gone = take(&locks, "z", "", false, true, Duration::from_millis(1)).unwrap();
        std::thread::sleep(Duration::from_millis(5));
        assert!(locks.covering("u", "z").is_empty(), "{} expired", gone.token);
    }

    #[test]
    fn if_headers_parse_and_hold() {
        let lists = parse_if(r#"(<opaquelocktoken:a> ["12-ab"]) (Not <DAV:no-lock>)"#).unwrap();
        assert_eq!(lists.len(), 2);
        assert_eq!(submitted(&lists), ["opaquelocktoken:a"]);
        let st = State { etag: Some("12-ab".into()), tokens: vec!["opaquelocktoken:a".into()] };
        assert!(holds(&lists[0], &st));
        assert!(holds(&lists[1], &State::default()), "Not of a token no one has");
        assert!(!holds(&lists[0], &State { etag: Some("13-cd".into()), ..st.clone() }));
        let tagged = parse_if(r#"<https://mail.example.com/dav/files/a> ([W/"1-x"]) </dav/files/b> (<t>)"#).unwrap();
        assert_eq!(tagged[0].resource.as_deref(), Some("https://mail.example.com/dav/files/a"));
        assert_eq!(tagged[0].conditions[0].cond, Cond::ETag("1-x".into()));
        assert_eq!(tagged[1].resource.as_deref(), Some("/dav/files/b"));
        for bad in ["", "(", "()", "<x>", "(<a> junk)", "(<a>"] {
            assert!(parse_if(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn timeouts() {
        assert_eq!(timeout(None), MAX_TIMEOUT);
        assert_eq!(timeout(Some("Second-600")), Duration::from_secs(600));
        assert_eq!(timeout(Some("Infinite, Second-4100000000")), MAX_TIMEOUT);
        assert_eq!(timeout(Some("second-99999")), MAX_TIMEOUT);
        assert_eq!(timeout(Some("Second-0")), Duration::from_secs(1));
    }
}
