//! An in-memory IMAP server standing in for the other account in tests.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::Notify;

use super::remote::{GmailMeta, RemoteConnector, RemoteFolder, RemoteLogin, RemoteMeta, RemoteSession, Selected};
use super::{codes, FetchError, FetchService, LmtpTarget};
use crate::db;

#[derive(Clone, Debug)]
pub struct FakeMessage {
    pub raw: Vec<u8>,
    /// What RFC822.SIZE says, when it lies.
    pub reported_size: Option<u32>,
    pub flags: Vec<String>,
    pub internal_date: chrono::DateTime<chrono::FixedOffset>,
    /// Gmail: X-GM-LABELS as sent (`\Inbox`, modified UTF-7), X-GM-MSGID,
    /// X-GM-THRID, and the inbox categories it is in (`promotions`, ...).
    pub labels: Vec<String>,
    pub gm_msgid: u64,
    pub gm_thrid: u64,
    pub categories: Vec<String>,
    /// EMAILID (OBJECTID), when the server offers it.
    pub email_id: Option<String>,
}

#[derive(Default, Debug)]
pub struct FakeFolder {
    pub attributes: Vec<String>,
    pub uid_validity: u32,
    pub next_uid: u32,
    pub messages: BTreeMap<u32, FakeMessage>,
}

#[derive(Default, Debug)]
pub struct FakeState {
    pub folders: BTreeMap<String, FakeFolder>,
    pub password: String,
    pub logins: u32,
    /// Every host a connection was tried to.
    pub hosts: Vec<String>,
    /// (from folder, uids, to folder) of every move (UID MOVE, or the
    /// COPY + STORE + UID EXPUNGE that stands in for it).
    pub moves: Vec<(String, Vec<u32>, String)>,
    /// (folder, uids) of every UID EXPUNGE.
    pub deletes: Vec<(String, Vec<u32>)>,
    /// Where the last UID COPY went (to note the move once it is expunged).
    pub last_copy_target: Option<String>,
    /// (folder, n): the n-th SELECT of the folder finds it renumbered.
    pub renumber_on_select: Option<(String, usize)>,
    pub selects: std::collections::HashMap<String, usize>,
    /// CAPABILITY (Gmail: X-GM-EXT-1).
    pub capabilities: Vec<String>,
    /// Gmail ids handed out so far.
    pub last_msgid: u64,
    /// A FETCH with X-GM-LABELS of these fails to parse (a label sent as a
    /// literal) and leaves the session broken, as the real one does.
    pub bad_labels: std::collections::HashSet<u32>,
    /// Any meta FETCH of these fails.
    pub bad_meta: std::collections::HashSet<u32>,
    /// Downloading these fails.
    pub bad_body: std::collections::HashSet<u32>,
    /// Logins fail with this (e.g. Gmail's lockout ALERT).
    pub connect_error: Option<FetchError>,
    /// GETQUOTAROOT usage.
    pub storage_used: Option<u64>,
    /// UIDs whose body was downloaded, in order.
    pub downloads: Vec<u32>,
    /// The next this many moves fail and break the session.
    pub fail_moves: u32,
    /// Moves that go through after this many more, but whose answer is lost:
    /// the connection drops right after the server moved them.
    pub drop_after_moves: Option<u32>,
    /// The hierarchy delimiter LIST answers (default `/`).
    pub delimiter: Option<String>,
    /// The next this many downloads fail with this (e.g. a connection limit)
    /// and break the session.
    pub fail_downloads: Option<(u32, FetchError)>,
    /// The next this many SELECT/EXAMINEs of a folder are refused with this
    /// (a NO: the session stays usable).
    pub refuse_select: std::collections::HashMap<String, (u32, FetchError)>,
    /// Downloading or reading the headers of these is answered with
    /// Exchange's "Server Unavailable. 15" every time (a damaged item).
    pub throttle_uids: std::collections::HashSet<(String, u32)>,
    /// The same for downloads only (the headers read fine).
    pub throttle_bodies: std::collections::HashSet<(String, u32)>,
    /// The next this many header FETCHes fail (a dropped connection).
    pub fail_metas: u32,
    /// The folder is removed at the source on its n-th SELECT/EXAMINE.
    pub remove_on_select: Option<(String, usize)>,
}

/// A fake server; clones share it.
#[derive(Clone, Default)]
pub struct FakeRemote {
    pub state: Arc<Mutex<FakeState>>,
}

impl FakeRemote {
    /// INBOX only; password "secret".
    pub fn new() -> Self {
        let r = FakeRemote::default();
        {
            let mut s = r.state.lock().unwrap();
            s.password = "secret".into();
            s.capabilities = vec!["IMAP4REV1".into(), "MOVE".into(), "UIDPLUS".into()];
        }
        r.folder("INBOX", &[]);
        r
    }

    /// A Gmail-like server: INBOX, [Gmail]/All Mail (\All), Spam (\Junk), Trash (\Trash).
    pub fn gmail() -> Self {
        let r = FakeRemote::new();
        r.folder("[Gmail]", &["\\Noselect"]);
        r.folder("[Gmail]/All Mail", &["\\All"]);
        r.folder("[Gmail]/Spam", &["\\Junk"]);
        r.folder("[Gmail]/Trash", &["\\Trash"]);
        r.folder("[Gmail]/Sent Mail", &["\\Sent"]);
        r
    }

    pub fn folder(&self, name: &str, attrs: &[&str]) {
        self.state.lock().unwrap().folders.insert(
            name.to_string(),
            FakeFolder { attributes: attrs.iter().map(|a| a.to_string()).collect(), uid_validity: 1, next_uid: 1, messages: BTreeMap::new() },
        );
    }

    /// Add a message; returns its UID. `days_ago` sets its arrival.
    pub fn add(&self, folder: &str, message_id: Option<&str>, subject: &str, days_ago: i64, flags: &[&str]) -> u32 {
        let date = chrono::Utc::now() - chrono::Duration::days(days_ago);
        let mut raw = format!("From: Sender <sender@example.com>\r\nSubject: {subject}\r\nDate: {}\r\n", date.to_rfc2822());
        if let Some(id) = message_id {
            raw.push_str(&format!("Message-ID: {id}\r\n"));
        }
        raw.push_str("\r\nHello\r\n");
        let mut s = self.state.lock().unwrap();
        let f = s.folders.get_mut(folder).expect("folder");
        let uid = f.next_uid;
        f.next_uid += 1;
        f.messages.insert(
            uid,
            FakeMessage {
                raw: raw.into_bytes(),
                reported_size: None,
                flags: flags.iter().map(|f| f.to_string()).collect(),
                internal_date: date.fixed_offset(),
                labels: Vec::new(),
                gm_msgid: 0,
                gm_thrid: 0,
                categories: Vec::new(),
                email_id: None,
            },
        );
        uid
    }

    /// A Gmail server with All Mail under a localised name (`\All`), Sent,
    /// Drafts, Spam and Trash, offering X-GM-EXT-1.
    pub fn gmail_localised() -> Self {
        let r = FakeRemote::new();
        r.folder("[Gmail]", &["\\Noselect"]);
        r.folder("[Gmail]/Alla mail", &["\\All"]);
        r.folder("[Gmail]/Skickat", &["\\Sent"]);
        r.folder("[Gmail]/Utkast", &["\\Drafts"]);
        r.folder("[Gmail]/Skr&AOQ-ppost", &["\\Junk"]);
        r.folder("[Gmail]/Papperskorgen", &["\\Trash"]);
        r.state.lock().unwrap().capabilities = vec!["IMAP4REV1".into(), "X-GM-EXT-1".into(), "MOVE".into(), "UIDPLUS".into()];
        r
    }

    /// Add a Gmail message to `folder` (All Mail) with labels; `cat:x`
    /// among them puts it in inbox category x. Returns its UID; its
    /// X-GM-MSGID is 1000 + a counter.
    pub fn add_gmail(&self, folder: &str, message_id: Option<&str>, subject: &str, days_ago: i64, flags: &[&str], labels: &[&str]) -> u32 {
        let uid = self.add(folder, message_id, subject, days_ago, flags);
        let mut s = self.state.lock().unwrap();
        s.last_msgid += 1;
        let id = 1000 + s.last_msgid;
        let m = s.folders.get_mut(folder).unwrap().messages.get_mut(&uid).unwrap();
        m.labels = labels.iter().filter(|l| !l.starts_with("cat:")).map(|l| l.to_string()).collect();
        m.categories = labels.iter().filter_map(|l| l.strip_prefix("cat:")).map(str::to_string).collect();
        m.gm_msgid = id;
        m.gm_thrid = id;
        uid
    }

    /// The Gmail id of a message.
    pub fn msgid(&self, folder: &str, uid: u32) -> u64 {
        self.state.lock().unwrap().folders[folder].messages[&uid].gm_msgid
    }

    /// Renumber a folder (as after a server rebuild): new UIDVALIDITY, new UIDs.
    pub fn renumber(&self, folder: &str) {
        let mut s = self.state.lock().unwrap();
        let f = s.folders.get_mut(folder).unwrap();
        f.uid_validity += 1;
        let msgs: Vec<_> = std::mem::take(&mut f.messages).into_values().collect();
        f.next_uid = 1000;
        for m in msgs {
            f.messages.insert(f.next_uid, m);
            f.next_uid += 1;
        }
    }

    /// What the copy of a message here would carry: (sender address, Date as
    /// Unix seconds, size).
    pub fn copy_fields(&self, folder: &str, uid: u32) -> (String, i64, u32) {
        let s = self.state.lock().unwrap();
        let m = &s.folders[folder].messages[&uid];
        let p = mail_parser::MessageParser::default().parse_headers(&m.raw).unwrap();
        let from = super::matching::sender_address(p.header_raw("From").unwrap_or(""));
        let date = crate::db::messages::parse_date_epoch(p.header_raw("Date").unwrap_or("").trim());
        (from, date, m.raw.len() as u32)
    }

    /// Add a message from a given sender.
    pub fn add_from(&self, folder: &str, from: &str, message_id: &str, subject: &str, days_ago: i64) -> u32 {
        let uid = self.add(folder, Some(message_id), subject, days_ago, &[]);
        let mut s = self.state.lock().unwrap();
        let m = s.folders.get_mut(folder).unwrap().messages.get_mut(&uid).unwrap();
        let raw = String::from_utf8(m.raw.clone()).unwrap().replace("From: Sender <sender@example.com>", &format!("From: {from}"));
        m.raw = raw.into_bytes();
        uid
    }

    /// Give a message an EMAILID (and the server OBJECTID).
    pub fn set_email_id(&self, folder: &str, uid: u32, id: &str) {
        let mut s = self.state.lock().unwrap();
        if !s.capabilities.iter().any(|c| c == "OBJECTID") {
            s.capabilities.push("OBJECTID".into());
        }
        s.folders.get_mut(folder).unwrap().messages.get_mut(&uid).unwrap().email_id = Some(id.to_string());
    }

    /// File a copy of a message in another folder too (as a server with
    /// labels shows it), keeping its EMAILID; returns the new UID.
    pub fn file_also(&self, from: &str, uid: u32, to: &str) -> u32 {
        let mut s = self.state.lock().unwrap();
        let m = s.folders[from].messages[&uid].clone();
        let f = s.folders.get_mut(to).unwrap();
        let new = f.next_uid;
        f.next_uid += 1;
        f.messages.insert(new, m);
        new
    }

    pub fn uids(&self, folder: &str) -> Vec<u32> {
        self.state.lock().unwrap().folders[folder].messages.keys().copied().collect()
    }
}

#[async_trait]
impl RemoteConnector for FakeRemote {
    async fn connect(&self, login: &RemoteLogin) -> Result<Box<dyn RemoteSession>, FetchError> {
        let mut s = self.state.lock().unwrap();
        s.hosts.push(login.host.clone());
        if login.password != s.password {
            return Err(FetchError::new(codes::AUTH_FAILED, "rejected"));
        }
        if let Some(e) = s.connect_error.clone() {
            return Err(e);
        }
        s.logins += 1;
        Ok(Box::new(FakeSession { server: self.clone(), selected: None, broken: false }))
    }
}

pub struct FakeSession {
    server: FakeRemote,
    selected: Option<String>,
    /// A command failed: like the real session, nothing works until a reconnect.
    broken: bool,
}

impl FakeSession {
    fn alive(&self) -> Result<(), FetchError> {
        if self.broken {
            return Err(FetchError::new(codes::PROTOCOL, "connection lost"));
        }
        Ok(())
    }

    fn with<T>(&self, f: impl FnOnce(&mut FakeFolder) -> T) -> Result<T, FetchError> {
        self.alive()?;
        let mut s = self.server.state.lock().unwrap();
        let name = self.selected.as_ref().ok_or_else(|| FetchError::new(codes::PROTOCOL, "nothing selected"))?;
        Ok(f(s.folders.get_mut(name).unwrap()))
    }
}

#[async_trait]
impl RemoteSession for FakeSession {
    async fn list_folders(&mut self) -> Result<Vec<RemoteFolder>, FetchError> {
        self.alive()?;
        let s = self.server.state.lock().unwrap();
        let delimiter = Some(s.delimiter.clone().unwrap_or_else(|| "/".into()));
        Ok(s.folders.iter().map(|(n, f)| RemoteFolder { name: n.clone(), attributes: f.attributes.clone(), delimiter: delimiter.clone() }).collect())
    }

    async fn select(&mut self, folder: &str) -> Result<Selected, FetchError> {
        self.alive()?;
        let renumber = {
            let mut s = self.server.state.lock().unwrap();
            let n = s.selects.entry(folder.to_string()).or_default();
            *n += 1;
            let n = *n;
            if s.remove_on_select.as_ref().is_some_and(|(f, at)| f == folder && *at == n) {
                s.folders.remove(folder);
            }
            s.renumber_on_select.as_ref().is_some_and(|(f, at)| f == folder && *at == n)
        };
        if renumber {
            self.server.renumber(folder);
        }
        {
            let mut s = self.server.state.lock().unwrap();
            if let Some((n, e)) = s.refuse_select.get_mut(folder) {
                let e = e.clone();
                *n -= 1;
                if *n == 0 {
                    s.refuse_select.remove(folder);
                }
                return Err(e);
            }
        }
        let s = self.server.state.lock().unwrap();
        let f = s.folders.get(folder).ok_or_else(|| FetchError::new(codes::PROTOCOL, "NO no such folder"))?;
        let sel = Selected { uid_validity: f.uid_validity, uid_next: f.next_uid, exists: f.messages.len() as u32 };
        drop(s);
        self.selected = Some(folder.to_string());
        Ok(sel)
    }

    async fn uids_after(&mut self, last_uid: u32) -> Result<Vec<u32>, FetchError> {
        self.with(|f| f.messages.keys().copied().filter(|&u| u > last_uid).collect())
    }

    async fn uids_since(&mut self, day: chrono::NaiveDate) -> Result<Vec<u32>, FetchError> {
        self.with(|f| f.messages.iter().filter(|(_, m)| m.internal_date.date_naive() >= day).map(|(u, _)| *u).collect())
    }

    async fn uids_before(&mut self, day: chrono::NaiveDate) -> Result<Vec<u32>, FetchError> {
        self.with(|f| f.messages.iter().filter(|(_, m)| m.internal_date.date_naive() < day).map(|(u, _)| *u).collect())
    }

    async fn fetch_meta(&mut self, uids: &[u32]) -> Result<Vec<RemoteMeta>, FetchError> {
        self.alive()?;
        {
            let mut s = self.server.state.lock().unwrap();
            let folder = self.selected.clone().unwrap_or_default();
            if uids.iter().any(|u| s.throttle_uids.contains(&(folder.clone(), *u))) {
                return Err(FetchError::new(codes::PROTOCOL, "Protocol error: NO: Server Unavailable. 15"));
            }
            if s.fail_metas > 0 {
                s.fail_metas -= 1;
                drop(s);
                self.broken = true;
                return Err(FetchError::new(codes::PROTOCOL, "connection reset"));
            }
        }
        self.with(|f| {
            uids.iter()
                .filter_map(|u| f.messages.get(u).map(|m| (u, m)))
                .map(|(u, m)| {
                    let p = mail_parser::MessageParser::default().parse_headers(&m.raw).unwrap();
                    RemoteMeta {
                        uid: *u,
                        size: m.reported_size.unwrap_or(m.raw.len() as u32),
                        internal_date: Some(m.internal_date),
                        flags: m.flags.clone(),
                        message_id: p.message_id().map(|s| format!("<{s}>")).filter(|id| crate::imap::parse::safe_message_id(id)),
                        date: p.header_raw("Date").unwrap_or("").trim().into(),
                        from: p.header_raw("From").unwrap_or("").trim().into(),
                        subject: p.header_raw("Subject").unwrap_or("").trim().into(),
                    }
                })
                .collect()
        })
    }

    async fn search_message_id(&mut self, message_id: &str) -> Result<Vec<u32>, FetchError> {
        if !crate::imap::parse::safe_message_id(message_id) {
            return Err(FetchError::new(codes::INVALID, "unsafe Message-ID"));
        }
        let needle = format!("Message-ID: {message_id}\r\n");
        self.with(|f| {
            f.messages
                .iter()
                .filter(|(_, m)| m.raw.windows(needle.len()).any(|w| w == needle.as_bytes()))
                .map(|(u, _)| *u)
                .collect()
        })
    }

    async fn fetch_raw(&mut self, uid: u32, max: u32) -> Result<Option<Vec<u8>>, FetchError> {
        self.alive()?;
        {
            let mut s = self.server.state.lock().unwrap();
            if let Some((n, e)) = s.fail_downloads.take() {
                if n > 1 {
                    s.fail_downloads = Some((n - 1, e.clone()));
                }
                drop(s);
                self.broken = true;
                return Err(e);
            }
        }
        let at = (self.selected.clone().unwrap_or_default(), uid);
        let limited = {
            let s = self.server.state.lock().unwrap();
            s.throttle_uids.contains(&at) || s.throttle_bodies.contains(&at)
        };
        if limited {
            return Err(FetchError::new(codes::PROTOCOL, "Protocol error: NO: Server Unavailable. 15"));
        }
        if self.server.state.lock().unwrap().bad_body.contains(&uid) {
            self.broken = true;
            return Err(FetchError::new(codes::PROTOCOL, "connection reset"));
        }
        let raw = self
            .with(|f| f.messages.get(&uid).map(|m| m.raw.clone()))?
            .ok_or_else(|| FetchError::new(codes::PROTOCOL, &format!("Message {uid} is gone")))?;
        self.server.state.lock().unwrap().downloads.push(uid);
        Ok((raw.len() <= max as usize).then_some(raw))
    }

    async fn capabilities(&mut self) -> Result<Vec<String>, FetchError> {
        self.alive()?;
        Ok(self.server.state.lock().unwrap().capabilities.clone())
    }

    async fn fetch_gmail_meta(&mut self, uids: &[u32], labels: bool) -> Result<Vec<GmailMeta>, FetchError> {
        self.alive()?;
        {
            let s = self.server.state.lock().unwrap();
            if !s.capabilities.iter().any(|c| c == "X-GM-EXT-1") {
                return Err(FetchError::new(codes::PROTOCOL, "BAD unknown fetch item"));
            }
            let bad = uids.iter().any(|u| s.bad_meta.contains(u) || (labels && s.bad_labels.contains(u)));
            drop(s);
            if bad {
                self.broken = true;
                return Err(FetchError::new(codes::PROTOCOL, "Parse error in FETCH response"));
            }
        }
        let metas = self.fetch_meta(uids).await?;
        self.with(|f| {
            metas
                .into_iter()
                .map(|meta| {
                    let m = &f.messages[&meta.uid];
                    GmailMeta { msgid: Some(m.gm_msgid), thrid: Some(m.gm_thrid), labels: labels.then(|| m.labels.clone()), meta }
                })
                .collect()
        })
    }

    /// `UID a:b`, `UID a:*` and `UID <set> X-GM-RAW "category:x"` /
    /// `X-GM-LABELS \X`, as the import asks them.
    async fn search_uids(&mut self, criteria: &str) -> Result<Vec<u32>, FetchError> {
        self.alive()?;
        let rest = criteria.strip_prefix("UID ").ok_or_else(|| FetchError::new(codes::PROTOCOL, "BAD search"))?;
        let (set, filter) = rest.split_once(' ').map(|(a, b)| (a, Some(b))).unwrap_or((rest, None));
        let in_set = |uid: u32| {
            set.split(',').any(|part| match part.split_once(':') {
                Some((lo, hi)) => {
                    let lo: u32 = lo.parse().unwrap_or(u32::MAX);
                    let hi: u32 = if hi == "*" { u32::MAX } else { hi.parse().unwrap_or(0) };
                    (lo.min(hi)..=lo.max(hi)).contains(&uid)
                }
                None => part.parse::<u32>().ok() == Some(uid),
            })
        };
        self.with(|f| {
            let mut out: Vec<u32> = f
                .messages
                .iter()
                .filter(|(u, _)| in_set(**u))
                .filter(|(_, m)| match filter {
                    None => true,
                    Some(fl) => {
                        if let Some(cat) = fl.strip_prefix("X-GM-RAW \"category:").and_then(|c| c.strip_suffix('"')) {
                            m.categories.iter().any(|c| c == cat)
                        } else if let Some(label) = fl.strip_prefix("X-GM-LABELS ") {
                            m.labels.iter().any(|l| l.eq_ignore_ascii_case(label))
                        } else {
                            false
                        }
                    }
                })
                .map(|(u, _)| *u)
                .collect();
            // `n:*` with nothing at or above n still answers the last message.
            if out.is_empty() && filter.is_none() && set.ends_with(":*")
                && let Some((&last, _)) = f.messages.iter().next_back()
            {
                out.push(last);
            }
            out
        })
    }

    async fn fetch_object_ids(&mut self, uids: &[u32]) -> Result<std::collections::HashMap<u32, String>, FetchError> {
        self.alive()?;
        if !self.server.state.lock().unwrap().capabilities.iter().any(|c| c == "OBJECTID") {
            return Ok(std::collections::HashMap::new());
        }
        self.with(|f| uids.iter().filter_map(|u| f.messages.get(u).and_then(|m| m.email_id.clone()).map(|id| (*u, id))).collect())
    }

    async fn storage_used(&mut self) -> Result<Option<u64>, FetchError> {
        self.alive()?;
        Ok(self.server.state.lock().unwrap().storage_used)
    }

    async fn uid_move(&mut self, uids: &[u32], folder: &str) -> Result<(), FetchError> {
        self.alive()?;
        if !self.server.state.lock().unwrap().capabilities.iter().any(|c| c == "MOVE") {
            return Err(FetchError::new(codes::PROTOCOL, "BAD unknown command"));
        }
        let from = self.selected.clone().unwrap();
        let mut s = self.server.state.lock().unwrap();
        if s.fail_moves > 0 {
            s.fail_moves -= 1;
            drop(s);
            self.broken = true;
            return Err(FetchError::new(codes::PROTOCOL, "connection reset"));
        }
        let mut moved = Vec::new();
        for u in uids {
            if let Some(m) = s.folders.get_mut(&from).unwrap().messages.remove(u) {
                moved.push(m);
            }
        }
        let to = s.folders.get_mut(folder).ok_or_else(|| FetchError::new(codes::PROTOCOL, "no such folder"))?;
        for m in moved {
            to.messages.insert(to.next_uid, m);
            to.next_uid += 1;
        }
        s.moves.push((from, uids.to_vec(), folder.to_string()));
        match s.drop_after_moves {
            Some(0) => {
                s.drop_after_moves = None;
                drop(s);
                self.broken = true;
                Err(FetchError::new(codes::PROTOCOL, "connection reset"))
            }
            Some(n) => {
                s.drop_after_moves = Some(n - 1);
                Ok(())
            }
            None => Ok(()),
        }
    }

    async fn uid_copy(&mut self, uids: &[u32], folder: &str) -> Result<(), FetchError> {
        self.alive()?;
        let from = self.selected.clone().unwrap();
        let mut s = self.server.state.lock().unwrap();
        if s.fail_moves > 0 {
            s.fail_moves -= 1;
            drop(s);
            self.broken = true;
            return Err(FetchError::new(codes::PROTOCOL, "connection reset"));
        }
        let copies: Vec<FakeMessage> = uids.iter().filter_map(|u| s.folders[&from].messages.get(u).cloned()).collect();
        s.last_copy_target = Some(folder.to_string());
        let to = s.folders.get_mut(folder).ok_or_else(|| FetchError::new(codes::PROTOCOL, "no such folder"))?;
        for m in copies {
            to.messages.insert(to.next_uid, m);
            to.next_uid += 1;
        }
        Ok(())
    }

    async fn mark_deleted(&mut self, uids: &[u32]) -> Result<(), FetchError> {
        self.with(|f| {
            for u in uids {
                if let Some(m) = f.messages.get_mut(u)
                    && !m.flags.iter().any(|x| x == "\\Deleted")
                {
                    m.flags.push("\\Deleted".into());
                }
            }
        })
    }

    async fn uid_expunge(&mut self, uids: &[u32]) -> Result<(), FetchError> {
        self.alive()?;
        let from = self.selected.clone().unwrap();
        let mut s = self.server.state.lock().unwrap();
        if !s.capabilities.iter().any(|c| c == "UIDPLUS") {
            return Err(FetchError::new(codes::PROTOCOL, "BAD unknown command"));
        }
        let f = s.folders.get_mut(&from).unwrap();
        let gone: Vec<u32> = uids.iter().copied().filter(|u| f.messages.get(u).is_some_and(|m| m.flags.iter().any(|x| x == "\\Deleted"))).collect();
        for u in &gone {
            f.messages.remove(u);
        }
        s.deletes.push((from.clone(), gone));
        // Seen from outside, COPY + STORE + UID EXPUNGE is a move.
        if let Some(to) = s.last_copy_target.take() {
            s.moves.push((from, uids.to_vec(), to));
        }
        Ok(())
    }

    async fn idle(&mut self, timeout: Duration, wake: &Notify) -> Result<bool, FetchError> {
        tokio::select! {
            _ = tokio::time::sleep(timeout) => {}
            _ = wake.notified() => {}
        }
        Ok(false)
    }

    async fn logout(&mut self) {}
}

/// A service over a fresh key with `remote` as the other server and the
/// mock IMAP client as the server here.
pub fn service(db: Arc<db::pool::DbPoolManager>, remote: FakeRemote, lmtp: Option<LmtpTarget>) -> FetchService {
    service_with(db, remote, lmtp, Arc::new(crate::imap::client::mock::MockImapClient::new()))
}

pub fn service_with(
    db: Arc<db::pool::DbPoolManager>,
    remote: FakeRemote,
    lmtp: Option<LmtpTarget>,
    local: Arc<dyn crate::imap::client::ImapClient>,
) -> FetchService {
    FetchService::new(&[3u8; 32], db, Arc::new(remote), local, lmtp, false)
}
